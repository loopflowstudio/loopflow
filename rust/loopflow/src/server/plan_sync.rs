//! The Machine's only hub transport, and the versioned operations it serves.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, Context, Result};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::{Connection, RequestError};
use loopflow_execution::machine::wire::{
    PlanReplicaAction, PlanReplicaAnswer, ServerMessage, ServerOperation,
};
use loopflow_execution::ops::{plan_hub, tracker, work};
use loopflow_execution::repository::location;
use loopflow_execution::store;
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_model::plan::{
    NotTakenRecord, PlanApplyRequest, PlanApplyResponse, PlanChangesRequest, PlanChangesResponse,
    SyncScope, PLAN_PROTOCOL_VERSION,
};
use loopflow_storage::changes::{StoreChanges, StoreWaker};
use loopflow_storage::planning_sync::{TrackerKind, TrackerReading};
use loopflow_storage::sqlite::plan_carriers::{NotTaken, PlanCarrier, PERSONAL_CHANNEL};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::StoreError;
use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

const BUDGET: usize = loopflow_execution::machine::wire::MAX_MESSAGE / 2;
const PULL_EVERY: Duration = Duration::from_secs(15);
const FIRST_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);
const EXCHANGE_DEADLINE: Duration = Duration::from_secs(5);
const RENTAL_EXCHANGE_BUDGET: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(super) struct Handle {
    requests: mpsc::Sender<SyncRequest>,
    reload: Arc<AtomicBool>,
    wake: StoreWaker,
    sequence: watch::Receiver<Result<Option<i64>, Error>>,
}

struct FirstAnswer {
    until: Instant,
    answered: oneshot::Sender<()>,
}

struct SyncRequest {
    first: FirstAnswer,
    directory: PathBuf,
    reply: oneshot::Sender<Result<()>>,
}

impl Handle {
    pub(super) async fn changed(&self, since: Option<i64>) -> Result<i64, Error> {
        let mut sequence = self.sequence.clone();
        let changed = sequence
            .wait_for(|next| match next {
                Ok(next) => next.is_some() && *next != since,
                Err(_) => true,
            })
            .await
            .map_err(super::service::unavailable)?;
        changed
            .clone()
            .map(|seq| seq.expect("a change has a plan sequence"))
    }

    pub(super) async fn sync(&self, directory: Option<PathBuf>) -> Result<()> {
        let Some(directory) = directory else {
            self.reload.store(true, Ordering::Release);
            self.wake.wake();
            return Ok(());
        };
        let (reply, result) = oneshot::channel();
        let until = Instant::now() + EXCHANGE_DEADLINE;
        let (answered, first) = oneshot::channel();
        // Include a full queue and worker setup. An early failure drops the
        // signal and returns its own error through the result channel.
        tokio::time::timeout_at(until.into(), async {
            self.requests
                .send(SyncRequest {
                    directory,
                    reply,
                    first: FirstAnswer { until, answered },
                })
                .await?;
            self.wake.wake();
            let _ = first.await;
            Ok::<_, anyhow::Error>(())
        })
        .await
        .map_err(|_| {
            Error::new(
                ErrorCode::Unavailable,
                "timed out waiting for the hub's first answer",
            )
        })??;
        result.await?
    }

    pub(super) async fn finish(&self) {
        self.wake.wake();
        // The worker owns the receiver until its last exchange returns.
        self.requests.closed().await;
    }
}

pub(super) fn start(stop: CancellationToken) -> Result<Handle> {
    let path = store::default_db_path();
    let changes = StoreChanges::watch(&path);
    let wake = changes.waker();
    let (requests, incoming) = mpsc::channel(16);
    let (sequence, reading) = watch::channel(Ok(None));
    let reload = Arc::new(AtomicBool::new(true));
    let worker = Worker::new(wake.clone(), stop);
    let handle = Handle {
        requests,
        wake,
        sequence: reading,
        reload: reload.clone(),
    };
    std::thread::Builder::new()
        .name("plan-sync".into())
        .spawn(move || {
            loopflow_execution::journal::request::isolate(|| {
                watch(path, changes, incoming, reload, sequence, worker)
            });
        })?;
    tokio::spawn(watch_trackers(handle.sequence.clone()));
    Ok(handle)
}

/// The hub checks the trackers for its bound repositories even while its
/// spokes sleep. Tracker I/O stays off the thread that exchanges their plan.
async fn watch_trackers(sequence: watch::Receiver<Result<Option<i64>, Error>>) {
    while sequence.has_changed().is_ok() {
        tokio::time::sleep(PULL_EVERY).await;
        let checked = loopflow_execution::journal::request::spawn_blocking(|| {
            loopflow_execution::runtime::block_on(async {
                let Some(store) = store::open_existing_store().await? else {
                    return Ok::<_, anyhow::Error>(());
                };
                for repo in store.sqlite.repository_paths()? {
                    if tracker::local_tracker(&store.sqlite, &repo).is_some() {
                        loopflow_execution::ops::tracker_events::sync_repository(
                            &store,
                            &repo.to_string_lossy(),
                        )
                        .await;
                    }
                }
                Ok(())
            })
        })
        .await;
        match checked {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::debug!(%error, "hub tracker pass pending"),
            Err(error) => tracing::debug!(%error, "hub tracker pass stopped"),
        }
    }
}

fn watch(
    path: PathBuf,
    mut changes: StoreChanges,
    mut incoming: mpsc::Receiver<SyncRequest>,
    reload: Arc<AtomicBool>,
    sequence: watch::Sender<Result<Option<i64>, Error>>,
    mut worker: Worker,
) {
    let mut probe = SystemTime::now();
    while !worker.stop.is_cancelled() {
        let now = SystemTime::now();
        let mut request = match incoming.try_recv() {
            Ok(request) if request.reply.is_closed() => continue,
            Ok(request) => Some(request),
            Err(mpsc::error::TryRecvError::Empty) => None,
            Err(mpsc::error::TryRecvError::Disconnected) => return,
        };
        let reconfigure = reload.swap(false, Ordering::AcqRel);
        let refresh = reconfigure || request.is_some() || now >= probe;
        if refresh {
            probe = now + PULL_EVERY;
        }
        let result = (|| -> Result<Option<SystemTime>> {
            let reading = path
                .exists()
                .then(|| {
                    let store = store::open_sqlite(&path)?;
                    let seq = store.plan_change_sequence()?;
                    Ok((store, seq))
                })
                .transpose();
            let next = reading
                .as_ref()
                .map(|pair| pair.as_ref().map(|(_, seq)| *seq))
                .map_err(|error| served_store_error(error, "the serving Machine"));
            let plan_changed = sequence.send_if_modified(|held| {
                if *held == next {
                    return false;
                }
                *held = next;
                true
            });
            let Some((ref store, _)) = reading? else {
                anyhow::ensure!(request.is_none(), "Machine registry is absent");
                return Ok(None);
            };
            if refresh {
                worker.set_hub(store, plan_hub::hub(store)?)?;
                work::refresh_local_usage_rollups(store)?;
            }
            if reconfigure {
                worker.reset();
            }
            let hub_nudged = worker.hub.as_mut().is_some_and(PlanConnection::check_watch);
            if let Some(request) = request.take().filter(|r| !r.reply.is_closed()) {
                let result = if worker.stop.is_cancelled() {
                    Err(anyhow!("Loopflow server is stopping"))
                } else {
                    worker.sync(store, &request.directory, request.first)
                };
                let _ = request.reply.send(result);
            }
            let hub_due = worker.tick(store, refresh, plan_changed, hub_nudged)?;
            let rentals_due = worker.tick_rentals(store, refresh, plan_changed)?;
            Ok(hub_due.into_iter().chain(rentals_due).min())
        })();
        match result {
            Ok(next) => {
                if !incoming.is_empty() {
                    continue;
                }
                let due = next.map_or(probe, |next| probe.min(next));
                changes.wait(due.duration_since(SystemTime::now()).unwrap_or_default());
            }
            Err(error) => {
                if let Some(request) = request {
                    let _ = request.reply.send(Err(error));
                } else {
                    tracing::debug!(%error, "plan sync worker could not read the store");
                }
                changes.wait(FIRST_RETRY);
            }
        }
    }
}

struct Worker {
    wake: StoreWaker,
    stop: CancellationToken,
    hub: Option<PlanConnection>,
    hub_retry: Retry,
    repositories: BTreeMap<String, Retry>,
    due: Option<SystemTime>,
    rentals: HashMap<MachineId, RentalPeer>,
}

impl Worker {
    fn new(wake: StoreWaker, stop: CancellationToken) -> Self {
        Self {
            wake,
            stop,
            hub: None,
            hub_retry: Retry::default(),
            repositories: BTreeMap::new(),
            due: None,
            rentals: HashMap::new(),
        }
    }

    fn set_hub(&mut self, store: &SqliteStore, hub: Machine) -> Result<()> {
        if hub.is_local() && self.hub.is_some() {
            // A previous exchange can finish after the CLI clears its hub.
            store.forget_carrier()?;
        }
        if !hub.is_local() {
            store.select_carrier(
                PERSONAL_CHANNEL,
                &SyncScope::personal_root(),
                hub.id.as_str(),
            )?;
        }
        if let Some(current) = self.hub.as_mut().filter(|current| current.matches(&hub)) {
            current.machine = hub;
        } else if self.hub.is_some() || !hub.is_local() {
            self.hub = (!hub.is_local()).then(|| PlanConnection::held(hub, &self.wake));
            self.reset();
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.hub_retry = Retry::default();
        self.repositories.clear();
        self.due = None;
    }

    fn sync(&mut self, store: &SqliteStore, directory: &Path, first: FirstAnswer) -> Result<()> {
        let Some(client) = self.hub.as_mut() else {
            return Ok(());
        };
        let repo = loopflow_execution::repository::discover(directory)?.to_string();
        anyhow::ensure!(
            Instant::now() < first.until,
            "hub sync timed out in the queue"
        );
        client.first = Some(first);
        client.retry_connection();
        self.hub_retry = Retry::default();
        let hub = client.machine.id.clone();
        let personal = exchange(store, PERSONAL_CHANNEL, &hub, client);
        let repository = if self.stop.is_cancelled() {
            Err(anyhow!("Loopflow server is stopping"))
        } else {
            exchange(store, &repo, &hub, client)
        };
        client.first = None;
        let result = personal.and(repository);
        self.hub_retry.finish(client.disconnected());
        let retry = self.repositories.entry(repo).or_default();
        *retry = Retry::default();
        retry.finish(result.is_err());
        result
    }

    fn tick(
        &mut self,
        store: &SqliteStore,
        refresh: bool,
        changed: bool,
        nudged: bool,
    ) -> Result<Option<SystemTime>> {
        if self.stop.is_cancelled() {
            return Ok(None);
        }
        let Some(client) = self.hub.as_mut() else {
            return Ok(None);
        };
        let now = SystemTime::now();
        if self.hub_retry.blocked(now) {
            return Ok(self.hub_retry.due);
        }
        if !refresh && !changed && !nudged && self.due.is_some_and(|due| due > now) {
            return Ok(self.due);
        }
        client.retry_connection();
        let hub = client.machine.id.clone();
        let repos = store.plan_sync_repositories()?;
        self.repositories
            .retain(|repo, _| repo == PERSONAL_CHANNEL || repos.contains_key(repo));
        let personal_unsent = store.plan_unsent(PERSONAL_CHANNEL, hub.as_str(), 0)?.count > 0;
        for (repo, unsent) in
            std::iter::once((PERSONAL_CHANNEL.into(), personal_unsent)).chain(repos)
        {
            if self.stop.is_cancelled() {
                break;
            }
            if repo != PERSONAL_CHANNEL && !Path::new(&repo).is_dir() {
                self.repositories.remove(&repo);
                continue;
            }
            let retry = self.repositories.entry(repo.clone()).or_default();
            if !retry.ready(now, nudged || (changed && unsent)) {
                continue;
            }
            let result = exchange(store, &repo, &hub, client);
            retry.finish(result.is_err());
            if let Err(error) = result {
                tracing::debug!(%repo, error = %format!("{error:#}"), "plan exchange pending");
            }
        }
        self.hub_retry.finish(client.disconnected());
        self.due = self
            .repositories
            .values()
            .filter_map(|retry| retry.due)
            .min()
            .or(Some(now + PULL_EVERY));
        Ok(if self.hub_retry.blocked(SystemTime::now()) {
            self.hub_retry.due
        } else {
            self.due
        })
    }

    fn tick_rentals(
        &mut self,
        store: &SqliteStore,
        refresh: bool,
        plan_changed: bool,
    ) -> Result<Option<SystemTime>> {
        if self.stop.is_cancelled() {
            return Ok(None);
        }
        if refresh || plan_changed {
            let mut peers = HashMap::new();
            for rental in loopflow_execution::rental::recovery::live_rentals(store)? {
                let Some(id) = rental.machine_id else {
                    continue;
                };
                let repositories = store.rental_repositories(&id)?;
                let Some(machine) = store::machines::machine_by_id(store, &id)? else {
                    continue;
                };
                let peer = match self.rentals.remove(&id) {
                    Some(mut peer) if peer.client.matches(&machine) => {
                        peer.repositories = repositories;
                        peer.client.machine = machine;
                        peer
                    }
                    _ => RentalPeer {
                        client: PlanConnection::held(machine, &self.wake),
                        repositories,
                        retry: Retry::default(),
                    },
                };
                peers.insert(id, peer);
            }
            self.rentals = peers;
        }
        for (id, peer) in &mut self.rentals {
            if self.stop.is_cancelled() {
                break;
            }
            let nudged = peer.client.check_watch();
            if !peer.retry.ready(SystemTime::now(), nudged || plan_changed) {
                continue;
            }
            peer.client.retry_connection();
            let result = exchange_rental(store, &mut peer.client, &peer.repositories);
            peer.retry.finish(result.is_err());
            if let Err(error) = result {
                tracing::debug!(rental=%id, error=%format!("{error:#}"), "rental plan exchange pending");
            }
        }
        Ok(self
            .rentals
            .values()
            .filter_map(|peer| peer.retry.due)
            .min())
    }
}

struct RentalPeer {
    client: PlanConnection,
    repositories: Vec<RepositoryId>,
    retry: Retry,
}

#[derive(Default)]
struct Retry {
    due: Option<SystemTime>,
    delay: Duration,
}

impl Retry {
    fn blocked(&self, now: SystemTime) -> bool {
        !self.delay.is_zero() && self.due.is_some_and(|due| due > now)
    }

    fn ready(&self, now: SystemTime, unsent: bool) -> bool {
        self.due.is_none_or(|due| now >= due) || (unsent && !self.blocked(now))
    }

    fn finish(&mut self, failed: bool) {
        self.delay = if failed {
            (self.delay * 2).clamp(FIRST_RETRY, MAX_RETRY)
        } else {
            Duration::ZERO
        };
        self.due = Some(SystemTime::now() + if failed { self.delay } else { PULL_EVERY });
    }
}

/// A transport for the plan protocol. The exchange owns the local cursor and outbox.
trait PlanCarrierClient {
    fn connect(&mut self) -> Result<()>;
    fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse>;
    fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse>;
    fn tracker(&mut self, repository: &RepositoryId) -> Result<TrackerReading>;
    fn prepare_checkout(&mut self, repository: &RepositoryId, origin: String) -> Result<()>;
}

/// A Machine connection carries cursor requests and one outstanding change
/// watch. Watching never advances a repository's cursor.
struct PlanConnection {
    first: Option<FirstAnswer>,
    machine: Machine,
    wake: Option<StoreWaker>,
    connection: Option<Result<ConnectedPlan>>,
}

struct ConnectedPlan {
    connection: Connection,
    watch: Option<ChangeWatch>,
}

struct ChangeWatch {
    id: String,
    readiness: Arc<WatchReadiness>,
    _readable: AbortOnDropHandle<()>,
}

#[derive(Default)]
struct WatchReadiness {
    readable: AtomicBool,
    reviewed: Notify,
}

impl ChangeWatch {
    fn start(connection: &mut Connection, wake: &StoreWaker, until: Instant) -> Result<Self> {
        let descriptor = connection.receive_descriptor()?;
        let id = Self::send(connection, None, until)?;
        let wake = wake.clone();
        let readiness = Arc::new(WatchReadiness::default());
        let signal = readiness.clone();
        let readable = loopflow_execution::runtime::handle().spawn(async move {
            let Ok(descriptor) =
                tokio::io::unix::AsyncFd::with_interest(descriptor, tokio::io::Interest::READABLE)
            else {
                return;
            };
            while let Ok(mut ready) = descriptor.readable().await {
                ready.clear_ready();
                signal.readable.store(true, Ordering::Release);
                wake.wake();
                // The same pipe also carries ordinary replies. Re-arm after
                // the worker has checked whether it received the watch answer.
                signal.reviewed.notified().await;
            }
        });
        Ok(Self {
            id,
            readiness,
            _readable: AbortOnDropHandle::new(readable),
        })
    }

    fn send(connection: &mut Connection, since: Option<i64>, until: Instant) -> Result<String> {
        connection.send_until(ServerOperation::PlanWatch { since }, Some(until))
    }
}

impl ConnectedPlan {
    fn check_watch(&mut self) -> Result<bool> {
        let Some(watch) = &mut self.watch else {
            return Ok(false);
        };
        let readable = watch.readiness.readable.swap(false, Ordering::AcqRel);
        let message = self
            .connection
            .receive_ready(Instant::now() + EXCHANGE_DEADLINE)?;
        let changed = match message {
            None => false,
            Some(ServerMessage::Response { id, result, .. }) if id == watch.id => {
                let since = serde_json::from_value(result)?;
                watch.id = ChangeWatch::send(
                    &mut self.connection,
                    Some(since),
                    Instant::now() + EXCHANGE_DEADLINE,
                )?;
                true
            }
            // A refused watch leaves the ordinary requests and fallback poll usable.
            Some(ServerMessage::Error {
                id: Some(id), code, ..
            }) if id == watch.id => {
                tracing::debug!(%code, "Machine refused the plan change watch");
                self.watch = None;
                return Ok(false);
            }
            _ => anyhow::bail!("unexpected response on the plan connection"),
        };
        if readable {
            watch.readiness.reviewed.notify_one();
        }
        Ok(changed)
    }
}

impl PlanConnection {
    fn new(machine: Machine) -> Self {
        Self {
            machine,
            first: None,
            wake: None,
            connection: None,
        }
    }

    fn held(machine: Machine, wake: &StoreWaker) -> Self {
        Self {
            wake: Some(wake.clone()),
            ..Self::new(machine)
        }
    }

    fn matches(&self, machine: &Machine) -> bool {
        self.machine.id == machine.id && self.machine.route == machine.route
    }

    fn disconnected(&self) -> bool {
        self.connection.as_ref().is_some_and(Result::is_err)
    }

    fn retry_connection(&mut self) {
        if self.disconnected() {
            self.connection = None;
        }
    }

    fn check_watch(&mut self) -> bool {
        let Some(Ok(connected)) = &mut self.connection else {
            return false;
        };
        match connected.check_watch() {
            Ok(changed) => changed,
            Err(_) => {
                self.connection = None;
                // The next exchange reconnects and reads each saved cursor.
                true
            }
        }
    }

    fn open(&mut self) -> Result<&mut Connection> {
        self.connection
            .get_or_insert_with(|| {
                let until = self
                    .first
                    .as_ref()
                    .map_or_else(|| Instant::now() + EXCHANGE_DEADLINE, |first| first.until);
                let mut connection = if self.wake.is_some() {
                    Connection::open_peer_named(&self.machine, "plan sync", Some(until))?
                } else {
                    Connection::open_peer(&self.machine, Some(until))?
                };
                let watch = self
                    .wake
                    .as_ref()
                    .map(|wake| ChangeWatch::start(&mut connection, wake, until))
                    .transpose()?;
                Ok(ConnectedPlan { connection, watch })
            })
            .as_mut()
            .map(|connected| &mut connected.connection)
            .map_err(|error| Error::refused(error, ErrorCode::Unavailable).into())
    }
}

impl PlanCarrierClient for PlanConnection {
    fn connect(&mut self) -> Result<()> {
        self.open()?;
        Ok(())
    }

    fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse> {
        self.plan_request(
            ServerOperation::PlanApply(request),
            ErrorCode::OutcomeUnknown,
        )
    }

    fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse> {
        self.plan_request(
            ServerOperation::PlanChanges(request),
            ErrorCode::Unavailable,
        )
    }

    fn tracker(&mut self, repository: &RepositoryId) -> Result<TrackerReading> {
        Ok(serde_json::from_value(self.request(
            ServerOperation::PlanTracker {
                repository: repository.clone(),
            },
            ErrorCode::Unavailable,
            Some(Instant::now() + EXCHANGE_DEADLINE),
        )?)?)
    }

    fn prepare_checkout(&mut self, repository: &RepositoryId, origin: String) -> Result<()> {
        self.request(
            ServerOperation::RepoCheckout {
                repository: repository.clone(),
                origin,
            },
            ErrorCode::OutcomeUnknown,
            None,
        )?;
        Ok(())
    }
}

impl PlanConnection {
    fn plan_request<T: serde::de::DeserializeOwned>(
        &mut self,
        operation: ServerOperation,
        disconnected: ErrorCode,
    ) -> Result<T> {
        let answer = self.request(
            operation,
            disconnected,
            Some(Instant::now() + EXCHANGE_DEADLINE),
        )?;
        let version = serde_json::from_value(answer["protocol_version"].clone()).map_err(|_| {
            Error::new(
                ErrorCode::Incompatible,
                "the hub did not answer with a plan protocol version; upgrade the hub",
            )
        })?;
        require_version(version, PLAN_PROTOCOL_VERSION)?;
        Ok(serde_json::from_value(answer)?)
    }

    fn request(
        &mut self,
        operation: ServerOperation,
        disconnected: ErrorCode,
        until: Option<Instant>,
    ) -> Result<serde_json::Value> {
        let until = self.first.as_ref().map(|first| first.until).or(until);
        let answer = self.open()?.request_as(
            operation,
            loopflow_execution::machine::client::PeerScope::Resident,
            None,
            disconnected,
            until,
        );
        // A refusal is also an answer (e.g. a missing checkout).
        if matches!(answer, Ok(_) | Err(RequestError::Refused(_))) {
            if let Some(first) = self.first.take() {
                let _ = first.answered.send(());
            }
        }
        // The request may already have read a watch answer into its pending
        // queue, even if the underlying descriptor is no longer readable.
        if let Some(wake) = &self.wake {
            wake.wake();
        }
        match answer {
            Ok(answer) => Ok(answer.result),
            Err(RequestError::Refused(error)) => Err(error.into()),
            Err(error) => {
                let error = error.into_error();
                let refusal = Error::refused(&error, ErrorCode::Unavailable);
                self.connection = Some(Err(error));
                Err(refusal.into())
            }
        }
    }
}

pub(super) fn require_version(hub: u32, client: u32) -> Result<(), Error> {
    if hub == client {
        return Ok(());
    }
    let upgrade = if hub < client {
        "upgrade the hub"
    } else {
        "upgrade this Machine"
    };
    Err(Error::new(
        ErrorCode::Incompatible,
        format!("hub speaks plan protocol v{hub}, client speaks v{client}; {upgrade}"),
    ))
}

fn served_store_error(error: &StoreError, machine: &str) -> Error {
    match error {
        StoreError::PlanEpochMismatch { store, build } => {
            let action = if store > build {
                format!("upgrade {machine}")
            } else {
                format!("migrate the store on {machine}")
            };
            Error::new(
                ErrorCode::Incompatible,
                format!("the plan store on {machine} is at protocol v{store}; its lf speaks v{build}; {action}"),
            )
        }
        StoreError::InvalidData(message) => Error::new(ErrorCode::Invalid, message),
        StoreError::Stale(message) => Error::new(ErrorCode::Conflict, message),
        _ => Error::machine(ErrorCode::Unavailable, error.to_string()),
    }
}

fn exchange(
    store: &SqliteStore,
    repo: &str,
    hub: &MachineId,
    client: &mut impl PlanCarrierClient,
) -> Result<()> {
    let Some(scope) = store.plan_scope(repo)? else {
        return Ok(());
    };
    let held = store.select_carrier(repo, &scope, hub.as_str())?;
    let result = (|| {
        // Leave local edits coalescible while the hub is unreachable.
        client.connect()?;
        let result = exchange_pages(store, repo, &scope, &held, hub, client);
        let Some(repository) = scope.repository_id() else {
            return result;
        };
        match result {
            Err(error) if missing_checkout(&error, &repository) => {
                let origin = location::clone_origin(Path::new(repo)).ok_or_else(|| {
                    anyhow!("this checkout has no origin; on the hub run `lf repo --bind {repository}` in its checkout")
                })?;
                client.prepare_checkout(&repository, origin)?;
                exchange_pages(
                    store,
                    repo,
                    &scope,
                    &carrier(store, repo, &scope)?,
                    hub,
                    client,
                )
            }
            result => result,
        }
    })();
    match result {
        Ok(skipped) => {
            let refused = NotTaken::of(&skipped);
            store.record_carrier_exchange(repo, &scope, hub.as_str(), Ok(refused.as_ref()))?;
            refused.map_or(Ok(()), |not_taken| Err(not_taken.into()))
        }
        Err(error) => {
            store.record_carrier_exchange(
                repo,
                &scope,
                hub.as_str(),
                Err(&format!("{error:#}")),
            )?;
            Err(error)
        }
    }
}

fn exchange_pages(
    store: &SqliteStore,
    repo: &str,
    scope: &SyncScope,
    held: &PlanCarrier,
    hub: &MachineId,
    client: &mut impl PlanCarrierClient,
) -> Result<Vec<NotTakenRecord>> {
    let mut skipped = Vec::new();
    let mut sent = false;
    if !held.may_upload() {
        // Resolve a lost reply before merging the first read. Acknowledgement
        // clears delivered fields while retaining edits made after staging.
        if let Some(request) = store.staged_plan_upload(repo, scope, hub.as_str())? {
            skipped.extend(send_page(store, client, repo, hub, request)?);
            sent = true;
        }
        skipped.extend(pull(store, client, repo, scope, hub, held.seen_seq)?);
        if !carrier(store, repo, scope)?.may_upload() {
            return Ok(skipped);
        }
    }
    let mut cursor = None;
    while let Some((request, next)) =
        store.stage_plan_upload(repo, scope, hub.as_str(), cursor.as_ref(), BUDGET)?
    {
        skipped.extend(send_page(store, client, repo, hub, request)?);
        sent = true;
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    skipped.extend(pull(
        store,
        client,
        repo,
        scope,
        hub,
        carrier(store, repo, scope)?.seen_seq,
    )?);
    if !sent {
        if let Some(repository) = scope.repository_id() {
            refresh_tracker(store, client, repo, &repository, hub);
        }
    }
    Ok(skipped)
}

fn carrier(store: &SqliteStore, repo: &str, scope: &SyncScope) -> Result<PlanCarrier, StoreError> {
    store
        .plan_sync_carrier(repo, scope)?
        .ok_or_else(|| StoreError::Stale("the hub changed during the exchange".into()))
}

fn missing_checkout(error: &anyhow::Error, repository: &RepositoryId) -> bool {
    error.downcast_ref::<Error>().is_some_and(|error| {
        error.code == ErrorCode::NotFound
            && error
                .data
                .as_ref()
                .and_then(|data| data["repository"].as_str())
                == Some(repository.as_str())
    })
}

fn pull(
    store: &SqliteStore,
    client: &mut impl PlanCarrierClient,
    repo: &str,
    scope: &SyncScope,
    hub: &MachineId,
    mut since: Option<i64>,
) -> Result<Vec<NotTakenRecord>> {
    let mut records = Vec::new();
    let mut positions = HashMap::new();
    let seq = loop {
        let page = client.changes(PlanChangesRequest {
            protocol_version: PLAN_PROTOCOL_VERSION,
            scope: scope.clone(),
            since,
        })?;
        for record in page.records {
            // Validate before folding repeated records from later pages over it.
            record
                .decode()
                .map_err(|error| Error::machine(ErrorCode::Invalid, error.to_string()))?;
            let position = positions
                .entry((record.kind, record.id.clone()))
                .or_insert(records.len());
            if *position == records.len() {
                records.push(record);
            } else {
                records[*position] = record;
            }
        }
        since = Some(page.seq);
        if !page.more {
            break page.seq;
        }
    };
    Ok(store.import_hub_records(
        repo,
        scope,
        &records,
        seq,
        &store::ownership::machine_names(store)?,
        hub.as_str(),
        replica_tracker(store, repo),
    )?)
}

fn send_page(
    store: &SqliteStore,
    client: &mut impl PlanCarrierClient,
    repo: &str,
    hub: &MachineId,
    request: PlanApplyRequest,
) -> Result<Vec<NotTakenRecord>> {
    let sequence = request.sender_seq;
    let scope = request.scope.clone();
    let applied = client.apply(request)?;
    // Show a new Task in the tracker queue before removing it from "unsent".
    if let Some(repository) = scope.repository_id() {
        refresh_tracker(store, client, repo, &repository, hub);
    }
    store.acknowledge_plan_upload(repo, &scope, hub.as_str(), sequence, &applied.not_taken)?;
    Ok(applied.not_taken)
}

fn refresh_tracker(
    store: &SqliteStore,
    client: &mut impl PlanCarrierClient,
    repo: &str,
    repository: &RepositoryId,
    hub: &MachineId,
) {
    let saved = match client.tracker(repository) {
        Ok(reading) => store.record_tracker_reading(repo, repository, hub, Ok(&reading)),
        Err(error) => {
            store.record_tracker_reading(repo, repository, hub, Err(&format!("{error:#}")))
        }
    };
    if let Err(error) = saved {
        tracing::debug!(%repo, %error, "could not save hub tracker reading");
    }
}

/// `plan.apply`: take in another Machine's records here.
pub(super) fn apply_here(
    store: &SqliteStore,
    request: &PlanApplyRequest,
) -> Result<PlanApplyResponse> {
    require_version(PLAN_PROTOCOL_VERSION, request.protocol_version)?;
    let repo = channel(store, &request.scope)?;
    let tracker = upload_tracker(store, &repo, &request.scope)?;
    let not_taken = store
        .receive_plan_upload(
            &repo,
            request,
            &store::ownership::machine_names(store)?,
            tracker,
        )
        .map_err(|error| served_store_error(&error, "the hub"))?;
    Ok(PlanApplyResponse {
        protocol_version: PLAN_PROTOCOL_VERSION,
        not_taken,
    })
}

fn replica_tracker(store: &SqliteStore, repo: &str) -> Option<TrackerKind> {
    if repo == PERSONAL_CHANNEL {
        return None;
    }
    tracker::queued_tracker(store, Path::new(repo))
}

/// A receipt is final, so distinguish an absent tracker from a failed lookup.
/// Keep paths and configuration contents out of the response to the spoke.
fn upload_tracker(
    store: &SqliteStore,
    repo: &str,
    scope: &SyncScope,
) -> Result<Option<TrackerKind>, Error> {
    let Some(repository) = scope.repository_id() else {
        return Ok(None);
    };
    let unavailable = |operation: &str| {
        Error::new(
            ErrorCode::Unavailable,
            format!("the hub could not {operation} for repository {repository}"),
        )
    };
    let home = store
        .home_dir()
        .map_err(|_| unavailable("read tracker settings"))?;
    let Some(tracker) = tracker::configured_tracker(Path::new(repo), &home)
        .map_err(|_| unavailable("read tracker settings"))?
    else {
        return Ok(None);
    };
    let local = plan_hub::carries_tracker(store, repo)
        .map_err(|_| unavailable("determine which Machine handles the tracker"))?;
    Ok(local.then_some(tracker))
}

/// `plan.changes`: what changed here after the spoke's cursor.
pub(super) fn changes_here(
    store: &SqliteStore,
    request: &PlanChangesRequest,
) -> Result<PlanChangesResponse> {
    require_version(PLAN_PROTOCOL_VERSION, request.protocol_version)?;
    let repo = channel(store, &request.scope)?;
    Ok(store
        .plan_records_since(&repo, &request.scope, request.since.unwrap_or(0), BUDGET)
        .map_err(|error| served_store_error(&error, "the hub"))?)
}

pub(super) fn tracker_here(
    store: &SqliteStore,
    repository: &RepositoryId,
) -> Result<TrackerReading> {
    let repo = checkout(store, repository)?;
    anyhow::ensure!(
        plan_hub::carries_tracker(store, &repo)?,
        "this Machine does not carry this repository's tracker"
    );
    crate::lf::commands::tracker::local_tracker_reading(store, &repo)
}

fn checkout(store: &SqliteStore, repository: &RepositoryId) -> Result<String> {
    if let Some(repo) = store
        .repository_path(repository)
        .context("read the repository's checkout")?
    {
        return Ok(repo);
    }
    // A missing checkout normally prompts the spoke to ask for a clone.
    store
        .require_plan_epoch()
        .map_err(|error| served_store_error(&error, "the serving Machine"))?;
    Err(Error::new(
        ErrorCode::NotFound,
        format!("the hub has no checkout of repository {repository}"),
    )
    .with(serde_json::json!({ "repository": repository }))
    .into())
}

fn channel(store: &SqliteStore, scope: &SyncScope) -> Result<String> {
    if let Some(repository) = scope.repository_id() {
        checkout(store, &repository)
    } else if scope == &SyncScope::personal_root() {
        Ok(PERSONAL_CHANNEL.into())
    } else {
        Err(Error::new(ErrorCode::NotFound, "unknown Personal plan channel").into())
    }
}

pub(super) fn replica_here(
    store: &SqliteStore,
    protocol_version: u32,
    hub: &MachineId,
    action: PlanReplicaAction,
) -> Result<PlanReplicaAnswer> {
    require_version(protocol_version, PLAN_PROTOCOL_VERSION)?;
    use PlanReplicaAction::*;
    let refuse = |error| served_store_error(&error, "the rental");
    Ok(match action {
        Cursor { scope } => {
            let repo = channel(store, &scope)?;
            let held = store
                .select_carrier(&repo, &scope, hub.as_str())
                .map_err(refuse)?;
            if scope == SyncScope::personal_root() {
                work::refresh_local_usage_rollups(store)?;
            }
            PlanReplicaAnswer::Cursor {
                since: held.seen_seq,
                bootstrapped: held.may_upload(),
            }
        }
        Import { scope, page } => {
            require_version(page.protocol_version, PLAN_PROTOCOL_VERSION)?;
            let repo = channel(store, &scope)?;
            let not_taken = store
                .apply_replica_page(
                    &repo,
                    &scope,
                    &page,
                    &store::ownership::machine_names(store)?,
                    hub.as_str(),
                    replica_tracker(store, &repo),
                )
                .map_err(refuse)?;
            PlanReplicaAnswer::Imported { not_taken }
        }
        Stage { scope } => {
            let repo = channel(store, &scope)?;
            let held = carrier(store, &repo, &scope).map_err(refuse)?;
            anyhow::ensure!(
                held.peer == hub.as_str() && held.may_upload(),
                "the replica has not read this hub's plan"
            );
            let upload = store
                .stage_plan_upload(&repo, &scope, hub.as_str(), None, BUDGET)
                .map_err(refuse)?;
            PlanReplicaAnswer::Staged {
                upload: upload.map(|(request, _)| request),
            }
        }
        Acknowledge {
            scope,
            sequence,
            receipt,
        } => {
            require_version(receipt.protocol_version, PLAN_PROTOCOL_VERSION)?;
            let repo = channel(store, &scope)?;
            store
                .acknowledge_plan_upload(&repo, &scope, hub.as_str(), sequence, &receipt.not_taken)
                .map_err(refuse)?;
            PlanReplicaAnswer::Acknowledged
        }
    })
}

/// The hub dials the rental. All writes are ordinary uploads, with the rental's
/// frozen page and sender sequence, or ordinary hub records after its cursor.
pub(crate) fn drain_rental(store: &SqliteStore, rental: &Machine) -> Result<()> {
    let repositories = store.rental_repositories(&rental.id)?;
    exchange_rental(
        store,
        &mut PlanConnection::new(rental.clone()),
        &repositories,
    )
}

fn exchange_rental(
    store: &SqliteStore,
    client: &mut PlanConnection,
    repositories: &[RepositoryId],
) -> Result<()> {
    let rental = client.machine.id.clone();
    let name = client.machine.name().to_owned();
    let locks = store.home_dir()?.join("locks");
    std::fs::create_dir_all(&locks)?;
    let _held = loopflow_storage::lock_file::lock_exclusive_verified(
        &locks.join(format!("plan-{rental}.lock")),
    )?;
    let hub = store.saved_local_machine()?.id;
    let deadline = Instant::now() + RENTAL_EXCHANGE_BUDGET;
    let mut ask = |action| -> Result<PlanReplicaAnswer> {
        anyhow::ensure!(
            Instant::now() < deadline,
            "rental plan exchange is still draining"
        );
        let answer = client
            .request(
                ServerOperation::PlanReplica {
                    protocol_version: PLAN_PROTOCOL_VERSION,
                    hub: hub.clone(),
                    action,
                },
                ErrorCode::Unavailable,
                Some(deadline.min(Instant::now() + EXCHANGE_DEADLINE)),
            )
            .map_err(|error| {
                // A provider can put a lease token in the SSH destination.
                if client.disconnected() {
                    anyhow!("the plan connection to {name} failed")
                } else {
                    error
                }
            })?;
        Ok(serde_json::from_value(answer)?)
    };
    for scope in std::iter::once(SyncScope::personal_root())
        .chain(repositories.iter().cloned().map(SyncScope::repository))
    {
        exchange_replica(store, &rental, &scope, &mut ask)?;
    }
    Ok(())
}

fn exchange_replica(
    store: &SqliteStore,
    rental: &MachineId,
    scope: &SyncScope,
    ask: &mut impl FnMut(PlanReplicaAction) -> Result<PlanReplicaAnswer>,
) -> Result<()> {
    use PlanReplicaAction::*;
    let PlanReplicaAnswer::Cursor {
        mut since,
        bootstrapped,
    } = ask(Cursor {
        scope: scope.clone(),
    })?
    else {
        anyhow::bail!("the rental did not return its plan cursor");
    };
    if !bootstrapped {
        since = send_replica_changes(store, scope, since, ask)?;
    }
    let mut checked_after_pull = false;
    loop {
        let PlanReplicaAnswer::Staged { upload } = ask(Stage {
            scope: scope.clone(),
        })?
        else {
            anyhow::bail!("the rental did not return its staged upload");
        };
        let Some(upload) = upload else {
            if checked_after_pull {
                break;
            }
            // More local edits can land while the rental imports hub pages.
            since = send_replica_changes(store, scope, since, ask)?;
            checked_after_pull = true;
            continue;
        };
        checked_after_pull = false;
        anyhow::ensure!(
            &upload.scope == scope && &upload.sender_machine == rental,
            "the staged plan upload names another channel or Machine"
        );
        let receipt = apply_here(store, &upload)?;
        let refused = NotTaken::of(&receipt.not_taken);
        let PlanReplicaAnswer::Acknowledged = ask(Acknowledge {
            scope: scope.clone(),
            sequence: upload.sender_seq,
            receipt,
        })?
        else {
            anyhow::bail!("the rental did not acknowledge its plan receipt");
        };
        if let Some(refused) = refused {
            return Err(refused.into());
        }
    }
    Ok(())
}

fn send_replica_changes(
    store: &SqliteStore,
    scope: &SyncScope,
    mut since: Option<i64>,
    ask: &mut impl FnMut(PlanReplicaAction) -> Result<PlanReplicaAnswer>,
) -> Result<Option<i64>> {
    loop {
        let page = changes_here(
            store,
            &PlanChangesRequest {
                protocol_version: PLAN_PROTOCOL_VERSION,
                scope: scope.clone(),
                since,
            },
        )?;
        since = Some(page.seq);
        let more = page.more;
        let PlanReplicaAnswer::Imported { not_taken } = ask(PlanReplicaAction::Import {
            scope: scope.clone(),
            page,
        })?
        else {
            anyhow::bail!("the rental did not import the plan page");
        };
        if let Some(refused) = NotTaken::of(&not_taken) {
            return Err(refused.into());
        }
        if !more {
            return Ok(since);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_here, changes_here, exchange, exchange_replica, replica_here, require_version,
        tracker_here, PlanCarrierClient, PlanReplicaAction, PlanReplicaAnswer, BUDGET,
    };
    use crate::lf::commands::install::{build_preview, Compatibility, ExecutableCompatibility};
    use crate::work_shadow::{seed, QUEUED, REPO, ROOT, WAVE};
    use anyhow::Result;
    use loopflow_execution::engine::{Error, ErrorCode};
    use loopflow_execution::store::{migrations, opening};
    use loopflow_model::durable::{MachineId, RepositoryId};
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::{
        PlanApplyRequest, PlanApplyResponse, PlanChangesRequest, PlanChangesResponse, PlanField,
        PlanRecord, PlanRecordKind, SyncScope, PLAN_PROTOCOL_VERSION,
    };
    use loopflow_storage::planning_sync::TrackerReading;
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::work::task::{NewTask, TaskUpdate};
    use rusqlite::Connection;
    use std::path::{Path, PathBuf};

    mod linked_upload;
    mod reconcile_repository;

    struct TestHub<'a, F> {
        store: &'a SqliteStore,
        changes: F,
        uploaded: usize,
        downloaded: usize,
    }

    impl<'a, F> TestHub<'a, F> {
        fn new(store: &'a SqliteStore, changes: F) -> Self {
            Self {
                store,
                changes,
                uploaded: 0,
                downloaded: 0,
            }
        }
    }

    impl<F> PlanCarrierClient for TestHub<'_, F>
    where
        F: FnMut(&SqliteStore, &PlanChangesRequest) -> Result<PlanChangesResponse>,
    {
        fn connect(&mut self) -> Result<()> {
            Ok(())
        }

        fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse> {
            self.uploaded += request.records.len();
            apply_here(self.store, &request)
        }

        fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse> {
            let page = (self.changes)(self.store, &request)?;
            self.downloaded += page.records.len();
            Ok(page)
        }

        fn tracker(&mut self, repository: &RepositoryId) -> Result<TrackerReading> {
            tracker_here(self.store, repository)
        }

        fn prepare_checkout(&mut self, repository: &RepositoryId, origin: String) -> Result<()> {
            loopflow_execution::repository::location::checkout_of(
                self.store,
                repository,
                Some(&origin),
            )?;
            Ok(())
        }
    }

    #[test]
    fn the_first_exchange_reads_the_hub() {
        let root = tempfile::tempdir().unwrap();
        let open = |name: &str| {
            loopflow_execution::store::opening::open_ephemeral(
                &root.path().join(name).join("loopflow.db"),
            )
            .unwrap()
        };
        let hub = open("hub");
        let spoke = open("spoke");
        let hub_dir = root.path().join("hub");
        let hub_repo = hub_dir.to_str().unwrap();
        let spoke_dir = root.path().join("spoke");
        let spoke_repo = spoke_dir.to_str().unwrap();
        let project = loopflow_storage::test_fixture::project(&hub, hub_repo, "plan");
        let id = hub.repository_id(hub_repo).unwrap().unwrap();
        let registration = spoke.repository_registration(spoke_repo).unwrap();
        assert!(spoke
            .register_repository(spoke_repo, &registration, &id, true, None)
            .unwrap());
        let task = loopflow_model::id::WorkId::new();
        hub.create_task(&NewTask {
            parent_task_id: None,
            repository_id: id,
            id: task.clone(),
            project_id: Some(project.id),
            title: "from hub".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();

        let machine = loopflow_execution::store::machines::local_machine(&hub).unwrap();
        exchange(
            &spoke,
            spoke_repo,
            &machine.id,
            &mut TestHub::new(&hub, changes_here),
        )
        .unwrap();
        assert_eq!(spoke.task(&task).unwrap().unwrap().title, "from hub");
    }

    struct Recovery {
        hub: SqliteStore,
        hub_id: MachineId,
        hub_path: PathBuf,
        peer_path: PathBuf,
        repository: RepositoryId,
        queued: WorkId,
    }

    impl Recovery {
        fn new(directory: &Path) -> (Self, SqliteStore) {
            let hub_path = directory.join("hub.db");
            let conn = seed(&hub_path, false);
            conn.execute(
                "UPDATE projects SET project_summary='Hub Wave title'
                 WHERE id='proj_aaaaaaaaaaaa4aaa8aaaaaaaaaaaaaaa'",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO plan_changes(repo,owner_table,owner_id) VALUES(?1,'waves',?2)",
                [REPO, WAVE],
            )
            .unwrap();
            drop(conn);
            let hub = opening::open_for_promotion(&hub_path).unwrap();
            let hub_id = hub.saved_local_machine().unwrap().id;
            let repository = hub.repository_id(REPO).unwrap().unwrap();
            assert_eq!(repository.as_str(), ROOT);
            let queued = QUEUED.parse::<WorkId>().unwrap();

            // Cross the real wire page budget before emitting the last edit.
            hub.create_task(&NewTask {
                id: WorkId::new(),
                repository_id: repository.clone(),
                parent_task_id: None,
                project_id: None,
                title: "Enough Work for a second page".into(),
                description: "x".repeat(BUDGET),
                due_date: None,
            })
            .unwrap();
            hub.edit_task(
                &queued,
                hub.task(&queued).unwrap().unwrap().revision,
                &TaskUpdate {
                    title: Some("Hub Task title".into()),
                    description: Some("Hub Task description".into()),
                    ..Default::default()
                },
            )
            .unwrap();

            let peer_path = directory.join("peer.db");
            let conn = seed(&peer_path, true);
            conn.execute(
                "UPDATE plan_carriers SET peer=?1 WHERE carrier='hub'",
                [hub_id.as_str()],
            )
            .unwrap();
            drop(conn);
            let before = std::fs::read(&peer_path).unwrap();
            let preview = build_preview(&peer_path);
            // The repair can preview successfully before its migration is merged.
            assert!(matches!(
                preview.compatibility,
                Compatibility::AheadPending { .. }
            ));
            assert!(
                matches!(
                    preview.executable_compatibility,
                    ExecutableCompatibility::Compatible { .. }
                ),
                "{preview:?}"
            );
            assert_eq!(std::fs::read(&peer_path).unwrap(), before);

            let peer = opening::open_for_promotion(&peer_path).unwrap();
            assert_eq!(migrations::migration_backups(&peer_path).len(), 1);

            let recovery = Self {
                hub,
                hub_id,
                hub_path,
                peer_path,
                repository,
                queued,
            };
            recovery.assert_held(&peer, None);
            assert_eq!(
                peer.plan_carrier("/other").unwrap().unwrap().seen_seq,
                Some(63)
            );
            (recovery, peer)
        }

        fn assert_held(&self, peer: &SqliteStore, since: Option<i64>) {
            let carrier = peer.plan_carrier(REPO).unwrap().unwrap();
            assert!(carrier.bootstrapped && !carrier.may_upload());
            assert_eq!(carrier.seen_seq, since);
            let outgoing = Connection::open(&self.peer_path).unwrap();
            let staged: i64 = outgoing
                .query_row("SELECT count(*) FROM plan_outgoing", [], |row| row.get(0))
                .unwrap();
            assert_eq!(staged, 0);
            let received = Connection::open(&self.hub_path).unwrap();
            let uploads: i64 = received
                .query_row("SELECT count(*) FROM plan_received", [], |row| row.get(0))
                .unwrap();
            assert_eq!(uploads, 0);
        }

        fn assert_recovered(&self, peer: &SqliteStore) {
            let carrier = peer.plan_carrier(REPO).unwrap().unwrap();
            assert!(carrier.may_upload() && carrier.seen_seq.is_some());
            assert_eq!(
                peer.plan_unsent(REPO, self.hub_id.as_str(), 10)
                    .unwrap()
                    .count,
                0
            );
            let wave = WorkId::parse(WAVE).unwrap();
            for store in [peer, &self.hub] {
                let task = store.task(&self.queued).unwrap().unwrap();
                assert_eq!(task.title, "In the held Project");
                assert_eq!(task.description, "Hub Task description");
                assert_eq!(
                    store.work_by_id(&wave).unwrap().unwrap().title,
                    "Held project"
                );
            }
            let conn = Connection::open(&self.peer_path).unwrap();
            let links: (i64, i64) = conn
                .query_row(
                    "SELECT sum(parent_task_id=?1),sum(parent_task_id=?2) FROM tasks
                 WHERE id BETWEEN printf('task_%032x',1001) AND printf('task_%032x',1012)",
                    [ROOT, WAVE],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(links, (10, 2));
        }
    }

    #[test]
    fn work_shadow_spoke_restarts_the_pull_and_holds_uploads_until_a_clean_final_page() {
        let directory = tempfile::tempdir().unwrap();
        let (recovery, peer) = Recovery::new(directory.path());
        let Recovery {
            hub,
            hub_id,
            peer_path,
            ..
        } = &recovery;
        let mut disconnected =
            TestHub::new(hub, |hub: &SqliteStore, request: &PlanChangesRequest| {
                recovery.assert_held(&peer, None);
                anyhow::ensure!(
                    request.since.is_none(),
                    "hub unavailable after the first page"
                );
                let page = changes_here(hub, request)?;
                assert!(page.more);
                Ok(page)
            });
        let error = exchange(&peer, REPO, hub_id, &mut disconnected).unwrap_err();
        assert_eq!(error.to_string(), "hub unavailable after the first page");
        drop(peer);

        let peer = opening::open_sqlite(peer_path).unwrap();
        let mut refusing = TestHub::new(hub, |hub: &SqliteStore, request: &PlanChangesRequest| {
            recovery.assert_held(&peer, None);
            let mut page = changes_here(hub, request)?;
            if !page.more {
                page.records.push(PlanRecord {
                    kind: PlanRecordKind::Work,
                    id: WorkId::new().to_string(),
                    fields: vec![PlanField::ShortName(Some("invalid/short-name".into()))],
                });
            }
            Ok(page)
        });
        let error = exchange(&peer, REPO, hub_id, &mut refusing).unwrap_err();
        assert_eq!(error.downcast_ref::<super::NotTaken>().unwrap().count, 1);
        recovery.assert_held(&peer, None);

        let mut clean = TestHub::new(hub, changes_here);
        exchange(&peer, REPO, hub_id, &mut clean).unwrap();
        recovery.assert_recovered(&peer);
    }

    #[test]
    fn work_shadow_replica_resumes_after_an_intermediate_page_but_cannot_stage() {
        use PlanReplicaAction::*;

        let directory = tempfile::tempdir().unwrap();
        let (recovery, peer) = Recovery::new(directory.path());
        let Recovery {
            hub,
            hub_id,
            peer_path,
            repository,
            ..
        } = &recovery;
        let rental = peer.saved_local_machine().unwrap().id;
        let scope = SyncScope::repository(repository.clone());
        let mut intermediate = None;
        let error = exchange_replica(hub, &rental, &scope, &mut |action| {
            if let Import { page, .. } = &action {
                anyhow::ensure!(
                    intermediate.is_none(),
                    "rental disconnected after the first page"
                );
                assert!(page.more);
                intermediate = Some(page.seq);
            }
            assert!(!matches!(action, Stage { .. }));
            replica_here(&peer, PLAN_PROTOCOL_VERSION, hub_id, action)
        })
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "rental disconnected after the first page"
        );
        drop(peer);

        let peer = opening::open_sqlite(peer_path).unwrap();
        recovery.assert_held(&peer, intermediate);
        let ask = |action| replica_here(&peer, PLAN_PROTOCOL_VERSION, hub_id, action);
        let error = ask(Stage {
            scope: scope.clone(),
        })
        .unwrap_err();
        assert!(error.to_string().contains("has not read this hub's plan"));

        let error = exchange_replica(hub, &rental, &scope, &mut |mut action| {
            assert!(!matches!(action, Stage { .. }));
            if let Import { page, .. } = &mut action {
                assert!(!page.more);
                page.records.push(PlanRecord {
                    kind: PlanRecordKind::Work,
                    id: "invalid-work-id".into(),
                    fields: vec![PlanField::Title(Some("refused Work".into()))],
                });
            }
            let answer = ask(action)?;
            if let PlanReplicaAnswer::Cursor {
                since,
                bootstrapped,
            } = &answer
            {
                assert_eq!(*since, intermediate);
                assert!(
                    !bootstrapped,
                    "the wire must tell the hub to push before staging"
                );
            }
            Ok(answer)
        })
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Error>().unwrap().code,
            ErrorCode::Invalid
        );
        assert!(error
            .to_string()
            .contains("Work invalid-work-id has an invalid ID for its kind"));
        recovery.assert_held(&peer, intermediate);

        exchange_replica(hub, &rental, &scope, &mut { ask }).unwrap();
        recovery.assert_recovered(&peer);
    }

    #[test]
    fn personal_settings_exchange_without_a_checkout() {
        let root = tempfile::tempdir().unwrap();
        let open = |name: &str| {
            loopflow_execution::store::opening::open_ephemeral(
                &root.path().join(name).join("loopflow.db"),
            )
            .unwrap()
        };
        let (hub, spoke) = (open("hub"), open("spoke"));
        let hub_id = hub.saved_local_machine().unwrap().id;
        let channel = super::PERSONAL_CHANNEL;
        let work = WorkId::personal_root();
        let mut client = TestHub::new(&hub, changes_here);
        exchange(&spoke, channel, &hub_id, &mut client).unwrap();
        spoke
            .edit_work_settings(&work, None, |settings| {
                settings.insert(
                    "skills".into(),
                    serde_json::json!({"implement":{"agent":"codex"}}),
                );
                Ok(())
            })
            .unwrap();
        exchange(&spoke, channel, &hub_id, &mut client).unwrap();
        let page = changes_here(
            &hub,
            &PlanChangesRequest {
                protocol_version: PLAN_PROTOCOL_VERSION,
                scope: SyncScope::personal_root(),
                since: None,
            },
        )
        .unwrap();
        let [setting] = page.records.as_slice() else {
            panic!("one changed setting over Personal: {:?}", page.records);
        };
        assert_eq!(setting.id, format!("{work}:skills.implement.agent"));
        assert!(setting
            .fields
            .contains(&PlanField::SettingValue(Some("codex".into()))));
        assert!(hub.repository_paths().unwrap().is_empty());
        assert!(spoke.repository_paths().unwrap().is_empty());
        assert_eq!(
            spoke
                .plan_unsent(channel, hub_id.as_str(), 0)
                .unwrap()
                .count,
            0
        );
    }

    #[test]
    fn usage_rollups_follow_personal_exchange_and_rental_closeout_without_a_checkout() {
        use loopflow_model::contract::SpendCompleteness;

        let root = tempfile::tempdir().unwrap();
        let open = |name: &str| {
            opening::open_ephemeral(&root.path().join(name).join("loopflow.db")).unwrap()
        };
        let (hub, spoke, rental) = (open("hub"), open("laptop"), open("rental"));
        let hub_id = hub.saved_local_machine().unwrap().id;
        let rental_id = rental.saved_local_machine().unwrap().id;
        let repo = root.path().join("hub");
        let repo = repo.to_str().unwrap();
        let repository = loopflow_storage::test_fixture::repository(&hub, repo);
        let spoke_repo = root.path().join("laptop");
        let spoke_repo = spoke_repo.to_str().unwrap();
        let registration = spoke.repository_registration(spoke_repo).unwrap();
        spoke
            .register_repository(spoke_repo, &registration, &repository, true, None)
            .unwrap();
        let measured = WorkId::new();
        let unpriced = WorkId::new();
        for task in [&measured, &unpriced] {
            hub.create_task(&NewTask {
                id: task.clone(),
                repository_id: repository.clone(),
                parent_task_id: None,
                project_id: None,
                title: "Task".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        }
        let insert = |store: &SqliteStore,
                      turn: &str,
                      task: &WorkId,
                      skill: &str,
                      provider: &str,
                      cost: Option<f64>| {
            store
                .execute_history(
                    "INSERT INTO turns(session_id,provider_thread,provider_turn,task_id,
                                   started_at,skill,provider,input_tokens,output_tokens,cost_usd)
                 VALUES('fixture','native',?1,?2,1796428800,?3,?4,10,3,?5)",
                    rusqlite::params![turn, task.as_str(), skill, provider, cost],
                )
                .unwrap();
        };
        insert(&hub, "hub", &measured, "implement", "claude", Some(1.0));
        insert(&spoke, "spoke", &measured, "implement", "codex", None);
        insert(
            &rental,
            "rental",
            &measured,
            "implement",
            "claude",
            Some(2.0),
        );
        insert(&rental, "unpriced", &unpriced, "verify", "codex", None);

        super::work::refresh_local_usage_rollups(&hub).unwrap();
        super::work::refresh_local_usage_rollups(&spoke).unwrap();
        assert!(rental.repository_paths().unwrap().is_empty());
        exchange_replica(
            &hub,
            &rental_id,
            &SyncScope::personal_root(),
            &mut |action| replica_here(&rental, PLAN_PROTOCOL_VERSION, &hub_id, action),
        )
        .unwrap();
        let mut client = TestHub::new(&hub, changes_here);
        exchange(&spoke, super::PERSONAL_CHANNEL, &hub_id, &mut client).unwrap();
        exchange(&spoke, spoke_repo, &hub_id, &mut client).unwrap();
        let day = time::Date::from_calendar_date(2026, time::Month::December, 5).unwrap();
        for store in [&hub, &spoke] {
            let personal = store
                .plan_records_since(
                    super::PERSONAL_CHANNEL,
                    &SyncScope::personal_root(),
                    0,
                    usize::MAX,
                )
                .unwrap();
            let hourly: Vec<_> = personal
                .records
                .iter()
                .filter(|record| record.kind == PlanRecordKind::UsageHourlyRollup)
                .collect();
            assert_eq!(hourly.len(), 4, "Hub, laptop and both rental turns");
            assert!(hourly
                .iter()
                .all(|record| record.id.contains("2026-12-05T00:00:00Z")));
            let usage = loopflow_storage::sqlite::usage_rollups::repository_usage_series(
                &store.path().unwrap(),
                loopflow_model::contract::UnixSeconds(1796428800),
            )
            .unwrap();
            let series = &usage
                .repositories
                .iter()
                .find(|r| r.repository_id == repository)
                .unwrap()
                .series;
            for scale in [&series.hours_24, &series.days_7, &series.days_30] {
                assert_eq!(scale.totals.turns, 4);
                assert_eq!(scale.totals.priced_turns, 2);
                assert_eq!(scale.totals.cost_usd, Some(3.0));
            }
            let next = day.next_day().unwrap();
            let report = loopflow_storage::sqlite::usage_rollups::usage_report(
                &store.path().unwrap(),
                None,
                day,
                next,
            )
            .unwrap();
            assert_eq!(report.total_cost_usd, series.days_30.totals.cost_usd);
            let [first] = report.top_works.as_slice() else {
                panic!("one priced task: {report:?}")
            };
            assert_eq!(first.work_id.as_str(), measured.as_str());
            assert_eq!(first.usage.cost_usd, Some(3.0));
            assert_eq!((report.priced_work_count, report.work_count), (1, 2));
            assert_eq!(report.average_work_cost_usd, Some(3.0));
        }
        let detail = SqliteStore::open_work_reader(&hub.path().unwrap(), || unreachable!())
            .unwrap()
            .unwrap()
            .work_detail(Some(repo), None, measured.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(detail.spend.machines.len(), 3);
        assert!(detail
            .spend
            .machines
            .iter()
            .any(|value| value.synced_at.is_some()
                && value.machine_id == rental_id
                && value.usage.cost_usd == Some(2.0)));
        let personal = hub.work_spend(&WorkId::personal_root()).unwrap();
        assert_eq!(personal.machines.len(), 3);
        assert!(personal
            .machines
            .iter()
            .any(|value| value.synced_at.is_some()
                && value.machine_id == rental_id
                && value.completeness == SpendCompleteness::Partial
                && value.usage.input_tokens == Some(20)));
        assert_eq!(hub.work_cost(&measured).unwrap(), Some(3.0));
        assert_eq!(
            spoke
                .plan_unsent(super::PERSONAL_CHANNEL, hub_id.as_str(), 0)
                .unwrap()
                .count,
            0
        );
    }

    #[test]
    fn a_rental_replays_its_frozen_page_when_the_receipt_does_not_arrive() {
        let root = tempfile::tempdir().unwrap();
        let hub_dir = root.path().join("hub");
        let rental_dir = root.path().join("rental");
        let open = |directory: &std::path::Path| {
            loopflow_execution::store::opening::open_ephemeral(&directory.join("loopflow.db"))
                .unwrap()
        };
        let hub = open(&hub_dir);
        let replica = open(&rental_dir);
        let hub_repo = hub_dir.to_str().unwrap();
        let rental_repo = rental_dir.to_str().unwrap();
        loopflow_storage::test_fixture::project(&hub, hub_repo, "placed");
        let repository = hub.repository_id(hub_repo).unwrap().unwrap();
        let registration = replica.repository_registration(rental_repo).unwrap();
        assert!(replica
            .register_repository(rental_repo, &registration, &repository, true, None)
            .unwrap());
        let hub_id = hub.saved_local_machine().unwrap().id;
        let rental = replica.saved_local_machine().unwrap().id;
        let ask = |action| replica_here(&replica, PLAN_PROTOCOL_VERSION, &hub_id, action);
        exchange_replica(
            &hub,
            &rental,
            &SyncScope::repository(repository.clone()),
            &mut { ask },
        )
        .unwrap();

        let id = loopflow_model::id::WorkId::new();
        replica
            .create_task(&NewTask {
                parent_task_id: None,
                repository_id: repository.clone(),
                id: id.clone(),
                project_id: None,
                title: "from the rental".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let lost = exchange_replica(
            &hub,
            &rental,
            &SyncScope::repository(repository.clone()),
            &mut |action| {
                if matches!(action, PlanReplicaAction::Acknowledge { .. }) {
                    anyhow::bail!("connection lost before acknowledgment");
                }
                ask(action)
            },
        );
        assert!(lost.is_err());
        let received = hub.task(&id).unwrap().unwrap();
        assert_eq!(received.title, "from the rental");
        hub.edit_task(
            &id,
            received.revision,
            &TaskUpdate {
                title: Some("newer hub edit".into()),
                ..Default::default()
            },
        )
        .unwrap();
        exchange_replica(
            &hub,
            &rental,
            &SyncScope::repository(repository.clone()),
            &mut { ask },
        )
        .unwrap();
        for store in [&hub, &replica] {
            assert_eq!(store.task(&id).unwrap().unwrap().title, "newer hub edit");
        }
    }

    #[test]
    fn mismatch_names_the_machine_to_upgrade_before_looking_up_the_repository() {
        let root = tempfile::tempdir().unwrap();
        let hub =
            loopflow_execution::store::opening::open_ephemeral(&root.path().join("loopflow.db"))
                .unwrap();
        for (client, action) in [
            (PLAN_PROTOCOL_VERSION + 1, "upgrade the hub"),
            (PLAN_PROTOCOL_VERSION - 1, "upgrade this Machine"),
        ] {
            let repository = RepositoryId::new();
            let apply = apply_here(
                &hub,
                &PlanApplyRequest {
                    protocol_version: client,
                    scope: SyncScope::repository(repository.clone()),
                    sender_machine: MachineId::new(),
                    sender_seq: 1,
                    records: vec![],
                },
            )
            .unwrap_err();
            let changes = changes_here(
                &hub,
                &PlanChangesRequest {
                    protocol_version: client,
                    scope: SyncScope::repository(repository),
                    since: None,
                },
            )
            .unwrap_err();
            for error in [apply, changes] {
                assert_eq!(
                    error
                        .downcast_ref::<loopflow_execution::engine::Error>()
                        .unwrap()
                        .code,
                    loopflow_execution::engine::ErrorCode::Incompatible
                );
                assert!(error.to_string().contains(action), "{error}");
            }
            assert!(require_version(client, PLAN_PROTOCOL_VERSION)
                .unwrap_err()
                .to_string()
                .contains(if client > PLAN_PROTOCOL_VERSION {
                    "upgrade this Machine"
                } else {
                    "upgrade the hub"
                }));
        }
    }

    #[test]
    fn refused_routes_leave_the_cursor_rows_and_receipt_untouched() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("loopflow.db");
        let store = loopflow_execution::store::opening::open_ephemeral(&path).unwrap();
        let repo = root.path().to_str().unwrap();
        let repository = loopflow_storage::test_fixture::repository(&store, repo);
        let hub = MachineId::new();
        let task = WorkId::new();
        store
            .create_task(&NewTask {
                id: task.clone(),
                repository_id: repository.clone(),
                parent_task_id: None,
                project_id: None,
                title: "held".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let replica = |action| replica_here(&store, PLAN_PROTOCOL_VERSION, &hub, action);
        replica(PlanReplicaAction::Cursor {
            scope: SyncScope::repository(repository.clone()),
        })
        .unwrap();
        let initial = PlanChangesResponse {
            protocol_version: PLAN_PROTOCOL_VERSION,
            seq: 17,
            more: false,
            records: vec![],
        };
        replica(PlanReplicaAction::Import {
            scope: SyncScope::repository(repository.clone()),
            page: initial.clone(),
        })
        .unwrap();
        let (upload, _) = store
            .stage_plan_upload(
                repo,
                &SyncScope::repository(repository.clone()),
                hub.as_str(),
                None,
                usize::MAX,
            )
            .unwrap()
            .unwrap();
        let mut request = PlanApplyRequest {
            sender_seq: 1,
            records: vec![],
            ..upload.clone()
        };
        let receipt = apply_here(&store, &request).unwrap();
        let valid = PlanRecord {
            kind: PlanRecordKind::Work,
            id: task.to_string(),
            fields: vec![PlanField::Title(Some("would mutate".into()))],
        };
        let invalid = PlanRecord {
            fields: vec![PlanField::MemoryText("wrong kind".into())],
            ..valid.clone()
        };
        let db = rusqlite::Connection::open(path).unwrap();
        let saved = || -> (i64, Option<String>, i64, String) {
            db.query_row("SELECT o.seq,o.page,r.seq,r.not_taken FROM plan_outgoing o JOIN plan_received r USING(repository_id)", [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).unwrap()
        };
        let held = store.plan_carrier(repo).unwrap().unwrap();
        let before = saved();
        let unchanged = || {
            assert_eq!(saved(), before);
            assert_eq!(store.plan_carrier(repo).unwrap().unwrap(), held);
            assert_eq!(store.task(&task).unwrap().unwrap().title, "held");
        };
        let reject = |error: anyhow::Error, code, message: &str| {
            let refusal = error.downcast_ref::<Error>().unwrap();
            assert_eq!(refusal.code, code, "{refusal}");
            assert!(refusal.to_string().contains(message), "{refusal}");
        };

        let import = |protocol_version, records| PlanReplicaAction::Import {
            scope: SyncScope::repository(repository.clone()),
            page: PlanChangesResponse {
                protocol_version,
                records,
                seq: 18,
                ..initial.clone()
            },
        };
        reject(
            replica(import(PLAN_PROTOCOL_VERSION - 1, vec![valid.clone()])).unwrap_err(),
            ErrorCode::Incompatible,
            "plan protocol",
        );
        unchanged();

        request.sender_seq += 1;
        request.records = vec![valid.clone(), invalid];
        let message = format!("Work {task} carries a field of another kind");
        reject(
            apply_here(&store, &request).unwrap_err(),
            ErrorCode::Invalid,
            &message,
        );
        reject(
            replica(import(PLAN_PROTOCOL_VERSION, request.records.clone())).unwrap_err(),
            ErrorCode::Invalid,
            &message,
        );
        unchanged();

        db.execute(
            "UPDATE plan_epoch SET protocol_version=?1",
            [PLAN_PROTOCOL_VERSION + 1],
        )
        .unwrap();
        request.records = vec![valid.clone()];
        let changes = PlanChangesRequest {
            protocol_version: PLAN_PROTOCOL_VERSION,
            scope: SyncScope::repository(repository.clone()),
            since: Some(17),
        };
        reject(
            changes_here(&store, &changes).unwrap_err(),
            ErrorCode::Incompatible,
            "upgrade the hub",
        );
        let unbound = PlanChangesRequest {
            scope: SyncScope::repository(RepositoryId::new()),
            ..changes
        };
        let error = changes_here(&store, &unbound).unwrap_err();
        assert!(!super::missing_checkout(
            &error,
            &unbound.scope.repository_id().unwrap()
        ));
        reject(
            error,
            ErrorCode::Incompatible,
            "upgrade the serving Machine",
        );
        reject(
            apply_here(&store, &request).unwrap_err(),
            ErrorCode::Incompatible,
            "upgrade the hub",
        );
        for action in [
            PlanReplicaAction::Cursor {
                scope: SyncScope::repository(repository.clone()),
            },
            import(PLAN_PROTOCOL_VERSION, vec![valid]),
            PlanReplicaAction::Stage {
                scope: SyncScope::repository(repository.clone()),
            },
            PlanReplicaAction::Acknowledge {
                scope: SyncScope::repository(repository.clone()),
                sequence: upload.sender_seq,
                receipt,
            },
        ] {
            reject(
                replica(action).unwrap_err(),
                ErrorCode::Incompatible,
                "upgrade the rental",
            );
        }
        unchanged();
    }

    #[test]
    fn bind_back_preserves_local_closes_and_lost_reply_newer_edit() {
        use loopflow_storage::execution::TaskState;
        let dir = tempfile::tempdir().unwrap();
        let hub = opening::open_ephemeral(&dir.path().join("hub.db")).unwrap();
        let spoke = opening::open_ephemeral(&dir.path().join("spoke.db")).unwrap();
        let peer = hub.saved_local_machine().unwrap().id;
        let [repo, previous_repo, current_repo] = ["spoke", "previous", "current"].map(|name| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path
        });
        let repo = repo.to_str().unwrap();
        let previous_repo = previous_repo.to_str().unwrap();
        let project = loopflow_storage::test_fixture::project(&hub, previous_repo, "previous");
        let previous = hub.repository_id(previous_repo).unwrap().unwrap();
        let current =
            loopflow_storage::test_fixture::repository(&hub, current_repo.to_str().unwrap());
        let add = |title| {
            loopflow_storage::test_fixture::project_task(&hub, &previous, &project.id, title, None)
        };
        let done = add("Complete while away");
        let abandoned = add("Abandon while away");
        let reopen = add("Reopen after losing reply");
        let delivered = add("Hub reopened after delivery");
        let bind = |id| {
            spoke
                .register_repository(
                    repo,
                    &spoke.repository_registration(repo).unwrap(),
                    id,
                    true,
                    None,
                )
                .unwrap();
        };
        let sync = || exchange(&spoke, repo, &peer, &mut TestHub::new(&hub, changes_here)).unwrap();
        bind(&previous);
        sync();
        for id in [&reopen, &delivered] {
            spoke.abandon_task_now(id, "Retired", None).unwrap();
        }
        let scope = SyncScope::repository(previous.clone());
        let (request, _) = spoke
            .stage_plan_upload(repo, &scope, peer.as_str(), None, BUDGET)
            .unwrap()
            .unwrap();
        assert!(apply_here(&hub, &request).unwrap().not_taken.is_empty());
        // Drop the receipt. Only one of these fields is still owed to the hub.
        hub.reopen_task(&delivered, None).unwrap();
        bind(&current);
        spoke.reopen_task(&reopen, None).unwrap();
        spoke
            .complete_task_now(&spoke.task(&done).unwrap().unwrap(), None, None)
            .unwrap();
        spoke
            .abandon_task_now(&abandoned, "No longer needed", None)
            .unwrap();
        sync();
        assert_eq!(hub.task_state(&done).unwrap(), TaskState::Unstarted);
        assert_eq!(hub.task_state(&reopen).unwrap(), TaskState::Abandoned);
        bind(&previous);
        sync();
        for store in [&hub, &spoke] {
            assert_eq!(store.task_state(&done).unwrap(), TaskState::Done);
            assert_eq!(store.task_state(&abandoned).unwrap(), TaskState::Abandoned);
            assert_eq!(store.task_state(&reopen).unwrap(), TaskState::Unstarted);
            assert_eq!(store.task_state(&delivered).unwrap(), TaskState::Unstarted);
        }
        assert_eq!(spoke.plan_unsent(repo, peer.as_str(), 0).unwrap().count, 0);
    }

    #[test]
    fn rebinding_drops_the_previous_cursor_even_if_its_pull_is_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let open = |name| {
            loopflow_execution::store::opening::open_ephemeral(&dir.path().join(name)).unwrap()
        };
        let (hub, spoke) = (open("hub.db"), open("spoke.db"));
        let peer = hub.saved_local_machine().unwrap().id;
        let repo = "/spoke";
        loopflow_storage::test_fixture::project(&hub, "/previous", "previous");
        let previous = hub.repository_id("/previous").unwrap().unwrap();
        let current = loopflow_storage::test_fixture::repository(&hub, "/current");
        let bind = |id| {
            let registration = spoke.repository_registration(repo).unwrap();
            assert!(spoke
                .register_repository(repo, &registration, id, true, None)
                .unwrap());
        };
        bind(&previous);
        exchange(&spoke, repo, &peer, &mut TestHub::new(&hub, changes_here)).unwrap();
        let held = spoke.plan_carrier(repo).unwrap().unwrap();
        assert!(held.bootstrapped);
        assert!(held.seen_seq.unwrap() > 0);
        bind(&previous);
        assert_eq!(spoke.plan_carrier(repo).unwrap().unwrap(), held);

        let mut in_flight =
            TestHub::new(&hub, |hub: &SqliteStore, request: &PlanChangesRequest| {
                let page = changes_here(hub, request)?;
                bind(&current);
                Ok(page)
            });
        let error = exchange(&spoke, repo, &peer, &mut in_flight).unwrap_err();
        assert!(error.to_string().contains("no longer bound"), "{error}");
        let reset = spoke.plan_carrier(repo).unwrap().unwrap();
        assert!(!reset.bootstrapped);
        assert_eq!(reset.seen_seq, None);
        assert_eq!(reset.error, None);

        let mut cursors = Vec::new();
        let mut client = TestHub::new(&hub, |hub: &SqliteStore, request: &PlanChangesRequest| {
            assert_eq!(request.scope.repository_id(), Some(current.clone()));
            cursors.push(request.since);
            changes_here(hub, request)
        });
        exchange(&spoke, repo, &peer, &mut client).unwrap();
        assert_eq!(cursors.first(), Some(&None));
    }

    #[test]
    fn a_later_page_cannot_hide_a_malformed_record_from_the_spoke() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&dir.path().join("db")).unwrap();
        let repo = "/spoke";
        let repository = loopflow_storage::test_fixture::repository(&store, repo);
        let hub = MachineId::new();
        let held = store
            .select_carrier(
                repo,
                &SyncScope::repository(repository.clone()),
                hub.as_str(),
            )
            .unwrap();
        let task = WorkId::new();
        let mut seen = Vec::new();
        let mut client = TestHub::new(&store, |_: &SqliteStore, request: &PlanChangesRequest| {
            seen.push(request.since);
            let first = request.since.is_none();
            Ok(PlanChangesResponse {
                protocol_version: PLAN_PROTOCOL_VERSION,
                seq: if first { 1 } else { 2 },
                more: first,
                records: vec![PlanRecord {
                    kind: PlanRecordKind::Work,
                    id: task.to_string(),
                    fields: if first {
                        vec![PlanField::MemoryText("wrong kind".into())]
                    } else {
                        vec![PlanField::Title(Some("valid".into()))]
                    },
                }],
            })
        });
        let error = super::pull(
            &store,
            &mut client,
            repo,
            &SyncScope::repository(repository),
            &hub,
            None,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("Work {task} carries a field of another kind")),
            "{error}"
        );
        assert_eq!(seen, vec![None]);
        assert_eq!(store.plan_carrier(repo).unwrap().unwrap(), held);
        assert!(store.task(&task).unwrap().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn explicit_sync_expires_even_when_the_worker_queue_is_full() {
        use super::{mpsc, watch, Arc, AtomicBool, Handle, StoreChanges, EXCHANGE_DEADLINE};
        let dir = tempfile::tempdir().unwrap();
        let changes = StoreChanges::watch(&dir.path().join("db"));
        let (requests, mut incoming) = mpsc::channel(1);
        let handle = Handle {
            requests,
            reload: Arc::new(AtomicBool::new(false)),
            wake: changes.waker(),
            sequence: watch::channel(Ok(None)).1,
        };
        let started = tokio::time::Instant::now();
        let (queued, waiting) = tokio::join!(
            handle.sync(Some(dir.path().into())),
            handle.sync(Some(dir.path().into())),
        );
        for result in [queued, waiting] {
            let error = result
                .unwrap_err()
                .downcast::<loopflow_execution::engine::Error>()
                .unwrap();
            assert_eq!(error.code, ErrorCode::Unavailable);
        }
        assert!(started.elapsed() < EXCHANGE_DEADLINE + super::Duration::from_secs(1));
        assert!(incoming.try_recv().unwrap().reply.is_closed());
        assert!(incoming.is_empty());
    }

    fn start_watch(
        path: &std::path::Path,
    ) -> (
        super::Handle,
        super::CancellationToken,
        std::thread::JoinHandle<()>,
    ) {
        use super::{
            mpsc, watch, Arc, AtomicBool, CancellationToken, Handle, StoreChanges, Worker,
        };

        let changes = StoreChanges::watch(path);
        let wake = changes.waker();
        let (requests, incoming) = mpsc::channel(1);
        let (sequence, reading) = watch::channel(Ok(None));
        let reload = Arc::new(AtomicBool::new(true));
        let handle = Handle {
            requests,
            reload: reload.clone(),
            wake: wake.clone(),
            sequence: reading,
        };
        let stop = CancellationToken::new();
        let worker = Worker::new(wake, stop.clone());
        let worker_path = path.to_owned();
        let worker = std::thread::spawn(move || {
            watch(worker_path, changes, incoming, reload, sequence, worker)
        });
        (handle, stop, worker)
    }

    #[tokio::test]
    async fn a_running_watch_follows_a_replacement_then_reports_its_reader_floor() {
        use loopflow_execution::store::opening::open_ephemeral;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let replacement = dir.path().join("replacement");
        drop(open_ephemeral(&path).unwrap());
        drop(open_ephemeral(&replacement).unwrap());
        let (_guard, stale) = crate::server::service::watch_reader_floor(&path);
        let (handle, stop, worker) = start_watch(&path);
        let result = tokio::time::timeout(super::Duration::from_secs(5), async {
            let before = handle.changed(None).await?;
            let db = rusqlite::Connection::open(&replacement)?;
            db.execute(
                "INSERT INTO plan_changes(seq,repo,owner_table,owner_id)
                 VALUES(?1,'repo','tasks','new')",
                [before + 1],
            )?;
            drop(db);
            std::fs::rename(replacement, &path)?;
            handle.wake.wake();
            let after = handle.changed(Some(before)).await?;
            rusqlite::Connection::open(&path)?.execute(
                "INSERT INTO schema_migrations(version,applied_at,reader_floor)
                 VALUES ('future',unixepoch(),'future')",
                [],
            )?;
            handle.wake.wake();
            stale.cancelled().await;
            let answer = handle.changed(Some(after)).await;
            Ok::<_, anyhow::Error>((before, after, answer))
        })
        .await;
        stop.cancel();
        handle.finish().await;
        worker.join().unwrap();
        let (before, after, answer) = result.unwrap().unwrap();
        assert_eq!(after, before + 1);
        assert!(answer.unwrap_err().to_string().contains("lf install"));
    }

    #[tokio::test]
    async fn a_running_watch_refuses_instead_of_reusing_a_pre_upgrade_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let store = loopflow_execution::store::opening::open_ephemeral(&path).unwrap();
        let (handle, stop, worker) = start_watch(&path);
        let result = async {
            let timeout = super::Duration::from_secs(5);
            let before = tokio::time::timeout(timeout, handle.changed(None)).await??;
            rusqlite::Connection::open(path)?.execute(
                "UPDATE plan_epoch SET protocol_version=?1",
                [PLAN_PROTOCOL_VERSION + 1],
            )?;
            handle.wake.wake();
            let waiting = tokio::time::timeout(timeout, handle.changed(Some(before))).await?;
            let new_reader = handle.changed(None).await;
            Ok::<_, anyhow::Error>((waiting, new_reader))
        }
        .await;
        stop.cancel();
        handle.finish().await;
        worker.join().unwrap();
        // Keep the original SQLite connection open throughout the upgrade.
        assert!(store.saved_local_machine().is_ok());
        let (waiting, new_reader) = result.unwrap();
        for answer in [waiting, new_reader] {
            let error = answer.unwrap_err();
            assert_eq!(error.code, ErrorCode::Incompatible);
            assert!(
                error.to_string().contains("upgrade the serving Machine"),
                "{error}"
            );
        }
    }
}
