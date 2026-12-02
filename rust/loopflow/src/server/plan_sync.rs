//! The Machine's only hub transport, and the versioned operations it serves.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, Context, Result};
use loopflow_execution::engine::{Error, ErrorCode};
use loopflow_execution::machine::client::{Connection, RequestError};
use loopflow_execution::machine::wire::ServerOperation;
use loopflow_execution::ops::{plan_carriers, plan_hub};
use loopflow_execution::store;
use loopflow_model::durable::{Machine, RepositoryId};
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
                worker.set_hub(plan_hub::hub(store)?);
            }
            if reconfigure {
                worker.reset();
            }
            if let Some(request) = request.take() {
                let result = worker.sync(store, &request.directory);
                let _ = request.reply.send(result);
            }
            worker.tick(store, refresh)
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
}

impl Worker {
    fn set_hub(&mut self, hub: Option<Machine>) {
        let route = |machine: &Machine| (machine.id.clone(), machine.route.clone());
        if hub.as_ref().map(route) != self.hub.as_ref().map(route) {
            self.reset();
        }
        self.hub = hub;
    }

    fn reset(&mut self) {
        self.hub_retry = Retry::default();
        self.repositories.clear();
        self.planning_revision = None;
        self.due = None;
    }

    fn sync(&mut self, store: &SqliteStore, directory: &Path) -> Result<()> {
        let Some(hub) = &self.hub else { return Ok(()) };
        let repo = loopflow_execution::repository::discover(directory)?.to_string();
        let mut transport = HubConnection::default();
        self.hub_retry = Retry::default();
        let result = exchange(store, &repo, hub, &mut transport);
        self.hub_retry.finish(transport.failure.is_some());
        let retry = self.repositories.entry(repo).or_default();
        *retry = Retry::default();
        retry.finish(result.is_err());
        result
    }

    fn tick(&mut self, store: &SqliteStore, refresh: bool) -> Result<Option<SystemTime>> {
        let Some(hub) = &self.hub else {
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
        let mut transport = HubConnection::default();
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
            let result = exchange(store, &repo, hub, &mut transport);
            retry.finish(result.is_err());
            if let Err(error) = result {
                tracing::debug!(%repo, error = %format!("{error:#}"), "plan exchange pending");
            }
        }
        self.hub_retry.finish(transport.failure.is_some());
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
    fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse>;
    fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse>;
}

/// A tick can visit several repositories through the same authenticated Machine
/// connection. Each operation names its repository in the sender and payload.
#[derive(Default)]
struct HubConnection {
    connection: Option<Connection>,
    failure: Option<anyhow::Error>,
}

impl HubConnection {
    fn open(&mut self, hub: &Machine) -> Result<&mut Connection> {
        if let Some(error) = &self.failure {
            return Err(Error::refused(error, ErrorCode::Unavailable).into());
        }
        if self.connection.is_none() {
            let connected = Connection::open_peer(hub, Some(Instant::now() + EXCHANGE_DEADLINE))
                .and_then(|connection| {
                    if connection.welcome().server_revision < 12 {
                        return Err(Error::new(
                            ErrorCode::Incompatible,
                            "the hub predates the versioned plan protocol; upgrade the hub",
                        )
                        .into());
                    }
                    Ok(connection)
                });
            match connected {
                Ok(connection) => self.connection = Some(connection),
                Err(error) => {
                    let refusal = Error::refused(&error, ErrorCode::Unavailable);
                    self.failure = Some(error);
                    return Err(refusal.into());
                }
            }
        }
        Ok(self.connection.as_mut().expect("the connection opened"))
    }
}

struct SshPlanCarrier<'a> {
    hub: &'a Machine,
    transport: &'a mut HubConnection,
}

impl PlanCarrierClient for SshPlanCarrier<'_> {
    fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse> {
        self.request(
            ServerOperation::PlanApply(request),
            ErrorCode::OutcomeUnknown,
        )
    }

    fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse> {
        self.request(
            ServerOperation::PlanChanges(request),
            ErrorCode::Unavailable,
        )
    }
}

impl SshPlanCarrier<'_> {
    fn request<T: serde::de::DeserializeOwned>(
        &mut self,
        operation: ServerOperation,
        disconnected: ErrorCode,
    ) -> Result<T> {
        let answer = match self.transport.open(self.hub)?.request_as(
            operation,
            None,
            None,
            disconnected,
            Some(Instant::now() + EXCHANGE_DEADLINE),
        ) {
            Ok(answer) => answer.result,
            Err(RequestError::Refused(error)) => return Err(error.into()),
            Err(error) => {
                let error = error.into_error();
                let refusal = Error::refused(&error, ErrorCode::Unavailable);
                self.transport.connection = None;
                self.transport.failure = Some(error);
                return Err(refusal.into());
            }
        };
        let version = serde_json::from_value(answer["protocol_version"].clone()).map_err(|_| {
            Error::new(
                ErrorCode::Incompatible,
                "the hub did not answer with a plan protocol version; upgrade the hub",
            )
        })?;
        require_version(version, PLAN_PROTOCOL_VERSION)?;
        Ok(serde_json::from_value(answer)?)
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
        format!("hub speaks plan protocol v{hub}, client speaks v{client}; {upgrade}",),
    )
    .into())
}

fn exchange(
    store: &SqliteStore,
    repo: &str,
    hub: &Machine,
    transport: &mut HubConnection,
) -> Result<()> {
    exchange_with(store, repo, hub, SshPlanCarrier { hub, transport })
}

fn exchange_with<C: PlanCarrierClient>(
    store: &SqliteStore,
    repo: &str,
    hub: &Machine,
    mut client: C,
) -> Result<()> {
    let Some(repository) = store.repository_id(repo)? else {
        return Ok(());
    };
    let held = store.select_scoped_carrier(repo, hub.id.as_str(), plan_carriers::scope(repo))?;
    let result = (|| {
        if !held.bootstrapped {
            // Establish the hub’s copy before offering any local records.
            pull(store, &mut client, repo, &repository, &held)?;
        }
        let mut skipped = send(store, &mut client, repo, &repository, &held)?;
        let held = store
            .plan_carrier(repo)?
            .ok_or_else(|| anyhow!("the hub changed during the exchange"))?;
        skipped.extend(pull(store, &mut client, repo, &repository, &held)?);
        Ok::<_, anyhow::Error>(skipped)
    })();
    match result {
        Ok(skipped) => {
            store.record_carrier_exchange(repo, None, &skipped)?;
            NotTaken::of(&skipped).map_or(Ok(()), |not_taken| Err(not_taken.into()))
        }
        Err(error) => {
            store.record_carrier_exchange(repo, Some(&format!("{error:#}")), &[])?;
            Err(error)
        }
    }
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
        require_version(page.protocol_version, PLAN_PROTOCOL_VERSION)?;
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
    loop {
        let (records, next) =
            store.pending_plan_records(repo, cursor.as_ref(), BUDGET, held.scope)?;
        if !records.is_empty() {
            let applied = client.apply(PlanApplyRequest {
                protocol_version: PLAN_PROTOCOL_VERSION,
                repository: repository.clone(),
                records: records.clone(),
            })?;
            require_version(applied.protocol_version, PLAN_PROTOCOL_VERSION)?;
            store.acknowledge_plan_records(repo, &records, &applied.not_taken)?;
            skipped.extend(applied.not_taken);
        }
        cursor = next;
        if cursor.is_none() {
            return Ok(skipped);
        }
    }
}

/// `plan.apply`: take in another Machine's records here.
pub(super) fn apply_here(
    store: &SqliteStore,
    request: &PlanApplyRequest,
) -> Result<PlanApplyResponse> {
    require_version(PLAN_PROTOCOL_VERSION, request.protocol_version)?;
    let repo = checkout(store, &request.repository)?;
    let not_taken = store.apply_scoped_plan_records(
        &repo,
        &request.records,
        None,
        &store::ownership::machine_names(store)?,
        plan_carriers::scope(&repo),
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
        plan_carriers::scope(&repo),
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
            anyhow!("the hub has no checkout of repository {repository}; clone it there and run `lf config repo --bind {repository}` in it, or when the hub already holds this plan, run `lf config repo --bind <id>` here with the id `lf config repo` prints in the hub's checkout")
        })
}

#[cfg(test)]
mod tests {
    use super::{apply_here, changes_here, exchange_with, require_version, PlanCarrierClient};
    use anyhow::Result;
    use loopflow_model::durable::RepositoryId;
    use loopflow_model::plan::{
        PlanApplyRequest, PlanApplyResponse, PlanChangesRequest, PlanChangesResponse,
        PLAN_PROTOCOL_VERSION,
    };
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::work::task::NewTask;
    use std::path::Path;

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn canonical_path(dir: &Path) -> String {
        dir.canonicalize().unwrap().to_str().unwrap().to_owned()
    }

    struct HubFixture {
        _root: tempfile::TempDir,
        hub_store: SqliteStore,
        clone_store: SqliteStore,
        clone_repo: String,
    }

    impl HubFixture {
        fn open_stores(root: &Path) -> (SqliteStore, SqliteStore) {
            let hub_store =
                loopflow_execution::store::opening::open_ephemeral(&root.join("hub/loopflow.db"))
                    .unwrap();
            let clone_store =
                loopflow_execution::store::opening::open_ephemeral(&root.join("clone/loopflow.db"))
                    .unwrap();
            let hub_machine =
                loopflow_execution::store::machines::local_machine(&hub_store).unwrap();
            loopflow_execution::store::machines::add_machine(
                &clone_store,
                &hub_machine.id,
                "hub",
                "hub",
            )
            .unwrap();
            super::plan_hub::set_hub(&clone_store, Some(&hub_machine.id)).unwrap();
            (hub_store, clone_store)
        }

        fn hub_only() -> (Self, RepositoryId) {
            let root = tempfile::tempdir().unwrap();
            let hub_dir = root.path().join("hub-repo");
            let clone_dir = root.path().join("clone-repo");
            std::fs::create_dir_all(&hub_dir).unwrap();
            std::fs::create_dir_all(&clone_dir).unwrap();
            git(&hub_dir, &["init", "-q"]);
            git(&clone_dir, &["init", "-q"]);
            let hub_repo = canonical_path(&hub_dir);
            let clone_repo = canonical_path(&clone_dir);
            let (hub_store, clone_store) = Self::open_stores(root.path());

            let hub_repo_id =
                loopflow_execution::repository::location::ensure_repository(&hub_store, &hub_repo)
                    .unwrap();
            let project =
                loopflow_execution::test_support::seed_wave_project(&hub_store, &hub_repo, "plan")
                    .unwrap();
            hub_store
                .create_task(&NewTask {
                    parent_task_id: None,
                    repository_id: hub_repo_id.clone(),
                    id: loopflow_model::durable::TaskId::new(),
                    project_id: Some(project.id),
                    title: "from hub".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();

            let registration = clone_store.repository_registration(&clone_repo).unwrap();
            assert!(clone_store
                .register_repository(&clone_repo, &registration, &hub_repo_id, true)
                .unwrap());

            (
                Self {
                    _root: root,
                    hub_store,
                    clone_store,
                    clone_repo,
                },
                hub_repo_id,
            )
        }
    }

    struct TestHub<'a>(&'a SqliteStore);

    impl PlanCarrierClient for TestHub<'_> {
        fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse> {
            apply_here(self.0, &request)
        }

        fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse> {
            changes_here(self.0, &request)
        }
    }

    #[test]
    fn the_first_exchange_reads_the_hub() {
        let (fixture, _) = HubFixture::hub_only();
        exchange_with(
            &fixture.clone_store,
            &fixture.clone_repo,
            &super::plan_hub::hub(&fixture.clone_store).unwrap().unwrap(),
            TestHub(&fixture.hub_store),
        )
        .unwrap();
        let page = fixture
            .clone_store
            .plan_records_since(&fixture.clone_repo, 0, usize::MAX)
            .unwrap();
        assert!(page.records.iter().any(|record| record.fields.contains(
            &loopflow_model::plan::WorkValue::TaskTitle(Some("from hub".into()))
        )));
    }

    #[test]
    fn mismatch_names_the_machine_to_upgrade_before_looking_up_the_repository() {
        let (fixture, _) = HubFixture::hub_only();
        for (client, action) in [
            (PLAN_PROTOCOL_VERSION + 1, "upgrade the hub"),
            (PLAN_PROTOCOL_VERSION - 1, "upgrade this Machine"),
        ] {
            let repository = RepositoryId::new();
            let apply = apply_here(
                &fixture.hub_store,
                &PlanApplyRequest {
                    protocol_version: client,
                    repository: repository.clone(),
                    records: vec![],
                },
            )
            .unwrap_err();
            let changes = changes_here(
                &fixture.hub_store,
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
