//! One production Subscription per exact demand, with independent delivery.
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{broadcast, watch, Notify};
use tokio::task::AbortHandle;
use tokio_util::task::AbortOnDropHandle;

use super::outbox::{Materializing, Outbox, Retained};
use super::service::{deliver, lock, place_peer_read, reading_checkpoint, unavailable};
use super::wire::{ServerMessage, SubscriptionEvent, MAX_BULK};
use super::HostedSessions;
use crate::lf::commands::read::Read;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::{client, wire::Sender};
use loopflow_execution::read_stream::{ReadingClock, Subscription};
use loopflow_model::contract::{MachineReading, MachineState, WorkExecutionStatus};
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_model::id::LfSessionId;
use loopflow_storage::sqlite::StoreRevisions;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    origin: SubscriptionOrigin,
    read: Vec<u8>,
    clock: ReadingClock,
    database: PathBuf,
    directory: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub(super) enum SubscriptionOrigin {
    Local,
    ResidentPeer,
    Repository(RepositoryId),
}

#[derive(Debug, Default)]
pub(super) struct Subscriptions {
    hosted: Arc<HostedSessions>,
    demands: Mutex<HashMap<Key, Arc<Demand>>>,
    revisions: Mutex<Weak<watch::Receiver<Option<StoreRevisions>>>>,
}

#[derive(Debug, Default)]
struct Requested {
    generation: u64,
    marked: u64,
    closed: bool,
}

#[derive(Debug)]
struct Demand {
    requested: Arc<Mutex<Requested>>,
    wake: Arc<Notify>,
    latest: watch::Receiver<Latest>,
    events: broadcast::Sender<Arc<Events>>,
    cancelled: Arc<AtomicBool>,
    task: AbortHandle,
    consumers: AtomicUsize,
}

#[derive(Debug, Clone, Default)]
struct Latest {
    ready: bool,
    reading: Option<Arc<Reading>>,
    events: u64,
    ended: Option<Result<(), Arc<Error>>>,
}

#[derive(Debug)]
struct Events {
    items: Vec<SubscriptionEvent>,
    _retained: Arc<Retained>,
}

#[derive(Debug)]
struct Reading {
    generation: u64,
    frame: Value,
    identity: [u8; 32],
    _retained: Arc<Retained>,
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    generation: u64,
    checkpoint: Option<u64>,
}

/// Held by connection admission, so cancel releases demand before ID reuse.
#[derive(Debug)]
pub(super) struct Member {
    registry: Arc<Subscriptions>,
    key: Key,
    demand: Arc<Demand>,
    pending: Arc<Mutex<Pending>>,
}

#[derive(Debug)]
pub(super) struct Delivery {
    latest: watch::Receiver<Latest>,
    pending: Arc<Mutex<Pending>>,
    events: broadcast::Receiver<Arc<Events>>,
    delivered_events: u64,
    select: Option<Vec<String>>,
    status: Option<Vec<WorkExecutionStatus>>,
}

impl Subscriptions {
    pub(super) fn new(hosted: Arc<HostedSessions>) -> Self {
        Self {
            hosted,
            ..Self::default()
        }
    }

    pub(super) fn join(
        self: &Arc<Self>,
        id: &str,
        query: Read,
        select: Option<Vec<String>>,
        origin: SubscriptionOrigin,
    ) -> Result<(Member, Delivery)> {
        // Reads are isolated from request attribution. The service's process
        // environment is fixed; paths and all wire arguments distinguish demand.
        // Share the full all-Machines reading even when clients select different paths.
        let (query, select, delivery_select, status) = match query {
            Read::MachinesState { status } => {
                (Read::MachinesState { status: None }, None, select, status)
            }
            query => (query, select, None, None),
        };
        let key = Key::new(&query, &select, origin)?;
        let mut entries = lock(&self.demands);
        let demand = entries
            .entry(key.clone())
            .or_insert_with(|| {
                let requested = Arc::new(Mutex::new(Requested::default()));
                let wake = Arc::new(Notify::new());
                let cancelled = Arc::new(AtomicBool::new(false));
                let (latest, receiver) = watch::channel(Latest::default());
                let (events, _) = broadcast::channel(16);
                let revisions = (key.origin == SubscriptionOrigin::Local
                    && (query.follows_task() || matches!(query, Read::MachinesState { .. })))
                .then(|| self.revisions(&key.database));
                let task = tokio::spawn(
                    Producer {
                        registry: Arc::downgrade(self),
                        key: key.clone(),
                        id: id.to_owned(),
                        requested: requested.clone(),
                        wake: wake.clone(),
                        cancelled: cancelled.clone(),
                        latest,
                        events: events.clone(),
                    }
                    .run(query, select, revisions),
                );
                Arc::new(Demand {
                    requested,
                    wake,
                    latest: receiver,
                    events,
                    cancelled,
                    task: task.abort_handle(),
                    consumers: AtomicUsize::new(0),
                })
            })
            .clone();
        demand.consumers.fetch_add(1, Ordering::Relaxed);
        let mut requested = lock(&demand.requested);
        requested.generation += 1;
        let pending = Arc::new(Mutex::new(Pending {
            generation: requested.generation,
            checkpoint: None,
        }));
        drop(requested);
        demand.wake.notify_one();
        let delivery = {
            // Publication holds this watch lock while enqueueing occurrences.
            // A joining consumer starts at the current edge, without replay.
            let latest = demand.latest.borrow();
            Delivery {
                latest: demand.latest.clone(),
                pending: pending.clone(),
                events: demand.events.subscribe(),
                delivered_events: latest.events,
                select: delivery_select,
                status,
            }
        };
        Ok((
            Member {
                registry: self.clone(),
                key,
                demand,
                pending,
            },
            delivery,
        ))
    }

    /// Last Machine bodies in the full reading held for active subscribers.
    pub(super) fn held_machines(&self) -> HashMap<String, MachineState> {
        let Ok(key) = Key::new(
            &Read::MachinesState { status: None },
            &None,
            SubscriptionOrigin::Local,
        ) else {
            return HashMap::new();
        };
        let reading = lock(&self.demands)
            .get(&key)
            .and_then(|demand| demand.latest.borrow().reading.clone());
        let Some(entries) = reading.as_ref().and_then(|r| r.frame["body"].as_array()) else {
            return HashMap::new();
        };
        entries
            .iter()
            .filter_map(|entry| {
                let body = entry["reading"].get("value")?;
                Some((
                    entry["machine"].as_str()?.to_owned(),
                    MachineState::deserialize(body).ok()?,
                ))
            })
            .collect()
    }

    // Ownership entries and Task moves advance the planning revision. Reuses
    // `read_stream`'s shared store observer without spawning a separate thread.
    fn revisions(
        &self,
        database: &std::path::Path,
    ) -> Arc<watch::Receiver<Option<StoreRevisions>>> {
        let mut shared = lock(&self.revisions);
        if let Some(revisions) = shared.upgrade() {
            return revisions;
        }
        let revisions = Arc::new(loopflow_execution::read_stream::watch_revisions(database));
        *shared = Arc::downgrade(&revisions);
        revisions
    }

    fn retire(&self, key: &Key, cancelled: &Arc<AtomicBool>) {
        let mut entries = lock(&self.demands);
        if entries
            .get(key)
            .is_some_and(|entry| Arc::ptr_eq(&entry.cancelled, cancelled))
        {
            entries.remove(key);
        }
    }
}

impl Key {
    fn new(read: &Read, select: &Option<Vec<String>>, origin: SubscriptionOrigin) -> Result<Self> {
        Ok(Self {
            origin,
            read: serde_json::to_vec(&(read, select))?,
            clock: read.reading_clock(),
            database: loopflow_execution::store::database_path_from_env()?,
            directory: std::env::current_dir()?,
        })
    }
}

impl Member {
    pub(super) fn checkpoint(&self, checkpoint: u64) -> bool {
        let mut requested = lock(&self.demand.requested);
        if requested.closed {
            return false;
        }
        requested.generation += 1;
        requested.marked = requested.generation;
        *lock(&self.pending) = Pending {
            generation: requested.generation,
            checkpoint: Some(checkpoint),
        };
        self.demand.wake.notify_one();
        true
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        let mut entries = lock(&self.registry.demands);
        if self.demand.consumers.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.demand.cancelled.store(true, Ordering::Release);
            self.demand.task.abort();
            if entries
                .get(&self.key)
                .is_some_and(|entry| Arc::ptr_eq(entry, &self.demand))
            {
                entries.remove(&self.key);
            }
        }
    }
}

impl Delivery {
    pub(super) async fn run(
        mut self,
        id: String,
        outgoing: Outbox,
        scope: Vec<u8>,
        resume: Option<String>,
    ) {
        #[cfg(test)]
        if let Some(mut pause) =
            super::service::subscription_measurement::take_pause(&id, "terminal-delivery")
        {
            self.latest
                .wait_for(|latest| latest.ended.is_some())
                .await
                .unwrap();
            tokio::task::spawn_blocking(move || pause.wait())
                .await
                .unwrap();
        }
        let result = self.deliver(&id, &outgoing, &scope, resume).await;
        if let Err(failure) = result {
            let _ = deliver(
                &outgoing,
                ServerMessage::error(Some(id), unavailable(failure)),
            )
            .await;
        }
    }

    async fn deliver(
        &mut self,
        id: &str,
        outgoing: &Outbox,
        scope: &[u8],
        mut resume: Option<String>,
    ) -> Result<()> {
        let mut acknowledged = false;
        let mut sent = None;
        let mut answered = 0;
        loop {
            // Release the watch borrow before waiting on this consumer's socket.
            let latest = self.latest.borrow_and_update().clone();
            if latest.ready && !acknowledged {
                deliver(
                    outgoing,
                    ServerMessage::Response {
                        id: id.into(),
                        trace_id: loopflow_model::id::TraceId::default(),
                        result: Value::Null,
                        revisions: None,
                    },
                )
                .await?;
                acknowledged = true;
            }
            let pending = *lock(&self.pending);
            let fresh = latest
                .reading
                .as_ref()
                .is_some_and(|reading| reading.generation >= pending.generation);
            if let Some(reading) = latest.reading {
                let mut projected = None;
                let identity = if self.select.is_some() || self.status.is_some() {
                    if let Some(body) = reading.frame.get("body").filter(|body| !body.is_null()) {
                        let filtered = if let Some(status) = &self.status {
                            let mut readings =
                                Vec::<MachineReading<MachineState>>::deserialize(body)?;
                            super::machines::filter(&mut readings, Some(status));
                            Some(serde_json::to_value(readings)?)
                        } else {
                            None
                        };
                        projected = match &self.select {
                            Some(paths) => Some(loopflow_execution::engine::select::select(
                                filtered.as_ref().unwrap_or(body),
                                paths,
                            )),
                            None => filtered,
                        };
                    }
                    ReadingClock::Fleet
                        .identity(reading.frame["unavailable"].as_str(), projected.as_ref())?
                } else {
                    reading.identity
                };
                let unseen_failure = latest.ended.as_ref().is_some_and(Result::is_err)
                    && reading.frame["unavailable"].is_string()
                    && sent != Some(identity);
                if (fresh && (answered < pending.generation || sent != Some(identity)))
                    || unseen_failure
                {
                    let reservation = outgoing.wait().await?;
                    let mut frame = reading.frame.clone();
                    if let Some(body) = projected {
                        frame["body"] = body;
                    }
                    frame["answers"] = if fresh {
                        pending.checkpoint.map(Value::from).unwrap_or(Value::Null)
                    } else {
                        Value::Null
                    };
                    let checkpoint = reading_checkpoint(scope, identity);
                    let unchanged = resume.take().as_ref() == Some(&checkpoint)
                        && frame["answers"].is_null()
                        && frame["unavailable"].is_null();
                    if !unchanged {
                        outgoing
                            .deliver(
                                ServerMessage::Reading {
                                    id: id.into(),
                                    resume: checkpoint,
                                    frame,
                                },
                                reservation,
                            )
                            .await?;
                    }
                    answered = pending.generation;
                    sent = Some(identity);
                }
            }
            // Joins and checkpoints can withhold an admitted reading. Keep its
            // occurrences queued until the consumer receives the fresh state.
            if (!fresh || sent.is_none()) && latest.ended.is_none() {
                self.latest.changed().await?;
                continue;
            }
            while self.delivered_events < latest.events {
                let events = self.events.try_recv().map_err(|_| {
                    anyhow::anyhow!(
                        "subscription fell behind its events; subscribe again for current state"
                    )
                })?;
                let reservation = outgoing.wait().await?;
                reservation.batch();
                for event in &events.items {
                    outgoing
                        .deliver(
                            ServerMessage::Event {
                                id: id.into(),
                                seq: 0,
                                event: event.clone(),
                            },
                            reservation.clone(),
                        )
                        .await?;
                }
                self.delivered_events += 1;
            }
            if let Some(ended) = latest.ended {
                return match ended {
                    Ok(()) => deliver(outgoing, ServerMessage::Ended { id: id.into() }).await,
                    Err(error) => Err(anyhow::anyhow!((*error).clone())),
                };
            }
            self.latest.changed().await?;
        }
    }
}

/// Runtime and SQLite destruction must finish off the async workers, including
/// when an admitted setup finishes after cancellation.
#[derive(Debug)]
struct Held(Option<Subscription>);
impl std::ops::Deref for Held {
    type Target = Subscription;
    fn deref(&self) -> &Subscription {
        self.0
            .as_ref()
            .expect("subscription held until final release")
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        let mut release = Release(self.0.take());
        tokio::task::spawn_blocking(move || drop(release.0.take()));
    }
}

// A shutting-down runtime rejects blocking jobs by dropping their closures on
// the caller's thread. Even that final release must run outside an async worker.
// Join only on this shutdown path, so service teardown also finishes destruction.
struct Release(Option<Subscription>);
impl Drop for Release {
    fn drop(&mut self) {
        if let Some(subscription) = self.0.take() {
            std::thread::spawn(move || drop(subscription))
                .join()
                .expect("subscription cleanup thread does not panic");
        }
    }
}

async fn wait_planning_change(
    revisions: &mut watch::Receiver<Option<StoreRevisions>>,
    last_planning: &mut Option<i64>,
) -> Result<(), watch::error::RecvError> {
    loop {
        revisions.changed().await?;
        let next = revisions.borrow_and_update().map(|rev| rev.planning);
        if next != *last_planning {
            *last_planning = next;
            return Ok(());
        }
    }
}

#[derive(Debug)]
struct Producer {
    registry: Weak<Subscriptions>,
    key: Key,
    id: String,
    requested: Arc<Mutex<Requested>>,
    wake: Arc<Notify>,
    cancelled: Arc<AtomicBool>,
    latest: watch::Sender<Latest>,
    events: broadcast::Sender<Arc<Events>>,
}

impl Producer {
    async fn run(
        self,
        mut query: Read,
        select: Option<Vec<String>>,
        revisions: Option<Arc<watch::Receiver<Option<StoreRevisions>>>>,
    ) {
        let machine = match self.key.origin {
            SubscriptionOrigin::Local => query.take_machine(),
            _ => None,
        };
        let result = match (machine, revisions) {
            (Some(machine), _) => self.on_machine(machine, query, select).await,
            (None, Some(revisions)) if matches!(query, Read::MachinesState { .. }) => {
                self.machines(revisions.as_ref().clone()).await
            }
            (None, Some(revisions)) => self.follow(query, select, revisions.as_ref().clone()).await,
            (None, None) => self.here(query, select).await,
        };
        if let Some(registry) = self.registry.upgrade() {
            registry.retire(&self.key, &self.cancelled);
        }
        lock(&self.requested).closed = true;
        self.latest.send_modify(|latest| {
            latest.ended = Some(result.map_err(|error| Arc::new(unavailable(error))));
        });
    }

    async fn machines(&self, mut revisions: watch::Receiver<Option<StoreRevisions>>) -> Result<()> {
        use super::machines::{held, named, resolve, roster, PeerWatch, Roster, RECONNECT};
        use loopflow_execution::observe::Cache;
        use tokio::time::{interval_at, Instant, MissedTickBehavior};

        let mut last_planning = revisions.borrow_and_update().map(|rev| rev.planning);
        let local_wake = Arc::new(Notify::new());
        let mut refresh = interval_at(Instant::now() + RECONNECT, RECONNECT);
        refresh.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let Roster {
            local: mut local_machine,
            peers: machines,
        } = tokio::task::spawn_blocking(|| Cache::shared().read_once(roster)).await??;
        let mut peers = BTreeMap::new();
        PeerWatch::reconcile(&mut peers, machines, &self.wake);
        self.latest.send_modify(|latest| latest.ready = true);

        // Healthy peers can join the first reading. A slow handshake never holds up local state.
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            while peers.values().any(|peer| !peer.connected_or_failed()) {
                self.wake.notified().await;
            }
        })
        .await;

        let mut local = None;
        let mut frame = own_frame(None, None)?;
        let mut subscription = None;
        let mut retry_local = true;
        let mut applied = 0;
        let mut pull_local = true;
        let mut roster_changed = true;
        loop {
            let (generation, marked) = {
                let requested = lock(&self.requested);
                (requested.generation, requested.marked)
            };
            let force = generation > applied;
            let should_pull_local = force
                || (pull_local && subscription.is_some())
                || (retry_local && subscription.is_none());
            let peers_changed = peers.values().any(PeerWatch::changed);
            if should_pull_local || roster_changed || peers_changed {
                let room = Materializing::reserve().await?;
                let mut local_changed = false;
                if should_pull_local {
                    let wake = local_wake.clone();
                    let pull = subscription.take();
                    let job = tokio::task::spawn_blocking(move || {
                        let pull = match pull {
                            Some(pull) => pull,
                            None => Held(Some(Read::MachineStateGet { status: None }.subscribe(
                                None,
                                None,
                                move || wake.notify_one(),
                            )?)),
                        };
                        let update = if force {
                            pull.refresh(generation)
                        } else {
                            pull.pull()
                        };
                        anyhow::Ok(((!pull.ended()).then_some(pull), update.frame))
                    });
                    let confirm = async {
                        if marked > applied {
                            futures_util::future::join_all(
                                peers.values().map(|peer| peer.confirm(marked)),
                            )
                            .await;
                        }
                    };
                    let (result, ()) = tokio::join!(AbortOnDropHandle::new(job), confirm);
                    let answer = match result? {
                        Ok((pull, update)) => {
                            subscription = pull;
                            update.map(|update| {
                                frame = serde_json::from_slice(&update)?;
                                if let Some(reason) = frame["unavailable"].take().as_str() {
                                    anyhow::bail!("{reason}");
                                }
                                Ok(serde_json::from_value(frame["body"].take())?)
                            })
                        }
                        Err(error) => Some(Err(error)),
                    };
                    if let Some(answer) = answer {
                        local = Some(resolve(&local_machine, answer, || {
                            local.as_ref().and_then(held)
                        }));
                        local_changed = true;
                    }
                }
                retry_local = false;
                applied = generation;
                let peers_changed = peers_changed || peers.values().any(PeerWatch::changed);
                if let Some(local) = local
                    .as_ref()
                    .filter(|_| force || local_changed || roster_changed || peers_changed)
                {
                    let readings = std::iter::once(named(&local_machine, local.clone()))
                        .chain(peers.values_mut().map(PeerWatch::reading))
                        .collect::<Vec<_>>();
                    let mut fleet = frame.clone();
                    fleet["body"] = serde_json::to_value(readings)?;
                    self.publish(Some(fleet), Vec::new(), applied, room)?;
                } else {
                    drop(room);
                }
            }
            pull_local = false;
            roster_changed = false;
            tokio::select! {
                _ = local_wake.notified() => {
                    pull_local = true;
                    continue;
                }
                _ = self.wake.notified() => continue,
                changed = wait_planning_change(&mut revisions, &mut last_planning) => changed?,
                // Machine preferences can change outside the store revision stream.
                _ = refresh.tick() => retry_local = true,
            }
            let Roster {
                local,
                peers: machines,
            } = tokio::task::spawn_blocking(|| Cache::shared().read_once(roster)).await??;
            let peers_changed = PeerWatch::reconcile(&mut peers, machines, &self.wake);
            roster_changed = peers_changed || local != local_machine;
            local_machine = local;
        }
    }

    async fn place(&self, query: Read) -> Result<Option<Read>> {
        let SubscriptionOrigin::Repository(repository) = &self.key.origin else {
            return Ok(Some(query));
        };
        let repository = repository.clone();
        let cancelled = self.cancelled.clone();
        #[cfg(test)]
        let mut pause = super::service::subscription_measurement::take_pause(&self.id, "placement");
        let job = tokio::task::spawn_blocking(move || {
            if cancelled.load(Ordering::Acquire) {
                return Ok(None);
            }
            #[cfg(test)]
            if let Some(pause) = &mut pause {
                pause.wait();
            }
            place_peer_read(query, &repository).map(Some)
        });
        // When the last consumer leaves, discard placement still queued on the pool.
        Ok(AbortOnDropHandle::new(job).await??)
    }

    // Join and terminal retirement hold the registry before the generation.
    // A request admitted before this cut gets a trailing read; after it, a join
    // gets a new Subscription and an old checkpoint is no longer admitted.
    fn finish(&self, generation: u64) -> bool {
        let registry = self.registry.upgrade();
        let mut entries = registry.as_ref().map(|registry| lock(&registry.demands));
        let mut requested = lock(&self.requested);
        if requested.generation != generation {
            return false;
        }
        requested.closed = true;
        if let Some(entries) = &mut entries {
            if entries
                .get(&self.key)
                .is_some_and(|entry| Arc::ptr_eq(&entry.cancelled, &self.cancelled))
            {
                entries.remove(&self.key);
            }
        }
        true
    }

    async fn follow(
        &self,
        query: Read,
        select: Option<Vec<String>>,
        mut revisions: watch::Receiver<Option<StoreRevisions>>,
    ) -> Result<()> {
        let resolve = || {
            let mut query = query.clone();
            tokio::task::spawn_blocking(move || query.peer_route())
        };
        let mut last_planning = revisions.borrow_and_update().map(|rev| rev.planning);
        let mut route = resolve().await??;
        loop {
            let generation = lock(&self.requested).generation;
            let current = route.clone();
            let active = async {
                match current {
                    Some(route) => {
                        let mut placed = query.clone();
                        let (placed, machine, sender, route) =
                            tokio::task::spawn_blocking(move || {
                                let (machine, sender) = placed.address_peer(route.clone())?;
                                anyhow::Ok((placed, machine, sender, route))
                            })
                            .await??;
                        self.peer(&machine, placed, select.clone(), Some((sender, &route)))
                            .await
                            .map_err(|error| client::unavailable_on(&machine, error))
                    }
                    None => self.here(query.clone(), select.clone()).await,
                }
            };
            tokio::pin!(active);
            let next = loop {
                tokio::select! {
                    biased;
                    changed = wait_planning_change(&mut revisions, &mut last_planning) => {
                        changed?;
                        let next = resolve().await??;
                        if next != route { break next; }
                    }
                    result = &mut active => {
                        let failure = match result {
                            Err(failure) if route.is_some()
                                && Error::refused(&failure, ErrorCode::Unavailable).code
                                    == ErrorCode::Unavailable => failure,
                            other => return other,
                        };
                        self.peer_unavailable(failure, generation).await?;
                        tokio::select! {
                            changed = wait_planning_change(&mut revisions, &mut last_planning) => changed?,
                            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                        }
                        break resolve().await??;
                    }
                }
            };
            route = next;
        }
    }

    async fn on_machine(
        &self,
        id: MachineId,
        query: Read,
        select: Option<Vec<String>>,
    ) -> Result<()> {
        loop {
            let generation = lock(&self.requested).generation;
            let id = id.clone();
            let peer = tokio::task::spawn_blocking(move || {
                crate::lf::commands::work_route::explicit_peer(&id)
            })
            .await??;
            let Some(peer) = peer else {
                return self.here(query, select).await;
            };
            match self.peer(&peer, query.clone(), select.clone(), None).await {
                Err(failure)
                    if Error::refused(&failure, ErrorCode::Unavailable).code
                        == ErrorCode::Unavailable =>
                {
                    self.peer_unavailable(client::unavailable_on(&peer, failure), generation)
                        .await?;
                    tokio::time::sleep(super::machines::RECONNECT).await;
                }
                other => return other,
            }
        }
    }

    async fn peer_unavailable(&self, failure: anyhow::Error, generation: u64) -> Result<()> {
        let frame = own_frame(Some(failure.to_string()), None)?;
        let room = Materializing::reserve().await?;
        // Keep checkpoints answered by the lost stream. A newer checkpoint
        // needs a reading from the next attempt.
        let generation = self
            .latest
            .borrow()
            .reading
            .as_ref()
            .map_or(generation, |reading| reading.generation.max(generation));
        self.latest.send_modify(|latest| latest.ready = true);
        self.publish(Some(frame), Vec::new(), generation, room)
    }

    async fn peer(
        &self,
        machine: &Machine,
        query: Read,
        select: Option<Vec<String>>,
        placement: Option<(Sender, &loopflow_execution::durable::TaskExecutionRoute)>,
    ) -> Result<()> {
        let mut generation = lock(&self.requested).generation;
        let mut asked = generation;
        let placed = query.clone();
        let (sender, route) = match placement {
            Some((sender, route)) => (Some(sender), Some(route)),
            None => (None, None),
        };
        let mut peer = super::peers::PeerSubscription::open(machine, sender, query, select).await?;
        self.latest.send_modify(|latest| latest.ready = true);
        loop {
            let requested = lock(&self.requested).generation;
            if requested > asked {
                peer.checkpoint(requested).await?;
                asked = requested;
            }
            let message = tokio::select! {
                _ = self.wake.notified() => continue,
                message = peer.receive() => message?,
            };
            let room = Materializing::reserve().await?;
            let message = match message {
                ServerMessage::Bulk { ticket, .. } => {
                    let machine = machine.clone();
                    tokio::task::spawn_blocking(move || {
                        client::Connection::fetch_peer(
                            &machine,
                            &ticket,
                            Some(std::time::Instant::now() + super::peers::READ_TIME),
                        )
                    })
                    .await??
                }
                message => message,
            };
            match message {
                ServerMessage::Reading { mut frame, .. } => {
                    if let Some(answer) = frame["answers"].as_u64() {
                        generation = answer;
                    }
                    if let (Some(body), Some(route)) = (frame.get_mut("body"), route) {
                        placed.localize_peer_reading(body, machine, route)?;
                    }
                    self.publish(Some(frame), Vec::new(), generation, room)?;
                }
                ServerMessage::Event { event, .. } => {
                    self.publish(None, vec![event], generation, room)?
                }
                ServerMessage::Ended { .. } => return Ok(()),
                _ => anyhow::bail!("unexpected message on peer subscription"),
            }
        }
    }

    // A Task with no checkout here yet reads null and waits on the planning
    // revision, which a recorded checkout advances; the same ID then goes live.
    async fn files(&self, issue: String, select: Option<Vec<String>>) -> Result<()> {
        let wake = self.wake.clone();
        let mut revisions = match self.registry.upgrade() {
            Some(registry) => registry.revisions(&self.key.database).as_ref().clone(),
            None => return Ok(()),
        };
        let mut last_planning = revisions.borrow_and_update().map(|rev| rev.planning);
        let mut files = tokio::task::spawn_blocking(move || {
            loopflow_execution::ops::task::TaskFilesWatch::open(&issue, move || wake.notify_one())
        })
        .await??;
        self.latest.send_modify(|latest| latest.ready = true);
        loop {
            let generation = lock(&self.requested).generation;
            let room = Materializing::reserve().await?;
            let (returned, body) = tokio::task::spawn_blocking(move || {
                let body = serde_json::to_value(files.reading()?)?;
                anyhow::Ok((files, body))
            })
            .await??;
            files = returned;
            let body = match &select {
                Some(paths) => loopflow_execution::engine::select::select(&body, paths),
                None => body,
            };
            self.publish(
                Some(own_frame(None, Some(&body))?),
                Vec::new(),
                generation,
                room,
            )?;
            tokio::select! {
                _ = self.wake.notified() => {}
                changed = wait_planning_change(&mut revisions, &mut last_planning) => changed?,
            }
        }
    }

    async fn continuity(&self, session: LfSessionId, select: Option<Vec<String>>) -> Result<()> {
        let Some(registry) = self.registry.upgrade() else {
            return Ok(());
        };
        // Only admission of an untracked Session needs the durable registry.
        let state =
            tokio::task::spawn_blocking(move || registry.hosted.continuity.subscribe(session))
                .await??;
        self.watched(state, select, |state| Ok(serde_json::to_value(state)?))
            .await
    }

    async fn live_tail(&self, session: LfSessionId, select: Option<Vec<String>>) -> Result<()> {
        let Some(registry) = self.registry.upgrade() else {
            return Ok(());
        };
        let mut state = registry
            .hosted
            .live_tail
            .subscribe(session, registry.hosted.terminals.clone());
        drop(registry);
        state.wait_for(Option::is_some).await?;
        self.watched(state, select, |reading| {
            match reading.as_ref().expect("waited for the initial live tail") {
                Ok(tail) => Ok(serde_json::to_value(tail)?),
                Err(error) => Err(error.clone().into()),
            }
        })
        .await
    }

    async fn watched<T>(
        &self,
        mut state: watch::Receiver<T>,
        select: Option<Vec<String>>,
        body: impl Fn(&T) -> Result<Value>,
    ) -> Result<()> {
        loop {
            let generation = lock(&self.requested).generation;
            let room = Materializing::reserve().await?;
            let body = body(&state.borrow_and_update())?;
            let body = match &select {
                Some(paths) => loopflow_execution::engine::select::select(&body, paths),
                None => body,
            };
            self.latest.send_if_modified(|latest| {
                let changed = !latest.ready;
                latest.ready = true;
                changed
            });
            self.publish(
                Some(own_frame(None, Some(&body))?),
                Vec::new(),
                generation,
                room,
            )?;
            tokio::select! {
                _ = self.wake.notified() => {}
                changed = state.changed() => changed?,
            }
        }
    }

    async fn here(&self, query: Read, select: Option<Vec<String>>) -> Result<()> {
        let Some(query) = self.place(query).await? else {
            return Ok(());
        };
        match query {
            Read::TaskFilesWatch { issue } => return self.files(issue, select).await,
            Read::WorkspaceFilesWatch { workspace_id, .. } => {
                let task = tokio::task::spawn_blocking(move || {
                    loopflow_execution::ops::workspace::task_of(&workspace_id)
                })
                .await??;
                return self.files(task.to_string(), select).await;
            }
            Read::SessionContinuity {
                session_id: session,
                ..
            } => return self.continuity(session, select).await,
            Read::SessionLiveTail {
                session_id: session,
                ..
            } => return self.live_tail(session, select).await,
            _ => {}
        }
        let Self {
            id: _id,
            requested,
            wake,
            cancelled,
            latest,
            ..
        } = self;
        let ends = query.clone();
        let terminals = self
            .registry
            .upgrade()
            .and_then(|registry| registry.hosted.terminals.clone());
        let mut viewers = match (&query, &terminals) {
            (
                Read::SessionShow {
                    session_id: session,
                    ..
                },
                Some(terminals),
            ) => Some(terminals.observe_viewers(session).await?),
            _ => None,
        };
        #[cfg(test)]
        let mut pause = super::service::subscription_measurement::take_pause(_id, "setup");
        let notify = wake.clone();
        let cancel = cancelled.clone();
        let headroom = Materializing::reserve().await?;
        let setup = tokio::task::spawn_blocking(move || {
            let _headroom = headroom;
            if cancel.load(Ordering::Acquire) {
                return Ok(None);
            }
            #[cfg(test)]
            if let Some(pause) = &mut pause {
                pause.wait();
            }
            let (subscription, work) = loopflow_storage::instrumentation::capture(|| {
                loopflow_execution::journal::request::isolate(|| {
                    query.subscribe(terminals, select, move || notify.notify_one())
                })
            });
            subscription.map(|subscription| Some((Arc::new(Held(Some(subscription))), work)))
        });
        let Some((subscription, mut pending_work)) = AbortOnDropHandle::new(setup).await?? else {
            return Ok(());
        };
        latest.send_modify(|latest| latest.ready = true);
        let mut applied = 0;
        loop {
            let mut viewers_changed = false;
            if lock(requested).generation <= applied {
                tokio::select! {
                    _ = wake.notified() => {}
                    result = async {
                        match &mut viewers {
                            Some(viewers) => viewers.changed().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        result?;
                        viewers_changed = true;
                    }
                }
            }
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let generation = lock(requested).generation;
            let force = generation > applied || viewers_changed;
            let pull = subscription.clone();
            let cancel = cancelled.clone();
            #[cfg(test)]
            let mut pause = super::service::subscription_measurement::take_pause(_id, "pull");
            let headroom = Materializing::reserve().await?;
            let job = tokio::task::spawn_blocking(move || {
                if cancel.load(Ordering::Acquire) {
                    return (
                        Default::default(),
                        headroom,
                        loopflow_storage::instrumentation::SqlWork {
                            statements: 0,
                            rows: 0,
                        },
                    );
                }
                #[cfg(test)]
                if let Some(pause) = &mut pause {
                    pause.wait();
                }
                let (update, work) = loopflow_storage::instrumentation::capture(|| {
                    loopflow_execution::journal::request::isolate(|| {
                        if force {
                            pull.refresh(generation)
                        } else {
                            pull.pull()
                        }
                    })
                });
                (update, headroom, work)
            });
            let (update, headroom, work) = AbortOnDropHandle::new(job).await?;
            pending_work.statements += work.statements;
            pending_work.rows += work.rows;
            applied = generation;
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let mut reason = None;
            let mut last = false;
            let mut frame = update
                .frame
                .map(|bytes| serde_json::from_slice::<Value>(&bytes))
                .transpose()?;
            if let Some(frame) = &mut frame {
                frame["work"] = serde_json::to_value(pending_work.receipt())?;
                pending_work = loopflow_storage::instrumentation::SqlWork {
                    statements: 0,
                    rows: 0,
                };
                reason = frame["unavailable"].as_str().map(str::to_owned);
                last = reason.is_none() && ends.ends_after(&frame["body"]);
            }
            self.publish(frame, update.events, generation, headroom)?;
            if subscription.ended() {
                anyhow::bail!(
                    "{}",
                    reason.unwrap_or_else(|| "the subscription ended".into())
                );
            }
            if last && self.finish(applied) {
                return Ok(());
            }
        }
    }

    fn publish(
        &self,
        frame: Option<Value>,
        events: Vec<SubscriptionEvent>,
        generation: u64,
        headroom: Materializing,
    ) -> Result<()> {
        let mut bytes = frame
            .as_ref()
            .map(serde_json::to_vec)
            .transpose()?
            .map_or(0, |bytes| bytes.len());
        for event in &events {
            bytes += serde_json::to_vec(event)?.len() + 1024;
            anyhow::ensure!(
                bytes <= MAX_BULK,
                "subscription event batch exceeds retained bytes; subscribe again for current state"
            );
        }
        let retained = Arc::new(headroom.retain(bytes)?);
        let mut reading = None;
        if let Some(mut frame) = frame {
            let reason = frame["unavailable"].as_str();
            // Internal generations never appear in a consumer's envelope.
            let identity = self.key.clock.identity(reason, frame.get("body"))?;
            frame["answers"] = Value::Null;
            reading = Some(Arc::new(Reading {
                generation,
                frame,
                identity,
                _retained: retained.clone(),
            }));
        }
        if reading.is_some() || !events.is_empty() {
            self.latest.send_modify(|latest| {
                if let Some(reading) = reading {
                    latest.reading = Some(reading);
                }
                if !events.is_empty() {
                    let _ = self.events.send(Arc::new(Events {
                        items: events,
                        _retained: retained,
                    }));
                    latest.events += 1;
                }
            });
        }
        Ok(())
    }
}

/// A reading this server makes itself rather than from a store subscription.
fn own_frame(unavailable: Option<String>, body: Option<&Value>) -> Result<Value> {
    Ok(serde_json::to_value(
        loopflow_execution::read_stream::SubscriptionFrame {
            answers: None,
            unavailable,
            body,
            work: None,
            read_at: None,
        },
    )?)
}

#[cfg(test)]
mod tests {
    use std::sync::{atomic::Ordering, Arc};
    use std::time::Duration;

    use serde_json::Value;
    use tokio::sync::mpsc;
    use tokio::task::JoinHandle;

    use super::{Delivery, Member, ReadingClock, SubscriptionOrigin, Subscriptions};
    use crate::lf::commands::read::Read;
    use crate::server::outbox::Outbox;
    use crate::server::service::subscription_measurement::pause;
    use crate::server::wire::ServerMessage;
    use loopflow_execution::performance::subscription_measurement as meter;
    use loopflow_storage::sqlite::SqliteStore;

    /// A subscription that needs no directory and reads an empty home.
    fn history() -> Read {
        Read::SessionHistory(crate::lf::commands::activity::HistoryWindow {
            since: "7d".into(),
            limit: 50,
            wave: None,
            project: None,
            task: None,
        })
    }

    async fn receive(messages: &mut mpsc::Receiver<crate::server::outbox::Frame>) -> ServerMessage {
        let frame = messages.recv().await.unwrap();
        let message = serde_json::from_str(&frame.payload.into_line(&mut 0).unwrap()).unwrap();
        drop(frame.reservation);
        let _ = frame.delivered.send(());
        message
    }

    struct Consumer {
        member: Member,
        messages: mpsc::Receiver<super::super::outbox::Frame>,
        delivery: JoinHandle<()>,
    }
    impl Consumer {
        fn new(
            registry: &Arc<Subscriptions>,
            id: &str,
            read: Read,
            select: Option<Vec<String>>,
        ) -> Self {
            let (member, delivery) = registry
                .join(id, read, select, SubscriptionOrigin::Local)
                .unwrap();
            Self::from_join(member, delivery, id)
        }
        fn from_join(member: Member, delivery: Delivery, id: &str) -> Self {
            let (outgoing, messages) = Outbox::new();
            let delivery = tokio::spawn(delivery.run(id.into(), outgoing, Vec::new(), None));
            Self {
                member,
                messages,
                delivery,
            }
        }
        async fn next(&mut self) -> ServerMessage {
            tokio::time::timeout(Duration::from_secs(10), receive(&mut self.messages))
                .await
                .unwrap()
        }
        async fn initial(&mut self) -> Value {
            assert!(matches!(self.next().await, ServerMessage::Response { .. }));
            self.reading().await
        }
        async fn reading(&mut self) -> Value {
            let ServerMessage::Reading { frame, .. } = self.next().await else {
                panic!("expected reading")
            };
            frame
        }
    }
    impl Drop for Consumer {
        fn drop(&mut self) {
            self.delivery.abort();
        }
    }

    fn with_store<F: std::future::Future<Output = ()>>(body: impl FnOnce(SqliteStore) -> F) {
        let _env = loopflow_test_support::env_lock().lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let _home = loopflow_execution::config::environment::EnvVarGuard::set(
            "LF_HOME",
            home.path().to_str().unwrap(),
        );
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("loopflow.db"))
                .unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(2)
            .enable_all()
            .build()
            .unwrap();
        meter::ENABLED.store(true, Ordering::Relaxed);
        let before = meter::snapshot();
        runtime.block_on(body(store));
        // Joins every admitted blocking job and destructor before checking release,
        // rather than treating SQLITE_TRACE_CLOSE as completed destruction.
        drop(runtime);
        let work = meter::snapshot().since(before);
        meter::ENABLED.store(false, Ordering::Relaxed);
        assert_eq!(stage(&work, "runtime_build"), 0);
        assert_eq!(stage(&work, "reader_setup"), stage(&work, "reader_drop"));
    }

    fn stage(work: &meter::Snapshot, name: &str) -> u64 {
        work.stages.get(name).map_or(0, |count| count.count)
    }

    fn sessions() -> Read {
        Read::SessionList {
            task: None,
            directory: "/".into(),
            headless: true,
            after: None,
            limit: None,
        }
    }

    #[tokio::test]
    async fn events_survive_coalescing_or_end_a_lagging_consumer() {
        use super::{Events, Latest, Pending, Retained};
        use crate::server::wire::SubscriptionEvent;
        use loopflow_storage::work::task::{TaskId, TaskPrId};
        use std::sync::Mutex;

        for count in [2, 17] {
            let (latest, receiver) = tokio::sync::watch::channel(Latest::default());
            let (events, pending_events) = tokio::sync::broadcast::channel(16);
            let delivery = Delivery {
                latest: receiver,
                pending: Arc::new(Mutex::new(Pending {
                    generation: 1,
                    checkpoint: None,
                })),
                events: pending_events,
                delivered_events: 0,
                select: None,
                status: None,
            };
            // Several publications happen before this consumer can deliver.
            for number in 1..=count {
                latest.send_modify(|latest| {
                    events
                        .send(Arc::new(Events {
                            items: vec![SubscriptionEvent::TaskShipped {
                                task_id: TaskId::parse("task_11111111111111111111111111111111")
                                    .unwrap(),
                                pr_id: TaskPrId::new(),
                                number,
                                url: format!("https://example.com/pull/{number}"),
                                merge_commit: number.to_string(),
                            }],
                            _retained: Arc::new(Retained::empty()),
                        }))
                        .unwrap();
                    latest.ready = true;
                    latest.events += 1;
                });
            }
            latest.send_modify(|latest| latest.ended = Some(Ok(())));
            let (outgoing, mut messages) = Outbox::new();
            let task = tokio::spawn(delivery.run("events".into(), outgoing, Vec::new(), None));
            assert!(matches!(
                receive(&mut messages).await,
                ServerMessage::Response { .. }
            ));
            if count == 2 {
                for expected in 1..=count {
                    assert!(matches!(
                        receive(&mut messages).await,
                        ServerMessage::Event {
                            event: SubscriptionEvent::TaskShipped { number, .. }, ..
                        } if number == expected
                    ));
                }
                assert!(matches!(
                    receive(&mut messages).await,
                    ServerMessage::Ended { .. }
                ));
            } else {
                assert!(matches!(
                    receive(&mut messages).await,
                    ServerMessage::Error { .. }
                ));
            }
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_pending_checkpoint_keeps_events_after_their_reading() {
        use super::{Events, Latest, Pending, Reading, Retained};
        use std::sync::Mutex;

        let reading = |generation| {
            let frame = serde_json::json!({
                "answers": null, "unavailable": null, "body": generation
            });
            Arc::new(Reading {
                generation,
                identity: ReadingClock::Default
                    .identity(None, frame.get("body"))
                    .unwrap(),
                frame,
                _retained: Arc::new(Retained::empty()),
            })
        };
        let (latest, receiver) = tokio::sync::watch::channel(Latest {
            ready: true,
            reading: Some(reading(1)),
            events: 0,
            ended: None,
        });
        let (events, pending_events) = tokio::sync::broadcast::channel(16);
        let pending = Arc::new(Mutex::new(Pending {
            generation: 1,
            checkpoint: None,
        }));
        let delivery = Delivery {
            latest: receiver,
            pending: pending.clone(),
            events: pending_events,
            delivered_events: 0,
            select: None,
            status: None,
        };
        let (outgoing, mut messages) = Outbox::new();
        let run = delivery.run("ordered".into(), outgoing, Vec::new(), None);
        tokio::pin!(run);
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Response { .. }
        ));
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Reading { .. }
        ));
        assert!(futures_util::poll!(&mut run).is_pending());

        // A checkpoint arrives while the preceding read is still in flight.
        *pending.lock().unwrap() = Pending {
            generation: 3,
            checkpoint: Some(9),
        };
        events
            .send(Arc::new(Events {
                items: vec![crate::server::wire::SubscriptionEvent::Unknown],
                _retained: Arc::new(Retained::empty()),
            }))
            .unwrap();
        latest.send_modify(|latest| {
            latest.reading = Some(reading(2));
            latest.events = 1;
        });
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(
            messages.try_recv().is_err(),
            "events must wait for the withheld reading"
        );

        latest.send_modify(|latest| {
            latest.reading = Some(reading(3));
            latest.ended = Some(Ok(()));
        });
        assert!(futures_util::poll!(&mut run).is_pending());
        let ServerMessage::Reading { frame, .. } = receive(&mut messages).await else {
            panic!("event overtook its reading");
        };
        assert_eq!(frame["answers"], 9);
        assert_eq!(frame["body"], 3);
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Event { .. }
        ));
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Ended { .. }
        ));
        run.await;
    }

    #[tokio::test]
    async fn timestamp_only_refresh_does_not_send_unsolicited_sibling_readings() {
        use super::{Latest, Pending, Reading};
        use std::sync::Mutex;
        let (latest, receiver) = tokio::sync::watch::channel(Latest::default());
        let (outgoing, mut messages) = Outbox::new();
        let delivery = Delivery {
            latest: receiver,
            events: tokio::sync::broadcast::channel(16).1,
            delivered_events: 0,
            select: None,
            status: None,
            pending: Arc::new(Mutex::new(Pending {
                generation: 1,
                checkpoint: None,
            })),
        };
        let task = tokio::spawn(delivery.run("quiet".into(), outgoing, Vec::new(), None));
        let reading = |generation, at| {
            let frame = serde_json::json!({"answers": null, "unavailable": null, "body": {
                "generated_at": at, "evidence_age_secs": at,
                "condition": { "observed_at": at, "state": "ready" }, "title": "same"
            }});
            let identity = ReadingClock::Default
                .identity(None, frame.get("body"))
                .unwrap();
            Arc::new(Reading {
                generation,
                frame,
                identity,
                _retained: Arc::new(super::Retained::empty()),
            })
        };
        latest.send_replace(Latest {
            ready: true,
            events: 0,
            reading: Some(reading(1, 10)),
            ended: None,
        });
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Response { .. }
        ));
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Reading { .. }
        ));
        latest.send_replace(Latest {
            ready: true,
            events: 0,
            reading: Some(reading(2, 20)),
            ended: Some(Ok(())),
        });
        // End is an ordered barrier proving the changed timestamp was processed.
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Ended { .. }
        ));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_terminal_failure_sends_its_last_reading_without_answering_a_later_checkpoint() {
        use super::{Latest, Pending, Reading};
        use std::sync::Mutex;
        let frame =
            serde_json::json!({"answers": null, "unavailable": "snapshot failed", "body": null});
        let identity = ReadingClock::Default
            .identity(Some("snapshot failed"), None)
            .unwrap();
        let (latest, receiver) = tokio::sync::watch::channel(Latest {
            ready: true,
            events: 0,
            reading: Some(Arc::new(Reading {
                generation: 1,
                frame,
                identity,
                _retained: Arc::new(super::Retained::empty()),
            })),
            ended: Some(Err(Arc::new(loopflow_execution::engine::Error::new(
                loopflow_execution::engine::ErrorCode::Unavailable,
                "snapshot failed",
            )))),
        });
        let (outgoing, mut messages) = Outbox::new();
        let delivery = Delivery {
            latest: receiver,
            events: tokio::sync::broadcast::channel(16).1,
            delivered_events: 0,
            select: None,
            status: None,
            pending: Arc::new(Mutex::new(Pending {
                generation: 2,
                checkpoint: Some(9),
            })),
        };
        let task = tokio::spawn(delivery.run("failed".into(), outgoing, Vec::new(), None));
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Response { .. }
        ));
        let ServerMessage::Reading { frame, .. } = receive(&mut messages).await else {
            panic!("missing final failure reading")
        };
        assert!(frame["answers"].is_null());
        assert_eq!(frame["unavailable"], "snapshot failed");
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Error { .. }
        ));
        task.await.unwrap();
        drop(latest);
    }

    #[tokio::test]
    async fn a_published_failure_is_not_repeated_when_the_stream_ends() {
        use super::{Latest, Pending, Reading};
        use std::sync::Mutex;

        let reason = Some("snapshot failed".to_owned());
        let identity = ReadingClock::Default
            .identity(reason.as_deref(), None)
            .unwrap();
        let (latest, receiver) = tokio::sync::watch::channel(Latest {
            ready: true,
            events: 0,
            reading: Some(Arc::new(Reading {
                generation: 1,
                frame: serde_json::json!({
                    "answers": null, "unavailable": reason, "body": null
                }),
                identity,
                _retained: Arc::new(super::Retained::empty()),
            })),
            ended: None,
        });
        let pending = Arc::new(Mutex::new(Pending {
            generation: 1,
            checkpoint: None,
        }));
        let (outgoing, mut messages) = Outbox::new();
        let task = tokio::spawn(
            Delivery {
                latest: receiver,
                events: tokio::sync::broadcast::channel(16).1,
                delivered_events: 0,
                select: None,
                status: None,
                pending: pending.clone(),
            }
            .run("failed".into(), outgoing, Vec::new(), None),
        );
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Response { .. }
        ));
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Reading { .. }
        ));

        // The failure was already delivered when a later checkpoint arrived.
        *pending.lock().unwrap() = Pending {
            generation: 2,
            checkpoint: Some(9),
        };
        latest.send_modify(|value| {
            value.ended = Some(Err(Arc::new(loopflow_execution::engine::Error::new(
                loopflow_execution::engine::ErrorCode::Unavailable,
                "snapshot failed",
            ))));
        });
        assert!(matches!(
            receive(&mut messages).await,
            ServerMessage::Error { .. }
        ));
        task.await.unwrap();
    }

    #[test]
    fn protocol_p1_fleet_keeps_peer_readings_when_the_local_projection_fails() {
        use crate::server::peers::tests::peer_script;
        use loopflow_execution::store::machines::{add_machine, local_machine};
        use loopflow_model::durable::MachineId;

        with_store(|store| {
            Box::pin(async move {
                let local_machine = local_machine(&store).unwrap().id;
                let peer = MachineId::new();
                add_machine(&store, &peer, "mini", "Fixture Mini").unwrap();
                let bin = tempfile::tempdir().unwrap();
                let _path = peer_script(
                    bin.path(),
                    Some(&peer),
                    r#"body='{"observed_at":42,"read_at":{"planning":4},"works":[],"unbound_workspaces":[],"unbound_sessions":[],"provider_limits":[],"disk":null}'
IFS= read -r incoming
id=${incoming#*'"id":"'}
id=${id%%'"'*}
case "$incoming" in
  *'"type":"subscribe"'*)
    printf '{"type":"response","id":"%s","trace_id":"00000000-0000-0000-0000-000000000001","result":null,"revisions":null}\n' "$id"
    printf '{"type":"reading","id":"%s","resume":"idle","frame":{"answers":null,"unavailable":null,"body":%s}}\n' "$id" "$body"
    while IFS= read -r mark; do
        generation=${mark#*'"mark":'}
        generation=${generation%\}}
        printf '{"type":"reading","id":"%s","resume":"confirmed","frame":{"answers":%s,"unavailable":null,"body":{"observed_at":43,"read_at":{"planning":4},"works":[],"unbound_workspaces":[],"unbound_sessions":[],"provider_limits":[],"disk":null}}}\n' "$id" "$generation"
    done
    ;;
  *) printf '{"type":"response","id":"%s","trace_id":"00000000-0000-0000-0000-000000000001","result":%s,"revisions":null}\n' "$id" "$body" ;;
esac
while IFS= read -r ignored; do :; done"#,
                );
                let registry = Arc::new(Subscriptions::default());
                let read = Read::MachinesState { status: None };
                let mut consumer = Consumer::new(&registry, "fleet", read.clone(), None);
                let mut initial = consumer.initial().await;
                while initial["body"][1]["reading"]["kind"] != "live" {
                    initial = consumer.reading().await;
                }
                assert_eq!(initial["body"][0]["machine"], local_machine.as_str());
                assert_eq!(initial["body"][0]["reading"]["kind"], "live");
                assert_eq!(initial["body"][1]["machine"], peer.as_str());
                assert_eq!(initial["body"][1]["reading"]["kind"], "live");

                // Idle past the freshness lease without an unsolicited demotion.
                tokio::time::sleep(Duration::from_secs(5)).await;
                // Break a projection table without breaking roster reads.
                store
                    .conn
                    .lock()
                    .unwrap()
                    .execute_batch(
                        "ALTER TABLE agent_limit_recoveries RENAME TO held_agent_limit_recoveries",
                    )
                    .unwrap();
                assert!(consumer.member.checkpoint(1));
                let cached = loop {
                    let frame = consumer.reading().await;
                    if frame["answers"] == 1 {
                        break frame;
                    }
                };
                assert!(cached["unavailable"].is_null(), "{cached}");
                assert_eq!(cached["body"][0]["reading"]["kind"], "cached");
                assert_eq!(cached["body"][1]["reading"]["kind"], "live");
                assert_eq!(cached["body"][1]["reading"]["value"]["observed_at"], 43);

                let held = registry.clone();
                let once = tokio::task::spawn_blocking(move || {
                    super::super::machines::read(None, &Default::default(), || held.held_machines())
                })
                .await
                .unwrap()
                .unwrap();
                assert_eq!(once[0]["reading"]["kind"], "cached");
                assert_eq!(once[1]["reading"]["kind"], "live");
                drop(consumer);
                let mut cold = Consumer::new(&registry, "cold", read, None);
                let mut frame = cold.initial().await;
                while frame["body"][1]["reading"]["kind"] != "live" {
                    frame = cold.reading().await;
                }
                assert!(frame["unavailable"].is_null(), "{frame}");
                assert_eq!(frame["body"][0]["reading"]["kind"], "unreachable");
            })
        });
    }

    #[test]
    fn identical_demand_shares_setup_and_coalesces_independent_checkpoints() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                let setup = pause("first", "setup");
                let before = meter::snapshot();
                let mut first = Consumer::new(&registry, "first", history(), None);
                setup.entered.await.unwrap();
                let mut second = Consumer::new(&registry, "second", history(), None);
                let mut quiet = Consumer::new(&registry, "quiet", history(), None);
                setup.release.send(()).unwrap();
                first.initial().await;
                second.initial().await;
                quiet.initial().await;
                let work = meter::snapshot().since(before);
                assert_eq!(stage(&work, "runtime_build"), 0);
                assert_eq!(stage(&work, "reader_setup"), 1);
                assert_eq!(stage(&work, "projection"), 1);

                let before = meter::snapshot();
                let pull = pause("first", "pull");
                assert!(first.member.checkpoint(900));
                pull.entered.await.unwrap();
                for id in (0..100).rev() {
                    assert!(first.member.checkpoint(id));
                }
                assert!(second.member.checkpoint(0));
                pull.release.send(()).unwrap();
                assert_eq!(first.reading().await["answers"], 0);
                assert_eq!(second.reading().await["answers"], 0);
                assert_eq!(stage(&meter::snapshot().since(before), "projection"), 2);
                // A sibling's checkpoint must not send an unchanged reading here.
                assert!(
                    tokio::time::timeout(Duration::from_millis(100), quiet.messages.recv())
                        .await
                        .is_err()
                );
                drop(first);
                assert!(second.member.checkpoint(7));
                assert_eq!(second.reading().await["answers"], 7);
                drop(second);
                drop(quiet);
                assert!(super::lock(&registry.demands).is_empty());
            })
        });
    }

    #[test]
    fn production_sqlite_pulls_progress_with_saturated_outer_pool() {
        with_store(|store| {
            Box::pin(async move {
                store.test_session(
                    "visible",
                    &loopflow_execution::session_record::new_artifact_key(),
                );
                let registry = Arc::new(Subscriptions::default());
                let mut first = Consumer::new(&registry, "saturated", sessions(), None);
                first.initial().await;
                let (entered, began) = tokio::sync::oneshot::channel();
                let (release, wait) = std::sync::mpsc::channel();
                let held = tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(15)).unwrap();
                });
                began.await.unwrap();
                let pull = pause("saturated", "pull");
                first.member.checkpoint(1);
                pull.entered.await.unwrap();
                // Both outer slots are held. The production pull must execute its
                // nested run_sqlite on Reader's independent execution capacity.
                pull.release.send(()).unwrap();
                let progressed =
                    tokio::time::timeout(Duration::from_secs(5), receive(&mut first.messages))
                        .await;
                release.send(()).unwrap();
                held.await.unwrap();
                let message = progressed.expect("production pull deadlocked on the outer pool");
                let ServerMessage::Reading { frame, .. } = message else {
                    panic!("expected reading")
                };
                assert_eq!(frame["answers"], 1);
                assert!(frame["body"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["id"] == "visible"));
                let mut sibling =
                    Consumer::new(&registry, "sibling", sessions(), Some(vec!["id".into()]));
                let selected = sibling.initial().await;
                assert!(selected["body"].as_array().unwrap().iter().all(|row| row
                    .as_object()
                    .unwrap()
                    .len()
                    == 1));
            })
        });
    }

    #[test]
    fn reader_cleanup_finishes_even_when_the_outer_runtime_rejects_jobs() {
        with_store(|_store| {
            Box::pin(async {
                let before = meter::snapshot();
                let (held, stopped) = tokio::task::spawn_blocking(|| {
                    let runtime = tokio::runtime::Runtime::new().unwrap();
                    let stopped = runtime.handle().clone();
                    drop(runtime);
                    let subscription = sessions().subscribe(None, None, || {}).unwrap();
                    assert!(subscription.pull().frame.is_some());
                    (super::Held(Some(subscription)), stopped)
                })
                .await
                .unwrap();
                // Still inside an async task, but Tokio can no longer admit the
                // destructor to this pool. Drop must complete without a runtime panic.
                let entered = stopped.enter();
                drop(held);
                drop(entered);
                let work = meter::snapshot().since(before);
                assert_eq!(stage(&work, "runtime_build"), 0);
                assert_eq!(stage(&work, "reader_setup"), 1);
                assert_eq!(stage(&work, "reader_drop"), 1);
            })
        });
    }

    #[test]
    fn distinct_arguments_selection_and_service_lifetimes_do_not_alias() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                let other_service = Arc::new(Subscriptions::default());
                let before = meter::snapshot();
                let mut first = Consumer::new(&registry, "one", sessions(), None);
                let mut different_arguments = Consumer::new(
                    &registry,
                    "two",
                    Read::SessionList {
                        task: None,
                        directory: "/".into(),
                        headless: false,
                        after: None,
                        limit: None,
                    },
                    None,
                );
                let mut different_select =
                    Consumer::new(&registry, "three", sessions(), Some(vec!["title".into()]));
                let mut other = Consumer::new(&other_service, "one", sessions(), None);
                for consumer in [
                    &mut first,
                    &mut different_arguments,
                    &mut different_select,
                    &mut other,
                ] {
                    consumer.initial().await;
                }
                let work = meter::snapshot().since(before);
                assert_eq!(stage(&work, "runtime_build"), 0);
                assert_eq!(stage(&work, "reader_setup"), 4);
                drop(first);
                drop(different_arguments);
                drop(different_select);
                assert!(super::lock(&registry.demands).is_empty());
                other.member.checkpoint(1);
                assert_eq!(other.reading().await["answers"], 1);
            })
        });
    }

    #[test]
    fn cancelling_identical_consumers_and_reusing_a_key_never_joins_old_work() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                for stage_name in ["setup", "pull"] {
                    let held = pause("old", stage_name);
                    let first = Consumer::new(&registry, "old", sessions(), None);
                    held.entered.await.unwrap();
                    let mut sibling = Consumer::new(&registry, "sibling", sessions(), None);
                    drop(first);
                    held.release.send(()).unwrap();
                    sibling.initial().await;
                    assert!(sibling.member.checkpoint(4));
                    assert_eq!(sibling.reading().await["answers"], 4);
                    drop(sibling);
                    assert!(super::lock(&registry.demands).is_empty());

                    let held = pause("old", stage_name);
                    let first = Consumer::new(&registry, "old", sessions(), None);
                    held.entered.await.unwrap();
                    drop(first);
                    let mut replacement = Consumer::new(&registry, "old", sessions(), None);
                    replacement.initial().await;
                    held.release.send(()).unwrap();
                    held.finished.await.unwrap();
                    replacement.member.checkpoint(2);
                    assert_eq!(replacement.reading().await["answers"], 2);
                    drop(replacement);
                }
            })
        });
    }

    #[test]
    fn slow_delivery_keeps_latest_state_without_blocking_a_sibling() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                let mut slow = Consumer::new(&registry, "slow", sessions(), None);
                let mut fast = Consumer::new(&registry, "fast", sessions(), None);
                fast.initial().await;
                // Slow has a one-message output queue, with at most one send held
                // by its delivery task and one shared latest reading behind that.
                for checkpoint in 0..32 {
                    slow.member.checkpoint(checkpoint);
                    fast.member.checkpoint(checkpoint);
                    assert_eq!(fast.reading().await["answers"], checkpoint);
                }
                assert_eq!(slow.messages.len(), 1);
                assert!(matches!(slow.next().await, ServerMessage::Response { .. }));
                loop {
                    if slow.reading().await["answers"] == 31 {
                        break;
                    }
                }
                drop(slow);
                fast.member.checkpoint(0);
                assert_eq!(fast.reading().await["answers"], 0);
            })
        });
    }

    #[test]
    fn failed_read_recovers_and_terminal_joins_receive_fresh_final_readings() {
        with_store(|store| {
            Box::pin(async move {
                let registry = Arc::new(Subscriptions::default());
                let id = loopflow_model::durable::TaskId::new();
                let read = Read::TaskWait {
                    issue: id.to_string(),
                    until: loopflow_execution::ops::task::TaskWaitUntil::Terminal,
                };
                let mut first = Consumer::new(
                    &registry,
                    "terminal",
                    read.clone(),
                    Some(vec!["task.title".into()]),
                );
                assert!(first.initial().await["unavailable"].is_string());
                let repo = loopflow_test_support::TestRepo::new();
                // Hold the reader before creating the Task so it cannot deliver
                // an unsolicited reading between creation and completion.
                let held = pause("terminal", "pull");
                assert!(first.member.checkpoint(8));
                held.entered.await.unwrap();
                store
                    .create_task(&loopflow_storage::work::task::NewTask {
                        parent_task_id: None,
                        repository_id: loopflow_execution::repository::location::ensure_repository(
                            &store,
                            repo.path().to_str().unwrap(),
                        )
                        .unwrap(),
                        id: id.clone(),
                        project_id: None,
                        title: "Recovered".into(),
                        description: String::new(),
                        due_date: None,
                    })
                    .unwrap();
                store
                    .conn
                    .lock()
                    .unwrap()
                    .execute(
                        "UPDATE tasks SET planning_state='completed' WHERE id=?1",
                        [id.as_str()],
                    )
                    .unwrap();
                // Join and another checkpoint while a terminal read is in flight.
                let mut joined = Consumer::new(
                    &registry,
                    "joined",
                    read.clone(),
                    Some(vec!["task.title".into()]),
                );
                assert!(first.member.checkpoint(0));
                held.release.send(()).unwrap();
                let recovered = first.reading().await;
                assert!(recovered["unavailable"].is_null(), "{recovered}");
                assert_eq!(recovered["answers"], 0);
                assert_eq!(
                    recovered["body"]["reached"], true,
                    "ending fields survive select"
                );
                assert_eq!(joined.initial().await["body"]["reached"], true);
                assert!(matches!(first.next().await, ServerMessage::Ended { .. }));
                assert!(matches!(joined.next().await, ServerMessage::Ended { .. }));
                assert!(!first.member.checkpoint(9));
                assert!(super::lock(&registry.demands).is_empty());
                let mut replacement =
                    Consumer::new(&registry, "terminal", read, Some(vec!["task.title".into()]));
                drop(first);
                drop(joined);
                assert_eq!(replacement.initial().await["body"]["reached"], true);
                assert!(matches!(
                    replacement.next().await,
                    ServerMessage::Ended { .. }
                ));
            })
        });
    }

    #[test]
    fn setup_errors_do_not_poison_the_next_admission() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                for _ in 0..4 {
                    let mut refused = Consumer::new(&registry, "reuse", Read::MachineSelf, None);
                    assert!(matches!(refused.next().await, ServerMessage::Error { .. }));
                    assert!(super::lock(&registry.demands).is_empty());
                    let mut valid = Consumer::new(&registry, "reuse", sessions(), None);
                    valid.initial().await;
                    drop(refused);
                    valid.member.checkpoint(1);
                    assert_eq!(valid.reading().await["answers"], 1);
                    drop(valid);
                    assert!(super::lock(&registry.demands).is_empty());
                }
            })
        });
    }
}
