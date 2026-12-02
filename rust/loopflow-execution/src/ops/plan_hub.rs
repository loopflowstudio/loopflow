//! The hub’s versioned plan operations and the spoke’s exchange over SSH.
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};

use crate::engine::{Error, ErrorCode};
use crate::machine::client::Connection;
use crate::machine::wire::{Secrets, Selection, Sender, ServerOperation};
use loopflow_model::durable::{Machine, RepositoryId};
use loopflow_model::plan::{
    NotTakenRecord, PlanApplyRequest, PlanApplyResponse, PlanChangesRequest, PlanChangesResponse,
    PLAN_PROTOCOL_VERSION,
};
use loopflow_storage::sqlite::plan_carriers::{NotTaken, PlanCarrier};
use loopflow_storage::sqlite::SqliteStore;

/// About half a control message, so one request or answer never needs a
/// ticketed connection.
const BUDGET: usize = crate::machine::wire::MAX_MESSAGE / 2;

/// The Machine this one exchanges its plan with; `None` on a Machine with no
/// hub or that is its own hub.
pub fn hub(store: &SqliteStore) -> Result<Option<Machine>> {
    let config = crate::config::placement::global_settings_at(&store.home_dir()?)?;
    let Some(id) = config.hub else {
        return Ok(None);
    };
    if crate::store::machines::local_machine(store)?.id == id {
        return Ok(None);
    }
    crate::store::machines::machine_by_id(store, &id)?
        .map(Some)
        .ok_or_else(|| anyhow!("hub {id} is not an added Machine; run `lf machine add` for it, or `lf machine hub --clear`"))
}

/// `lf machine hub <machine>` and `--clear` (`None`). The plan stays on this
/// Machine either way.
pub fn set_hub(
    store: &SqliteStore,
    hub: Option<&loopflow_model::durable::MachineId>,
) -> Result<()> {
    crate::config::placement::write_global(
        &store.home_dir()?,
        &["hub"],
        hub.map(|id| id.as_str().into()),
    )?;
    if hub.is_none() {
        store.forget_carrier()?;
    }
    Ok(())
}

// ---- Another Machine's side ----

/// [`exchange`] for `repo`, when it has no Linear or Asana, for as long as
/// the hub takes: a move waits for its plan to be there.
pub async fn sync(store: &crate::store::Store, repo: &str) -> Result<()> {
    super::plan_carriers::on_thread(store, repo, |store, repo| exchange(store, repo, Why::Asked))
        .await
}

/// Why an exchange runs, which is how long it may take.
#[derive(Debug, Clone, Copy)]
pub(super) enum Why {
    /// Someone asked for the plan: as long as the hub takes.
    Asked,
    /// A read nobody asked for, over by then.
    Read(Instant),
    /// After a save, over by then. A repository with nothing unsent that has
    /// read the hub before asks it nothing.
    Save(Instant),
}

/// A transport for the plan protocol. The exchange owns the local cursor and outbox.
pub trait PlanCarrierClient {
    fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse>;
    fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse>;
}

#[derive(Debug)]
pub struct SshPlanCarrier {
    connection: Connection,
    until: Option<Instant>,
}

impl PlanCarrierClient for SshPlanCarrier {
    fn apply(&mut self, request: PlanApplyRequest) -> Result<PlanApplyResponse> {
        self.request(ServerOperation::PlanApply(request))
    }

    fn changes(&mut self, request: PlanChangesRequest) -> Result<PlanChangesResponse> {
        self.request(ServerOperation::PlanChanges(request))
    }
}

impl SshPlanCarrier {
    pub fn open(
        store: &SqliteStore,
        repo: &str,
        hub: &Machine,
        repository: &RepositoryId,
        until: Option<Instant>,
    ) -> Result<Self> {
        let connection = open(store, repo, hub, repository, until)?;
        if connection.welcome().server_revision < 12 {
            return Err(Error::new(
                ErrorCode::Incompatible,
                "the hub predates the versioned plan protocol; upgrade the hub",
            )
            .into());
        }
        Ok(Self { connection, until })
    }

    fn request<T: serde::de::DeserializeOwned>(&mut self, operation: ServerOperation) -> Result<T> {
        let answer = self.connection.request_until(operation, self.until)?.result;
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

pub(super) fn exchange(store: &SqliteStore, repo: &str, why: Why) -> Result<()> {
    exchange_with(store, repo, why, |hub, repository, until| {
        SshPlanCarrier::open(store, repo, hub, repository, until)
    })
}

fn exchange_with<C: PlanCarrierClient>(
    store: &SqliteStore,
    repo: &str,
    why: Why,
    connect: impl FnOnce(&Machine, &RepositoryId, Option<Instant>) -> Result<C>,
) -> Result<()> {
    let Some(hub) = hub(store)? else {
        return Ok(());
    };
    let Some(repository) = store.repository_id(repo)? else {
        return Ok(());
    };
    let until = match why {
        Why::Asked => None,
        Why::Read(until) | Why::Save(until) => Some(until),
    };
    let _turn = super::plan_carriers::lock(store, "plan-hub", &repository, until)?;
    let held =
        store.select_scoped_carrier(repo, hub.id.as_str(), super::plan_carriers::scope(repo))?;
    if matches!(why, Why::Save(_))
        && held.has_read()
        && store.plan_unsent(repo, held.scope, 0)?.count == 0
    {
        return Ok(());
    }
    let result = (|| {
        let mut client = connect(&hub, &repository, until)?;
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
        &crate::store::ownership::machine_names(store)?,
        held.scope,
    )?)
}

fn open(
    store: &SqliteStore,
    repo: &str,
    hub: &Machine,
    repository: &RepositoryId,
    until: Option<Instant>,
) -> Result<Connection> {
    let local = crate::store::machines::local_machine(store)?;
    let sender = Sender {
        repository: repository.clone(),
        selection: Selection {
            profile: crate::config::remote::outgoing(Some(Path::new(repo)), local.id.as_str())?,
            participant: None,
            agent: None,
            settings: None,
            source: None,
        },
        secrets: Secrets::default(),
    };
    Connection::open_on(hub, sender, until)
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
pub fn apply_here(store: &SqliteStore, request: &PlanApplyRequest) -> Result<PlanApplyResponse> {
    require_version(PLAN_PROTOCOL_VERSION, request.protocol_version)?;
    let repo = checkout(store, &request.repository)?;
    let not_taken = store.apply_scoped_plan_records(
        &repo,
        &request.records,
        None,
        &crate::store::ownership::machine_names(store)?,
        super::plan_carriers::scope(&repo),
    )?;
    Ok(PlanApplyResponse {
        protocol_version: PLAN_PROTOCOL_VERSION,
        not_taken,
    })
}

/// `plan.changes`: what changed here after the spoke's cursor.
pub fn changes_here(
    store: &SqliteStore,
    request: &PlanChangesRequest,
) -> Result<PlanChangesResponse> {
    require_version(PLAN_PROTOCOL_VERSION, request.protocol_version)?;
    let repo = checkout(store, &request.repository)?;
    let page = store.scoped_plan_records_since(
        &repo,
        request.since.unwrap_or(0),
        BUDGET,
        super::plan_carriers::scope(&repo),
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
    use super::{
        apply_here, changes_here, exchange_with, require_version, set_hub, PlanCarrierClient, Why,
    };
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
                crate::store::opening::open_ephemeral(&root.join("hub/loopflow.db")).unwrap();
            let clone_store =
                crate::store::opening::open_ephemeral(&root.join("clone/loopflow.db")).unwrap();
            let hub_machine = crate::store::machines::local_machine(&hub_store).unwrap();
            crate::store::machines::add_machine(&clone_store, &hub_machine.id, "hub", "hub")
                .unwrap();
            set_hub(&clone_store, Some(&hub_machine.id)).unwrap();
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
                crate::repository::location::ensure_repository(&hub_store, &hub_repo).unwrap();
            let project =
                crate::test_support::seed_wave_project(&hub_store, &hub_repo, "plan").unwrap();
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
            Why::Asked,
            |_, _, _| Ok(TestHub(&fixture.hub_store)),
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
                    error.downcast_ref::<crate::engine::Error>().unwrap().code,
                    crate::engine::ErrorCode::Incompatible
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
