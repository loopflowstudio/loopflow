//! The Machine's only hub transport, and the versioned operations it serves.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, Context, Result};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::{Connection, RequestError};
use loopflow_execution::machine::wire::{PlanReplicaAction, PlanReplicaAnswer, ServerOperation};
use loopflow_execution::ops::plan_hub;
use loopflow_execution::repository::location;
use loopflow_execution::store;
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_model::plan::{
    NotTakenRecord, PlanApplyRequest, PlanApplyResponse, PlanChangesRequest, PlanChangesResponse,
    PLAN_PROTOCOL_VERSION,
};
use loopflow_storage::changes::{StoreChanges, StoreWaker};
use loopflow_storage::sqlite::plan_carriers::{NotTaken, PlanCarrier};
use loopflow_storage::sqlite::SqliteStore;
use tokio::sync::{mpsc, oneshot};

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
}

struct SyncRequest {
    directory: PathBuf,
    reply: oneshot::Sender<Result<()>>,
}

impl Handle {
    pub(super) async fn sync(&self, directory: Option<PathBuf>) -> Result<()> {
        let Some(directory) = directory else {
            self.reload.store(true, Ordering::Release);
            self.wake.wake();
            return Ok(());
        };
        let (reply, result) = oneshot::channel();
        self.requests.send(SyncRequest { directory, reply }).await?;
        self.wake.wake();
        result.await?
    }
}

pub(super) fn start() -> Result<Handle> {
    let path = store::default_db_path();
    let changes = StoreChanges::watch(&path);
    let wake = changes.waker();
    let (requests, incoming) = mpsc::channel(16);
    let reload = Arc::new(AtomicBool::new(true));
    let handle = Handle {
        requests,
        wake,
        reload: reload.clone(),
    };
    std::thread::Builder::new()
        .name("plan-sync".into())
        .spawn(move || {
            loopflow_execution::journal::request::isolate(|| {
                watch(path, changes, incoming, reload)
            });
        })?;
    Ok(handle)
}

fn watch(
    path: PathBuf,
    mut changes: StoreChanges,
    mut incoming: mpsc::Receiver<SyncRequest>,
    reload: Arc<AtomicBool>,
) {
    let mut sqlite = None;
    let mut worker = Worker::default();
    let mut probe = SystemTime::now();
    loop {
        let now = SystemTime::now();
        let mut request = match incoming.try_recv() {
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
            if sqlite.is_none() && refresh && path.exists() {
                sqlite = Some(store::open_sqlite(&path)?);
            }
            let Some(store) = &sqlite else {
                anyhow::ensure!(request.is_none(), "Machine registry is absent");
                return Ok(None);
            };
            if refresh {
                worker.set_hub(store, plan_hub::hub(store)?)?;
            }
            if reconfigure {
                worker.reset();
            }
            if let Some(request) = request.take() {
                let result = worker.sync(store, &request.directory);
                let _ = request.reply.send(result);
            }
            if now >= worker.rentals_due.unwrap_or(now) {
                worker.rentals_due = Some(now + PULL_EVERY);
                poll_rentals(store)?;
            }
            let next = worker.tick(store, refresh)?;
            Ok(next.into_iter().chain(worker.rentals_due).min())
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

#[derive(Default)]
struct Worker {
    hub: Option<Machine>,
    hub_retry: Retry,
    repositories: BTreeMap<String, Retry>,
    planning_revision: Option<i64>,
    due: Option<SystemTime>,
    rentals_due: Option<SystemTime>,
}

impl Worker {
    fn set_hub(&mut self, store: &SqliteStore, hub: Machine) -> Result<()> {
        if !self
            .hub
            .as_ref()
            .is_some_and(|current| current.id == hub.id && current.route == hub.route)
        {
            // A previous exchange can finish after the CLI clears its hub.
            if hub.is_local()
                && self
                    .hub
                    .as_ref()
                    .is_some_and(|previous| !previous.is_local())
            {
                store.forget_carrier()?;
            }
            self.reset();
        }
        self.hub = Some(hub);
        Ok(())
    }

    fn reset(&mut self) {
        self.hub_retry = Retry::default();
        self.repositories.clear();
        self.planning_revision = None;
        self.due = None;
    }

    fn sync(&mut self, store: &SqliteStore, directory: &Path) -> Result<()> {
        let Some(hub) = self.hub.as_ref().filter(|hub| !hub.is_local()) else {
            return Ok(());
        };
        let repo = loopflow_execution::repository::discover(directory)?.to_string();
        let mut client = SshPlanCarrier::new(hub);
        self.hub_retry = Retry::default();
        let result = exchange(store, &repo, hub, &mut client);
        self.hub_retry.finish(client.disconnected());
        let retry = self.repositories.entry(repo).or_default();
        *retry = Retry::default();
        retry.finish(result.is_err());
        result
    }

    fn tick(&mut self, store: &SqliteStore, refresh: bool) -> Result<Option<SystemTime>> {
        let Some(hub) = self.hub.as_ref().filter(|hub| !hub.is_local()) else {
            return Ok(None);
        };
        let now = SystemTime::now();
        if self.hub_retry.blocked(now) {
            return Ok(self.hub_retry.due);
        }
        let planning = store.revisions()?.planning;
        let changed = self.planning_revision != Some(planning);
        if !refresh && !changed && self.due.is_some_and(|due| due > now) {
            return Ok(self.due);
        }
        self.planning_revision = Some(planning);
        let mut client = SshPlanCarrier::new(hub);
        let repos = store.plan_sync_repositories()?;
        self.repositories.retain(|repo, _| repos.contains_key(repo));
        for (repo, unsent) in repos {
            if !Path::new(&repo).is_dir() {
                self.repositories.remove(&repo);
                continue;
            }
            let retry = self.repositories.entry(repo.clone()).or_default();
            if !retry.ready(now, changed && unsent) {
                continue;
            }
            let result = exchange(store, &repo, hub, &mut client);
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
    fn prepare_checkout(&mut self, repository: &RepositoryId, origin: String) -> Result<()>;
}

/// A tick can visit several repositories through the same authenticated Machine
/// connection. Each operation names its repository in the payload.
struct SshPlanCarrier<'a> {
    hub: &'a Machine,
    connection: Option<Result<Connection>>,
}

impl<'a> SshPlanCarrier<'a> {
    fn new(hub: &'a Machine) -> Self {
        Self {
            hub,
            connection: None,
        }
    }

    fn disconnected(&self) -> bool {
        self.connection.as_ref().is_some_and(Result::is_err)
    }

    fn open(&mut self) -> Result<&mut Connection> {
        let connected = self.connection.get_or_insert_with(|| {
            let connection =
                Connection::open_peer(self.hub, Some(Instant::now() + EXCHANGE_DEADLINE))?;
            if connection.welcome().server_revision < 12 {
                return Err(Error::new(
                    ErrorCode::Incompatible,
                    "the hub predates the versioned plan protocol; upgrade the hub",
                )
                .into());
            }
            Ok(connection)
        });
        connected
            .as_mut()
            .map_err(|error| Error::refused(error, ErrorCode::Unavailable).into())
    }
}

impl PlanCarrierClient for SshPlanCarrier<'_> {
    fn connect(&mut self) -> Result<()> {
        self.open().map(drop)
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

impl SshPlanCarrier<'_> {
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
        let answer = match self
            .open()?
            .request_as(operation, None, None, disconnected, until)
        {
            Ok(answer) => answer.result,
            Err(RequestError::Refused(error)) => return Err(error.into()),
            Err(error) => {
                let error = error.into_error();
                let refusal = Error::refused(&error, ErrorCode::Unavailable);
                self.connection = Some(Err(error));
                return Err(refusal.into());
            }
        };
        Ok(answer)
    }
}

fn require_version(hub: u32, client: u32) -> Result<()> {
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
    )
    .into())
}

fn exchange(
    store: &SqliteStore,
    repo: &str,
    hub: &Machine,
    client: &mut impl PlanCarrierClient,
) -> Result<()> {
    let Some(repository) = store.repository_id(repo)? else {
        return Ok(());
    };
    let held = store.select_scoped_carrier(repo, hub.id.as_str(), plan_hub::scope(repo))?;
    let result = (|| {
        // Leave local edits coalescible while the hub is unreachable.
        client.connect()?;
        match exchange_pages(store, repo, &repository, &held, client) {
            Err(error) if missing_checkout(&error, &repository) => {
                let origin = location::clone_origin(Path::new(repo)).ok_or_else(|| {
                    anyhow!("this checkout has no origin; on the hub run `lf config repo --bind {repository}` in its checkout")
                })?;
                client.prepare_checkout(&repository, origin)?;
                exchange_pages(store, repo, &repository, &carrier(store, repo)?, client)
            }
            result => result,
        }
    })();
    match result {
        Ok(skipped) => {
            let refused = NotTaken::of(&skipped);
            store.record_carrier_exchange(repo, Ok(refused.as_ref()))?;
            refused.map_or(Ok(()), |not_taken| Err(not_taken.into()))
        }
        Err(error) => {
            store.record_carrier_exchange(repo, Err(&format!("{error:#}")))?;
            Err(error)
        }
    }
}

fn exchange_pages(
    store: &SqliteStore,
    repo: &str,
    repository: &RepositoryId,
    held: &PlanCarrier,
    client: &mut impl PlanCarrierClient,
) -> Result<Vec<NotTakenRecord>> {
    if !held.bootstrapped {
        // Establish the hub’s copy before offering any local records.
        pull(store, client, repo, repository, held)?;
    }
    let mut skipped = send(store, client, repo, repository, held)?;
    skipped.extend(pull(
        store,
        client,
        repo,
        repository,
        &carrier(store, repo)?,
    )?);
    Ok(skipped)
}

fn carrier(store: &SqliteStore, repo: &str) -> Result<PlanCarrier> {
    store
        .plan_carrier(repo)?
        .ok_or_else(|| anyhow!("the hub changed during the exchange"))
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
    repository: &RepositoryId,
    held: &PlanCarrier,
) -> Result<Vec<NotTakenRecord>> {
    let mut since = held.seen_seq;
    let mut records = Vec::new();
    let mut positions = HashMap::new();
    let seq = loop {
        let page = client.changes(PlanChangesRequest {
            protocol_version: PLAN_PROTOCOL_VERSION,
            repository: repository.clone(),
            since,
        })?;
        for record in page.records {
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
    Ok(store.apply_scoped_plan_records(
        repo,
        &records,
        Some(seq),
        &store::ownership::machine_names(store)?,
        held.scope,
    )?)
}

fn send(
    store: &SqliteStore,
    client: &mut impl PlanCarrierClient,
    repo: &str,
    repository: &RepositoryId,
    held: &PlanCarrier,
) -> Result<Vec<NotTakenRecord>> {
    let mut cursor = None;
    let mut skipped = Vec::new();
    while let Some((request, next)) =
        store.stage_plan_upload(repo, repository, held, cursor.as_ref(), BUDGET)?
    {
        let applied = client.apply(request.clone())?;
        store.acknowledge_plan_upload(repo, &request, &applied.not_taken)?;
        skipped.extend(applied.not_taken);
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    Ok(skipped)
}

/// `plan.apply`: take in another Machine's records here.
pub(super) fn apply_here(
    store: &SqliteStore,
    request: &PlanApplyRequest,
) -> Result<PlanApplyResponse> {
    require_version(PLAN_PROTOCOL_VERSION, request.protocol_version)?;
    let repo = checkout(store, &request.repository)?;
    let not_taken = store.receive_plan_upload(
        &repo,
        request,
        &store::ownership::machine_names(store)?,
        plan_hub::scope(&repo),
    )?;
    Ok(PlanApplyResponse {
        protocol_version: PLAN_PROTOCOL_VERSION,
        not_taken,
    })
}

/// `plan.changes`: what changed here after the spoke's cursor.
pub(super) fn changes_here(
    store: &SqliteStore,
    request: &PlanChangesRequest,
) -> Result<PlanChangesResponse> {
    require_version(PLAN_PROTOCOL_VERSION, request.protocol_version)?;
    let repo = checkout(store, &request.repository)?;
    let page = store.scoped_plan_records_since(
        &repo,
        request.since.unwrap_or(0),
        BUDGET,
        plan_hub::scope(&repo),
    )?;
    Ok(PlanChangesResponse {
        protocol_version: PLAN_PROTOCOL_VERSION,
        records: page.records,
        seq: page.seq,
        more: page.more,
    })
}

fn checkout(store: &SqliteStore, repository: &RepositoryId) -> Result<String> {
    store
        .repository_path(repository)
        .context("read the repository's checkout")?
        .ok_or_else(|| {
            Error::new(
                ErrorCode::NotFound,
                format!("the hub has no checkout of repository {repository}"),
            )
            .with(serde_json::json!({ "repository": repository }))
            .into()
        })
}

pub(super) fn replica_here(
    store: &SqliteStore,
    protocol_version: u32,
    hub: &MachineId,
    action: PlanReplicaAction,
) -> Result<PlanReplicaAnswer> {
    require_version(protocol_version, PLAN_PROTOCOL_VERSION)?;
    use PlanReplicaAction::*;
    Ok(match action {
        Cursor { repository } => {
            let repo = checkout(store, &repository)?;
            let held = store.select_scoped_carrier(&repo, hub.as_str(), plan_hub::scope(&repo))?;
            PlanReplicaAnswer::Cursor {
                since: held.seen_seq,
                bootstrapped: held.bootstrapped,
            }
        }
        Import { repository, page } => {
            require_version(page.protocol_version, PLAN_PROTOCOL_VERSION)?;
            let repo = checkout(store, &repository)?;
            let not_taken = store.apply_replica_page(
                &repo,
                &page,
                &store::ownership::machine_names(store)?,
                hub.as_str(),
            )?;
            PlanReplicaAnswer::Imported { not_taken }
        }
        Stage { repository } => {
            let repo = checkout(store, &repository)?;
            let held = carrier(store, &repo)?;
            anyhow::ensure!(
                held.peer == hub.as_str() && held.bootstrapped,
                "the replica has not read this hub's plan"
            );
            let upload = store.stage_plan_upload(&repo, &repository, &held, None, BUDGET)?;
            PlanReplicaAnswer::Staged {
                upload: upload.map(|(request, _)| request),
            }
        }
        Acknowledge {
            repository,
            sequence,
            receipt,
        } => {
            require_version(receipt.protocol_version, PLAN_PROTOCOL_VERSION)?;
            let repo = checkout(store, &repository)?;
            store.acknowledge_replica_page(
                &repo,
                &repository,
                hub.as_str(),
                sequence,
                &receipt.not_taken,
            )?;
            PlanReplicaAnswer::Acknowledged
        }
    })
}

/// The hub dials the rental. All writes are ordinary uploads, with the rental's
/// frozen page and sender sequence, or ordinary hub records after its cursor.
pub(crate) fn drain_rental(store: &SqliteStore, rental: &Machine) -> Result<()> {
    let repositories = store.rental_repositories(&rental.id)?;
    if repositories.is_empty() {
        return Ok(());
    }
    let locks = store.home_dir()?.join("locks");
    std::fs::create_dir_all(&locks)?;
    let _held = loopflow_storage::lock_file::lock_exclusive_verified(
        &locks.join(format!("plan-{}.lock", rental.id)),
    )?;
    exchange_rental_locked(store, rental, &repositories)
}

fn poll_rentals(store: &SqliteStore) -> Result<()> {
    for rental in loopflow_execution::rental::recovery::live_rentals(store)? {
        let Some(id) = rental.machine_id else {
            continue;
        };
        let Some(machine) = store::machines::machine_by_id(store, &id)? else {
            continue;
        };
        if let Err(error) = drain_rental(store, &machine) {
            tracing::debug!(rental=%rental.id, error=%format!("{error:#}"), "rental plan exchange pending");
        }
    }
    Ok(())
}

fn exchange_rental_locked(
    store: &SqliteStore,
    rental: &Machine,
    repositories: &[RepositoryId],
) -> Result<()> {
    let hub = store.saved_local_machine()?.id;
    // A provider can put a lease token in the SSH destination. Use the
    // rental's label in transport errors.
    let mut connection = Connection::open_peer(rental, Some(Instant::now() + EXCHANGE_DEADLINE))
        .map_err(|_| anyhow!("could not open a plan connection to {}", rental.name()))?;
    let deadline = Instant::now() + RENTAL_EXCHANGE_BUDGET;
    let mut ask = |action| -> Result<PlanReplicaAnswer> {
        anyhow::ensure!(
            Instant::now() < deadline,
            "rental plan exchange is still draining"
        );
        let answer = connection
            .request_as(
                ServerOperation::PlanReplica {
                    protocol_version: PLAN_PROTOCOL_VERSION,
                    hub: hub.clone(),
                    action,
                },
                None,
                None,
                ErrorCode::Unavailable,
                Some(deadline.min(Instant::now() + EXCHANGE_DEADLINE)),
            )
            .map_err(|error| match error {
                RequestError::Refused(refusal) => refusal.into(),
                _ => anyhow!("the plan connection to {} failed", rental.name()),
            })?;
        Ok(serde_json::from_value(answer.result)?)
    };
    for repository in repositories {
        exchange_replica(store, &rental.id, repository, &mut ask)?;
    }
    Ok(())
}

fn exchange_replica(
    store: &SqliteStore,
    rental: &MachineId,
    repository: &RepositoryId,
    ask: &mut impl FnMut(PlanReplicaAction) -> Result<PlanReplicaAnswer>,
) -> Result<()> {
    use PlanReplicaAction::*;
    let PlanReplicaAnswer::Cursor {
        mut since,
        bootstrapped,
    } = ask(Cursor {
        repository: repository.clone(),
    })?
    else {
        anyhow::bail!("the rental did not return its plan cursor");
    };
    if !bootstrapped {
        since = send_replica_changes(store, repository, since, ask)?;
    }
    let mut checked_after_pull = false;
    loop {
        let PlanReplicaAnswer::Staged { upload } = ask(Stage {
            repository: repository.clone(),
        })?
        else {
            anyhow::bail!("the rental did not return its staged upload");
        };
        let Some(upload) = upload else {
            if checked_after_pull {
                break;
            }
            // More local edits can land while the rental imports hub pages.
            since = send_replica_changes(store, repository, since, ask)?;
            checked_after_pull = true;
            continue;
        };
        checked_after_pull = false;
        anyhow::ensure!(
            &upload.repository == repository && &upload.sender_machine == rental,
            "the staged plan upload names another repository or Machine"
        );
        let receipt = apply_here(store, &upload)?;
        let refused = NotTaken::of(&receipt.not_taken);
        let PlanReplicaAnswer::Acknowledged = ask(Acknowledge {
            repository: repository.clone(),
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
    repository: &RepositoryId,
    mut since: Option<i64>,
    ask: &mut impl FnMut(PlanReplicaAction) -> Result<PlanReplicaAnswer>,
) -> Result<Option<i64>> {
    loop {
        let page = changes_here(
            store,
            &PlanChangesRequest {
                protocol_version: PLAN_PROTOCOL_VERSION,
                repository: repository.clone(),
                since,
            },
        )?;
        since = Some(page.seq);
        let more = page.more;
        let PlanReplicaAnswer::Imported { not_taken } = ask(PlanReplicaAction::Import {
            repository: repository.clone(),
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
        PlanCarrierClient, PlanReplicaAction,
    };
    use anyhow::Result;
    use loopflow_model::durable::{MachineId, RepositoryId};
    use loopflow_model::plan::{
        PlanApplyRequest, PlanApplyResponse, PlanChangesRequest, PlanChangesResponse,
        PLAN_PROTOCOL_VERSION,
    };
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::work::task::{NewTask, TaskUpdate};

    struct TestHub<'a>(&'a SqliteStore);

    impl PlanCarrierClient for TestHub<'_> {
        fn connect(&mut self) -> Result<()> {
            Ok(())
        }

        fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse> {
            apply_here(self.0, &request)
        }

        fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse> {
            changes_here(self.0, &request)
        }

        fn prepare_checkout(&mut self, repository: &RepositoryId, origin: String) -> Result<()> {
            loopflow_execution::repository::location::checkout_of(
                self.0,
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
            .register_repository(spoke_repo, &registration, &id, true)
            .unwrap());
        let task = loopflow_model::durable::TaskId::new();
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
        exchange(&spoke, spoke_repo, &machine, &mut TestHub(&hub)).unwrap();
        assert_eq!(spoke.task(&task).unwrap().unwrap().title, "from hub");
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
            .register_repository(rental_repo, &registration, &repository, true)
            .unwrap());
        let hub_id = hub.saved_local_machine().unwrap().id;
        let rental = replica.saved_local_machine().unwrap().id;
        let ask = |action| replica_here(&replica, PLAN_PROTOCOL_VERSION, &hub_id, action);
        exchange_replica(&hub, &rental, &repository, &mut { ask }).unwrap();

        let id = loopflow_model::durable::TaskId::new();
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
        let lost = exchange_replica(&hub, &rental, &repository, &mut |action| {
            if matches!(action, PlanReplicaAction::Acknowledge { .. }) {
                anyhow::bail!("connection lost before acknowledgment");
            }
            ask(action)
        });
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
        exchange_replica(&hub, &rental, &repository, &mut { ask }).unwrap();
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
                    repository: repository.clone(),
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
                    repository,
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
}
