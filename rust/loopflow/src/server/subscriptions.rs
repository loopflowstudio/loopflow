//! One production Subscription per exact demand, with independent delivery.
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{watch, Notify};
use tokio::task::AbortHandle;
use tokio_util::task::AbortOnDropHandle;

use super::outbox::{Materializing, Outbox, Retained};
use super::service::{deliver, lock, place_peer_read, reading_checkpoint, unavailable};
use super::wire::ServerMessage;
use super::HostedSessions;
use crate::lf::commands::read::Read;
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client;
use loopflow_execution::read_stream::{ReadingClock, Subscription};
use loopflow_model::contract::{FleetState, MachineState, WorkExecutionStatus};
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_model::id::{LfSessionId, WorkspaceId};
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
    cancelled: Arc<AtomicBool>,
    task: AbortHandle,
    consumers: AtomicUsize,
}

#[derive(Debug, Clone, Default)]
struct Latest {
    ready: bool,
    reading: Option<Arc<Reading>>,
    ended: Option<Result<(), Arc<Error>>>,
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
        origin: SubscriptionOrigin,
    ) -> Result<(Member, Delivery)> {
        // Reads are isolated from request attribution. The service's process
        // environment is fixed; paths and all wire arguments distinguish demand.
        // Share the full all-Machines reading even when clients filter it differently.
        let (query, status) = match query {
            Read::MachinesState { status } => (Read::MachinesState { status: None }, status),
            query => (query, None),
        };
        let key = Key::new(&query, origin)?;
        let mut entries = lock(&self.demands);
        let demand = entries
            .entry(key.clone())
            .or_insert_with(|| {
                let requested = Arc::new(Mutex::new(Requested::default()));
                let wake = Arc::new(Notify::new());
                let cancelled = Arc::new(AtomicBool::new(false));
                let (latest, receiver) = watch::channel(Latest::default());
                let revisions = (key.origin == SubscriptionOrigin::Local
                    && (query.routing_work().is_some()
                        || matches!(query, Read::MachinesState { .. })))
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
                    }
                    .run(query, revisions),
                );
                Arc::new(Demand {
                    requested,
                    wake,
                    latest: receiver,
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
        let delivery = Delivery {
            latest: demand.latest.clone(),
            pending: pending.clone(),
            status,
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

    pub(super) fn held_local(&self) -> Option<MachineState> {
        let key = Key::new(
            &Read::MachinesState { status: None },
            SubscriptionOrigin::Local,
        )
        .ok()?;
        let reading = lock(&self.demands)
            .get(&key)?
            .latest
            .borrow()
            .reading
            .clone()?;
        // The fleet producer always puts this Machine first.
        MachineState::deserialize(&reading.frame["body"]["machines"][0]["reading"]["value"]).ok()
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
    fn new(read: &Read, origin: SubscriptionOrigin) -> Result<Self> {
        Ok(Self {
            origin,
            read: serde_json::to_vec(read)?,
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
        if let Some(mut pause) = super::pauses::take_pause(&id, "terminal-delivery") {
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
                let identity = if let Some(status) = &self.status {
                    if let Some(body) = reading.frame.get("body").filter(|body| !body.is_null()) {
                        let mut fleet = FleetState::deserialize(body)?;
                        fleet.filter(status);
                        projected = Some(serde_json::to_value(fleet)?);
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
}

impl Producer {
    async fn run(
        self,
        mut query: Read,
        revisions: Option<Arc<watch::Receiver<Option<StoreRevisions>>>>,
    ) {
        let machine = match self.key.origin {
            SubscriptionOrigin::Local => query.take_machine(),
            _ => None,
        };
        let result = match (machine, revisions) {
            (Some(machine), _) => self.on_machine(machine, query).await,
            (None, Some(revisions)) if matches!(query, Read::MachinesState { .. }) => {
                self.machines(revisions.as_ref().clone()).await
            }
            (None, Some(revisions)) => self.follow(query, revisions.as_ref().clone()).await,
            (None, None) => self.here(query).await,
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
        use super::machines::{named, resolve, roster, PeerWatch, Roster, RECONNECT};
        use loopflow_execution::observe::Cache;
        use loopflow_model::contract::MachineReadingValue;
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
        PeerWatch::reconcile(&mut peers, machines, &self.wake).await?;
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
        let mut fleet_changed = true;
        loop {
            let (generation, marked) = {
                let requested = lock(&self.requested);
                (requested.generation, requested.marked)
            };
            let force = generation > applied;
            let should_pull_local = force
                || (pull_local && subscription.is_some())
                || (retry_local && subscription.is_none());
            fleet_changed |= peers.values().any(PeerWatch::changed);
            if should_pull_local || fleet_changed {
                let room = Materializing::reserve().await?;
                if should_pull_local {
                    let wake = local_wake.clone();
                    let pull = subscription.take();
                    let job = tokio::task::spawn_blocking(move || {
                        let pull = match pull {
                            Some(pull) => pull,
                            None => Held(Some(
                                Read::MachineStateGet { status: None }
                                    .subscribe(None, move || wake.notify_one())?,
                            )),
                        };
                        let update = if force {
                            pull.refresh(generation)
                        } else {
                            pull.pull()
                        };
                        anyhow::Ok(((!pull.ended()).then_some(pull), update))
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
                            local.as_ref().and_then(MachineReadingValue::held).cloned()
                        }));
                        fleet_changed = true;
                    }
                }
                retry_local = false;
                applied = generation;
                if let Some(local) = local
                    .as_ref()
                    .filter(|_| force || fleet_changed || peers.values().any(PeerWatch::changed))
                {
                    let readings = std::iter::once(named(&local_machine, local.clone()))
                        .chain(peers.values_mut().map(PeerWatch::reading))
                        .collect::<Vec<_>>();
                    let mut fleet = frame.clone();
                    fleet["body"] = tokio::task::spawn_blocking(move || {
                        super::machines::assemble(readings, None)
                    })
                    .await??;
                    self.publish(fleet, applied, room)?;
                } else {
                    drop(room);
                }
            }
            pull_local = false;
            fleet_changed = false;
            tokio::select! {
                _ = local_wake.notified() => {
                    pull_local = true;
                    continue;
                }
                _ = self.wake.notified() => continue,
                changed = wait_planning_change(&mut revisions, &mut last_planning) => {
                    changed?;
                    // An unchanged peer report can now belong to a different repository.
                    fleet_changed = true;
                }
                // Machine preferences can change outside the store revision stream.
                _ = refresh.tick() => retry_local = true,
            }
            let Roster {
                local,
                peers: machines,
            } = tokio::task::spawn_blocking(|| Cache::shared().read_once(roster)).await??;
            let peers_changed = PeerWatch::reconcile(&mut peers, machines, &self.wake).await?;
            fleet_changed |= peers_changed || local != local_machine;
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
        let mut pause = super::pauses::take_pause(&self.id, "placement");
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
        mut revisions: watch::Receiver<Option<StoreRevisions>>,
    ) -> Result<()> {
        let resolve = || {
            let query = query.clone();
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
                        let (placed, machine, route) = tokio::task::spawn_blocking(move || {
                            let machine = placed.address_peer(&route)?;
                            anyhow::Ok((placed, machine, route))
                        })
                        .await??;
                        self.peer(&machine, placed, Some(&route))
                            .await
                            .map_err(|error| client::unavailable_on(&machine, error))
                    }
                    None => self.here(query.clone()).await,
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

    async fn on_machine(&self, id: MachineId, query: Read) -> Result<()> {
        loop {
            let generation = lock(&self.requested).generation;
            let id = id.clone();
            let peer = tokio::task::spawn_blocking(move || {
                crate::lf::commands::work_route::explicit_peer(&id)
            })
            .await??;
            let Some(peer) = peer else {
                return self.here(query).await;
            };
            match self.peer(&peer, query.clone(), None).await {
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
        self.publish(frame, generation, room)
    }

    async fn peer(
        &self,
        machine: &Machine,
        query: Read,
        route: Option<&loopflow_execution::durable::TaskExecutionRoute>,
    ) -> Result<()> {
        let mut generation = lock(&self.requested).generation;
        let mut asked = generation;
        let placed = query.clone();
        let repository = route.map(|route| route.repository_id.clone());
        let mut peer = super::peers::PeerSubscription::open(machine, repository, query).await?;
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
                    self.publish(frame, generation, room)?;
                }
                ServerMessage::Ended { .. } => return Ok(()),
                _ => anyhow::bail!("unexpected message on peer subscription"),
            }
        }
    }

    async fn files(&self, workspace: WorkspaceId) -> Result<()> {
        let wake = self.wake.clone();
        let mut revisions = match self.registry.upgrade() {
            Some(registry) => registry.revisions(&self.key.database).as_ref().clone(),
            None => return Ok(()),
        };
        let mut last_planning = revisions.borrow_and_update().map(|rev| rev.planning);
        let mut files = tokio::task::spawn_blocking(move || {
            loopflow_execution::ops::task::TaskFilesWatch::open(
                loopflow_execution::ops::workspace::live(&workspace)?,
                move || wake.notify_one(),
            )
        })
        .await??;
        self.latest.send_modify(|latest| latest.ready = true);
        use loopflow_execution::ops::task::TaskFilesReading;
        use loopflow_execution::read_stream::retry_delay;
        use tokio::time::{sleep_until, Instant};

        const WATCH_INSTALL_WAIT: Duration = Duration::from_secs(2);
        let mut failures = 0u32;
        enum Wait {
            Idle,
            Missing(PathBuf),
            Installing(Instant),
            Stalled,
            Retry(Instant),
        }
        let mut wait = Wait::Idle;
        loop {
            let generation = lock(&self.requested).generation;
            let room = Materializing::reserve().await?;
            let frame;
            (files, frame, wait, failures) = tokio::task::spawn_blocking(move || {
                let live = |body| own_frame(None, Some(&serde_json::to_value(body)?)).map(Some);
                let frame = match files.reading() {
                    Ok(TaskFilesReading::Current(body)) => {
                        failures = 0;
                        wait = Wait::Idle;
                        live(body)?
                    }
                    Ok(TaskFilesReading::Missing(body, path)) => {
                        failures = 0;
                        wait = Wait::Missing(path.join(".git"));
                        live(body)?
                    }
                    Ok(TaskFilesReading::Installing) => {
                        let now = Instant::now();
                        match wait {
                            Wait::Installing(bound) if now < bound => None,
                            Wait::Installing(_) | Wait::Stalled => {
                                wait = Wait::Stalled;
                                Some(own_frame(
                                    Some("filesystem watch is still starting".into()),
                                    None,
                                )?)
                            }
                            _ => {
                                wait = Wait::Installing(now + WATCH_INSTALL_WAIT);
                                None
                            }
                        }
                    }
                    Err(error) => {
                        if Error::refused(&error, ErrorCode::Unavailable).code
                            != ErrorCode::Unavailable
                        {
                            return Err(error);
                        }
                        // Joins, marks and planning writes can re-read the same refusal.
                        if !matches!(wait, Wait::Retry(_)) {
                            failures = failures.saturating_add(1);
                            wait = Wait::Retry(Instant::now() + retry_delay(failures));
                        }
                        Some(own_frame(Some(error.to_string()), None)?)
                    }
                };
                Ok((files, frame, wait, failures))
            })
            .await??;
            if let Some(frame) = frame {
                self.publish(frame, generation, room)?;
            } else {
                drop(room);
            }
            tokio::select! {
                _ = self.wake.notified() => {}
                changed = wait_planning_change(&mut revisions, &mut last_planning) => changed?,
                _ = async {
                    match &wait {
                        Wait::Idle | Wait::Stalled => std::future::pending().await,
                        Wait::Installing(at) | Wait::Retry(at) => sleep_until(*at).await,
                        Wait::Missing(git) => loop {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            if git.exists() { break; }
                        },
                    }
                } => {
                    if matches!(wait, Wait::Retry(_)) {
                        files.retry();
                        wait = Wait::Idle;
                    }
                }
            }
        }
    }

    async fn continuity(&self, session: LfSessionId) -> Result<()> {
        let Some(registry) = self.registry.upgrade() else {
            return Ok(());
        };
        // Only admission of an untracked Session needs the durable registry.
        let state =
            tokio::task::spawn_blocking(move || registry.hosted.continuity.subscribe(session))
                .await??;
        self.watched(state, |state| Ok(serde_json::to_value(state)?))
            .await
    }

    async fn live_tail(&self, session: LfSessionId) -> Result<()> {
        let Some(registry) = self.registry.upgrade() else {
            return Ok(());
        };
        let mut state = registry
            .hosted
            .live_tail
            .subscribe(session, registry.hosted.terminals.clone());
        drop(registry);
        state.wait_for(Option::is_some).await?;
        self.watched(state, |reading| {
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
        body: impl Fn(&T) -> Result<Value>,
    ) -> Result<()> {
        loop {
            let generation = lock(&self.requested).generation;
            let room = Materializing::reserve().await?;
            let body = body(&state.borrow_and_update())?;
            self.latest.send_if_modified(|latest| {
                let changed = !latest.ready;
                latest.ready = true;
                changed
            });
            self.publish(own_frame(None, Some(&body))?, generation, room)?;
            tokio::select! {
                _ = self.wake.notified() => {}
                changed = state.changed() => changed?,
            }
        }
    }

    async fn here(&self, query: Read) -> Result<()> {
        let Some(query) = self.place(query).await? else {
            return Ok(());
        };
        match query {
            Read::WorkspaceFilesWatch { workspace_id, .. } => {
                return self.files(workspace_id).await;
            }
            Read::SessionContinuity {
                session_id: session,
                ..
            } => return self.continuity(session).await,
            Read::SessionLiveTail {
                session_id: session,
                ..
            } => return self.live_tail(session).await,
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
        let mut pause = super::pauses::take_pause(_id, "setup");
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
                    query.subscribe(terminals, move || notify.notify_one())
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
            let mut pause = super::pauses::take_pause(_id, "pull");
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
            if let Some(frame) = frame {
                self.publish(frame, generation, headroom)?;
            }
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

    fn publish(&self, mut frame: Value, generation: u64, headroom: Materializing) -> Result<()> {
        let retained = Arc::new(headroom.retain(serde_json::to_vec(&frame)?.len())?);
        let reason = frame["unavailable"].as_str();
        // Internal generations never appear in a consumer's envelope.
        let identity = self.key.clock.identity(reason, frame.get("body"))?;
        frame["answers"] = Value::Null;
        let reading = Arc::new(Reading {
            generation,
            frame,
            identity,
            _retained: retained,
        });
        self.latest
            .send_modify(|latest| latest.reading = Some(reading));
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
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::Value;
    use tokio::sync::mpsc;
    use tokio::task::JoinHandle;

    use super::{Delivery, Member, ReadingClock, SubscriptionOrigin, Subscriptions};
    use crate::lf::commands::read::Read;
    use crate::server::outbox::Outbox;
    use crate::server::pauses::pause;
    use crate::server::wire::ServerMessage;
    use loopflow_execution::performance::stages;
    use loopflow_storage::sqlite::SqliteStore;

    /// A subscription that needs no directory and reads an empty home.
    fn empty() -> Read {
        Read::MachineStateGet { status: None }
    }

    async fn receive(messages: &mut mpsc::Receiver<crate::server::outbox::Frame>) -> ServerMessage {
        let frame = messages.recv().await.unwrap();
        let message = serde_json::from_str(&frame.line).unwrap();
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
        fn new(registry: &Arc<Subscriptions>, id: &str, read: Read) -> Self {
            let (member, delivery) = registry.join(id, read, SubscriptionOrigin::Local).unwrap();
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
        let before = stages::snapshot();
        runtime.block_on(body(store));
        // Joins every admitted blocking job and destructor before checking release,
        // rather than treating SQLITE_TRACE_CLOSE as completed destruction.
        drop(runtime);
        assert_eq!(
            stages::since(&before, "reader_setup"),
            stages::since(&before, "reader_drop")
        );
    }

    fn files_read(store: &SqliteStore, repo: &loopflow_test_support::TestRepo) -> Read {
        let (_, _, mut task, pr) = loopflow_storage::test_fixture::task();
        task.repository_id =
            loopflow_storage::test_fixture::repository(store, repo.path().to_str().unwrap());
        task.wave_id = None;
        task.project_id = None;
        task.worktree = Some(repo.path().to_owned());
        store.seed_task(&task, &pr, None).unwrap();
        Read::WorkspaceFilesWatch {
            workspace_id: store.workspace_at(repo.path()).unwrap().unwrap().id,
            machine: None,
        }
    }

    async fn check_edit(files: &mut Consumer, repo: &loopflow_test_support::TestRepo, live: Value) {
        assert!(live["unavailable"].is_null(), "{live}");
        assert_eq!(live["body"]["checkout"], serde_json::json!(repo.path()));
        assert!(live["body"]["revision"].is_string());
        repo.create_file("after.txt", "edited");
        let edited = files.reading().await;
        assert!(edited["body"]["revision"].is_string(), "{edited}");
        assert_ne!(edited["body"]["revision"], live["body"]["revision"]);
    }

    #[test]
    fn files_recover_when_a_checkout_missing_at_open_appears() {
        with_store(|store| async move {
            let repo = loopflow_test_support::TestRepo::new();
            let read = files_read(&store, &repo);
            let away = repo.path().with_extension("away");
            std::fs::rename(repo.path(), &away).unwrap();
            let registry = Arc::new(Subscriptions::default());
            let mut files = Consumer::new(&registry, "files", read);
            let missing = files.initial().await;
            assert!(missing["unavailable"].is_null(), "{missing}");
            assert!(missing["body"].is_object());
            assert!(missing["body"]["checkout"].is_null());
            assert!(missing["body"]["revision"].is_null());
            assert_eq!(missing["body"]["scratch_files"], serde_json::json!([]));
            std::fs::rename(&away, repo.path()).unwrap();
            let live = files.reading().await;
            check_edit(&mut files, &repo, live).await;
        });
    }

    #[test]
    fn files_hold_refusal_across_marks_joins_and_retries() {
        with_store(|store| async move {
            let repo = loopflow_test_support::TestRepo::new();
            let read = files_read(&store, &repo);
            let (attempt, mut attempts) = mpsc::unbounded_channel();
            let fault = loopflow_execution::observe::WatchFault::new(repo.path(), move || {
                let _ = attempt.send(std::time::Instant::now());
                Err("watch limit".into())
            });
            let registry = Arc::new(Subscriptions::default());
            let mut files = Consumer::new(&registry, "files", read.clone());
            let refused = files.initial().await;
            assert_eq!(refused["unavailable"], "watch limit", "{refused}");
            assert!(refused["body"].is_null());
            let first = attempts.try_recv().unwrap();
            let second = tokio::time::timeout(Duration::from_secs(5), attempts.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(second.duration_since(first) >= Duration::from_secs(1));
            let mut sibling = Consumer::new(&registry, "sibling", read);
            assert_eq!(sibling.initial().await["unavailable"], "watch limit");
            store
                .conn
                .lock()
                .unwrap()
                .execute("UPDATE tasks SET issue_title='changed'", [])
                .unwrap();
            assert!(files.member.checkpoint(42));
            let answer = files.reading().await;
            assert_eq!(answer["answers"], 42, "{answer}");
            assert_eq!(answer["unavailable"], "watch limit");
            let third = tokio::time::timeout(Duration::from_secs(5), attempts.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(third.duration_since(second) >= Duration::from_secs(2));
            drop(fault);
            let live = files.reading().await;
            check_edit(&mut files, &repo, live).await;
        });
    }

    #[test]
    fn files_stall_leaves_unrelated_reads_responsive_and_resumes() {
        with_store(|store| async move {
            let repo = loopflow_test_support::TestRepo::new();
            let read = files_read(&store, &repo);
            let (release, held) = std::sync::mpsc::channel();
            let held = std::sync::Mutex::new(held);
            let (started, mut installing) = mpsc::unbounded_channel();
            let _fault = loopflow_execution::observe::WatchFault::new(repo.path(), move || {
                let _ = started.send(());
                held.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(8))
                    .map_err(|e| e.to_string())
            });
            let registry = Arc::new(Subscriptions::default());
            let mut files = Consumer::new(&registry, "files", read);
            assert!(matches!(files.next().await, ServerMessage::Response { .. }));
            tokio::time::timeout(Duration::from_secs(5), installing.recv())
                .await
                .unwrap()
                .unwrap();
            let mut other = Consumer::new(&registry, "sessions", sessions());
            let frame = tokio::time::timeout(Duration::from_secs(2), other.initial())
                .await
                .unwrap();
            assert!(frame["unavailable"].is_null(), "{frame}");
            let waiting = files.reading().await;
            assert_eq!(waiting["unavailable"], "filesystem watch is still starting");
            assert!(waiting["body"].is_null());
            release.send(()).unwrap();
            let live = files.reading().await;
            check_edit(&mut files, &repo, live).await;
        });
    }

    fn sessions() -> Read {
        Read::SessionInventory {
            work_id: None,
            machine: None,
            headless: true,
            finished: false,
            since: None,
            after: None,
            limit: 100,
        }
    }

    #[tokio::test]
    async fn a_pending_checkpoint_withholds_the_older_reading() {
        use super::{Latest, Pending, Reading, Retained};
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
            ended: None,
        });
        let pending = Arc::new(Mutex::new(Pending {
            generation: 1,
            checkpoint: None,
        }));
        let delivery = Delivery {
            latest: receiver,
            pending: pending.clone(),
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
        latest.send_modify(|latest| latest.reading = Some(reading(2)));
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(
            messages.try_recv().is_err(),
            "an unanswered checkpoint withholds the older reading"
        );

        latest.send_modify(|latest| {
            latest.reading = Some(reading(3));
            latest.ended = Some(Ok(()));
        });
        assert!(futures_util::poll!(&mut run).is_pending());
        let ServerMessage::Reading { frame, .. } = receive(&mut messages).await else {
            panic!("expected the reading that answers the checkpoint");
        };
        assert_eq!(frame["answers"], 9);
        assert_eq!(frame["body"], 3);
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
    fn cold_fleet_keeps_the_saved_peer_reading_when_the_local_projection_fails() {
        use crate::server::peers::tests::peer_script;
        use loopflow_execution::machine_records::{copies_home, save_peer_reading};
        use loopflow_execution::store::machines::{add_machine, local_machine};
        use loopflow_model::durable::MachineId;

        with_store(|store| {
            Box::pin(async move {
                let local = local_machine(&store).unwrap().id;
                let peer = MachineId::new();
                add_machine(&store, &peer, "mini", "Fixture Mini").unwrap();
                let saved = serde_json::from_str(include_str!(
                    "../../../../tests/fixtures/dto/contract_machine_state.json"
                ))
                .unwrap();
                let home = loopflow_execution::store::lf_home_dir();
                save_peer_reading(&home, &peer, &saved);
                let bin = tempfile::tempdir().unwrap();
                let _path = peer_script(bin.path(), Some(&peer), "exit 1");

                store
                    .conn
                    .lock()
                    .unwrap()
                    .execute_batch(
                        "ALTER TABLE agent_limit_recoveries RENAME TO held_agent_limit_recoveries",
                    )
                    .unwrap();

                let registry = Arc::new(Subscriptions::default());
                let mut consumer =
                    Consumer::new(&registry, "cold", Read::MachinesState { status: None });
                let frame = consumer.initial().await;
                assert!(frame["unavailable"].is_null(), "{frame}");
                let fleet = &frame["body"];
                assert_eq!(fleet["machines"][0]["machine"], local.as_str());
                assert_eq!(fleet["machines"][0]["reading"]["kind"], "unreachable");
                assert_eq!(fleet["machines"][1]["machine"], peer.as_str());
                assert_eq!(
                    fleet["machines"][1]["reading"],
                    serde_json::json!({"kind": "cached", "at": saved.observed_at, "value": saved})
                );
                assert_eq!(fleet["set_aside"]["state"], "unknown");
                assert!(!copies_home(&home, &local).join("reading.json").exists());
            })
        });
    }

    #[test]
    fn a_session_list_subscription_reads_the_machine_that_runs_the_work() {
        use crate::server::peers::tests::peer_script;
        use loopflow_execution::store::machines::add_machine;
        use loopflow_model::durable::{MachineId, TaskId};
        use loopflow_storage::work::task::NewTask;

        with_store(|store| {
            Box::pin(async move {
                let peer = MachineId::new();
                add_machine(&store, &peer, "mini", "Fixture Mini").unwrap();
                let checkout = tempfile::tempdir().unwrap();
                let path = checkout.path().canonicalize().unwrap();
                let repo = path.to_str().unwrap();
                let project =
                    loopflow_execution::test_support::seed_wave_project(&store, repo, "inbox")
                        .unwrap();
                let task = TaskId::new();
                store
                    .create_task(&NewTask {
                        parent_task_id: None,
                        repository_id: loopflow_execution::repository::location::ensure_repository(
                            &store, repo,
                        )
                        .unwrap(),
                        due_date: None,
                        id: task.clone(),
                        project_id: Some(project.id),
                        title: "Runs elsewhere".into(),
                        description: String::new(),
                    })
                    .unwrap();
                let bin = tempfile::tempdir().unwrap();
                let _path = peer_script(
                    bin.path(),
                    Some(&peer),
                    r#"IFS= read -r incoming
id=${incoming#*'"id":"'}
id=${id%%'"'*}
printf '{"type":"response","id":"%s","trace_id":"00000000-0000-0000-0000-000000000001","result":null,"revisions":null}\n' "$id"
printf '{"type":"reading","id":"%s","resume":"idle","frame":{"answers":null,"unavailable":null,"body":{"entries":[{"id":"abc123","open_argv":["/peer/lf","session","resume","abc123"]}],"next":null}}}\n' "$id"
while IFS= read -r ignored; do :; done"#,
                );
                let registry = Arc::new(Subscriptions::default());
                let read = Read::SessionInventory {
                    work_id: Some(loopflow_model::id::WorkId::parse(task.as_str()).unwrap()),
                    machine: Some(peer.clone()),
                    headless: false,
                    finished: false,
                    since: None,
                    after: None,
                    limit: 50,
                };
                let mut consumer = Consumer::new(&registry, "sessions", read);
                let frame = consumer.initial().await;
                assert!(frame["unavailable"].is_null(), "{frame}");
                let argv = &frame["body"]["entries"][0]["open_argv"];
                assert_eq!(argv[1], "open", "{frame}");
                assert_eq!(argv[3], task.as_str(), "{frame}");
            })
        });
    }

    #[test]
    fn identical_demand_shares_setup_and_coalesces_independent_checkpoints() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                let setup = pause("first", "setup");
                let before = stages::snapshot();
                let mut first = Consumer::new(&registry, "first", empty());
                setup.entered.await.unwrap();
                let mut second = Consumer::new(&registry, "second", empty());
                let mut quiet = Consumer::new(&registry, "quiet", empty());
                setup.release.send(()).unwrap();
                first.initial().await;
                second.initial().await;
                quiet.initial().await;
                assert_eq!(stages::since(&before, "reader_setup"), 1);
                assert_eq!(stages::since(&before, "projection"), 1);

                let before = stages::snapshot();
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
                assert_eq!(stages::since(&before, "projection"), 2);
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
                let mut first = Consumer::new(&registry, "saturated", sessions());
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
                assert!(frame["body"]["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["id"] == "visible"));
            })
        });
    }

    #[test]
    fn reader_cleanup_finishes_even_when_the_outer_runtime_rejects_jobs() {
        with_store(|_store| {
            Box::pin(async {
                let before = stages::snapshot();
                let (held, stopped) = tokio::task::spawn_blocking(|| {
                    let runtime = tokio::runtime::Runtime::new().unwrap();
                    let stopped = runtime.handle().clone();
                    drop(runtime);
                    let subscription = sessions().subscribe(None, || {}).unwrap();
                    assert!(subscription.pull().is_some());
                    (super::Held(Some(subscription)), stopped)
                })
                .await
                .unwrap();
                // Still inside an async task, but Tokio can no longer admit the
                // destructor to this pool. Drop must complete without a runtime panic.
                let entered = stopped.enter();
                drop(held);
                drop(entered);
                assert_eq!(stages::since(&before, "reader_setup"), 1);
                assert_eq!(stages::since(&before, "reader_drop"), 1);
            })
        });
    }

    #[test]
    fn distinct_arguments_and_service_lifetimes_do_not_alias() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                let other_service = Arc::new(Subscriptions::default());
                let before = stages::snapshot();
                let mut first = Consumer::new(&registry, "one", sessions());
                let mut different_arguments = Consumer::new(
                    &registry,
                    "two",
                    Read::SessionInventory {
                        work_id: None,
                        machine: None,
                        headless: false,
                        finished: false,
                        since: None,
                        after: None,
                        limit: 100,
                    },
                );
                let mut other = Consumer::new(&other_service, "one", sessions());
                for consumer in [&mut first, &mut different_arguments, &mut other] {
                    consumer.initial().await;
                }
                assert_eq!(stages::since(&before, "reader_setup"), 3);
                drop(first);
                drop(different_arguments);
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
                    let first = Consumer::new(&registry, "old", sessions());
                    held.entered.await.unwrap();
                    let mut sibling = Consumer::new(&registry, "sibling", sessions());
                    drop(first);
                    held.release.send(()).unwrap();
                    sibling.initial().await;
                    assert!(sibling.member.checkpoint(4));
                    assert_eq!(sibling.reading().await["answers"], 4);
                    drop(sibling);
                    assert!(super::lock(&registry.demands).is_empty());

                    let held = pause("old", stage_name);
                    let first = Consumer::new(&registry, "old", sessions());
                    held.entered.await.unwrap();
                    drop(first);
                    let mut replacement = Consumer::new(&registry, "old", sessions());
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
                let mut slow = Consumer::new(&registry, "slow", sessions());
                let mut fast = Consumer::new(&registry, "fast", sessions());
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
    fn setup_errors_do_not_poison_the_next_admission() {
        with_store(|_store| {
            Box::pin(async {
                let registry = Arc::new(Subscriptions::default());
                for _ in 0..4 {
                    let mut refused = Consumer::new(&registry, "reuse", Read::ConfigCatalog {});
                    assert!(matches!(refused.next().await, ServerMessage::Error { .. }));
                    assert!(super::lock(&registry.demands).is_empty());
                    let mut valid = Consumer::new(&registry, "reuse", sessions());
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
