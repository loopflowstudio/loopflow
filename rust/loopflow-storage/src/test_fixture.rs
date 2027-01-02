//! Prepared storage inputs, independent of application acquisition.

use std::path::{Path, PathBuf};

use loopflow_model::durable::{ProjectId, RepositoryId};
use loopflow_model::id::{LfProcessId, TerminalId, WaveId, WorkId};
use rusqlite::OptionalExtension;

use super::migration_runner::{MigrationBuild, MigrationObservers};
use super::sqlite::scope_defaults::TaskScope;
use super::sqlite::task_ownership::{OwnershipFacts, Person};
use super::sqlite::tracker_actions::{unconfirmed_for_in, ActionKind, ActionOwner, TrackerAction};
use super::sqlite::SqliteStore;
use super::{ProcessIdentityEvidence, StoreResult};
use crate::planning::{LinearIssueId, LinearProjectId};
use crate::session::{LfSession, TitleSource};
use crate::steer::SteerAdapter;
use crate::work::project::Project;
use crate::work::task::{LinearWritebackState, NewTask, Task, TaskPr, TaskPrId};

pub const BREAKING_REWRITE: &str = "-- breaks: receipt kind changed
UPDATE creation_receipts SET kind='future.create' WHERE kind='work.create';";

pub const STEP6_CONTRACT: &str = "-- expand: retire_step6_remnants
-- exports: no retained rows in this fixture
DROP TABLE dashboard_arrangements;
DROP TABLE dashboards;
DROP TABLE task_orders;
DROP TABLE wave_lifecycle_operations;";

pub fn build() -> MigrationBuild<'static> {
    MigrationBuild {
        provenance: "development",
        source_identity: "storage-fixture".into(),
        source_revision: "storage-fixture",
        version: "storage-fixture",
    }
}

pub fn observers() -> MigrationObservers<'static> {
    MigrationObservers {
        export_contract: &|_, _| Ok(()),
        process_evidence: &|_, _| ProcessIdentityEvidence::Unknown,
    }
}

pub fn key() -> Result<[u8; 32], super::token_crypto::TokenCryptoError> {
    Ok([7; 32])
}

/// Exercise persistent-store policy even when Cargo builds under /tmp.
pub fn persistent_home() -> Option<tempfile::TempDir> {
    let roots = crate::address::TemporaryRoots::new(|path| path.canonicalize().ok());
    let binary = std::env::current_exe().unwrap();
    let target = binary.parent().unwrap().to_path_buf();
    let home = [Some(target), std::env::home_dir()]
        .into_iter()
        .flatten()
        .filter(|path| !roots.contains_resolving_links(path))
        .find_map(|path| tempfile::tempdir_in(path).ok());
    if home.is_none() {
        eprintln!("No writable directory outside temporary storage for persistent-store test");
    }
    home
}

pub fn open(path: &Path) -> StoreResult<SqliteStore> {
    SqliteStore::open_ephemeral_prepared(path, &build(), &observers(), key)
}

pub fn repository(store: &SqliteStore, path: &str) -> RepositoryId {
    let mut conn = store.conn.lock().unwrap();
    let snapshot = conn.savepoint().unwrap();
    if let Some(id) = snapshot
        .query_row(
            "SELECT id FROM repository_plans WHERE repo=?1 AND selected=1",
            [path],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
    {
        return id;
    }
    let id = RepositoryId::new();
    snapshot
        .execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,?2,1)",
            rusqlite::params![id.as_str(), path],
        )
        .unwrap();
    snapshot.commit().unwrap();
    id
}

/// Bind a fixture checkout to the same repository identity as its peer.
pub fn bind_repository(store: &SqliteStore, path: &str, id: &RepositoryId) {
    let conn = store.conn.lock().unwrap();
    conn.execute(
        "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,?2,1) ON CONFLICT(id) DO NOTHING",
        rusqlite::params![id.as_str(), path],
    )
    .unwrap();
}

/// Select a fresh plan, retaining the checkout's existing locators.
#[cfg(test)]
pub(crate) fn rebind_repository(store: &SqliteStore, path: &str) -> RepositoryId {
    let next = RepositoryId::new();
    let inputs = store.repository_registration(path).unwrap();
    assert!(store
        .register_repository(path, &inputs, &next, true, None)
        .unwrap());
    next
}

/// One exchange over the same outbox and cursor the SSH carrier uses.
pub fn exchange(local: &SqliteStore, local_repo: &str, hub: &SqliteStore, hub_repo: &str) {
    exchange_with_tracker(local, local_repo, hub, hub_repo, None)
}

pub fn exchange_with_tracker(
    local: &SqliteStore,
    local_repo: &str,
    hub: &SqliteStore,
    hub_repo: &str,
    tracker: Option<crate::planning_sync::TrackerKind>,
) {
    use crate::sqlite::plan_carriers::NotTaken;
    let scope = local.plan_scope(local_repo).unwrap().unwrap();
    let held = local.select_carrier(local_repo, &scope, "hub").unwrap();
    let pull = |since: Option<i64>| {
        let page = hub
            .plan_records_since(hub_repo, &scope, since.unwrap_or(0), usize::MAX)
            .unwrap();
        local
            .import_hub_records(
                local_repo,
                &scope,
                &page.records,
                page.seq,
                &Default::default(),
                &held.peer,
                tracker,
            )
            .unwrap()
    };
    let apply = |request: loopflow_model::plan::PlanApplyRequest| {
        let skipped = hub
            .receive_plan_upload(hub_repo, &request, &Default::default(), tracker)
            .unwrap();
        local
            .acknowledge_plan_upload(
                local_repo,
                &request.scope,
                &held.peer,
                request.sender_seq,
                &skipped,
            )
            .unwrap();
        skipped
    };
    let mut skipped = Vec::new();
    if !held.may_upload() {
        if let Some(request) = local
            .staged_plan_upload(local_repo, &scope, &held.peer)
            .unwrap()
        {
            skipped.extend(apply(request));
        }
        skipped.extend(pull(held.seen_seq));
        if !local
            .plan_sync_carrier(local_repo, &scope)
            .unwrap()
            .unwrap()
            .may_upload()
        {
            local
                .record_carrier_exchange(
                    local_repo,
                    &scope,
                    &held.peer,
                    Ok(NotTaken::of(&skipped).as_ref()),
                )
                .unwrap();
            return;
        }
    }
    if let Some((request, _)) = local
        .stage_plan_upload(local_repo, &scope, &held.peer, None, usize::MAX)
        .unwrap()
    {
        skipped.extend(apply(request));
    }
    let seen = local.plan_carrier(local_repo).unwrap().unwrap().seen_seq;
    skipped.extend(pull(seen));
    local
        .record_carrier_exchange(
            local_repo,
            &scope,
            &held.peer,
            Ok(NotTaken::of(&skipped).as_ref()),
        )
        .unwrap();
}

/// Deliver a page from a fresh sender through the hub's receipt path.
pub fn upload(
    store: &SqliteStore,
    repo: &str,
    records: Vec<loopflow_model::plan::PlanRecord>,
) -> StoreResult<Vec<loopflow_model::plan::NotTakenRecord>> {
    store.receive_plan_upload(
        repo,
        &loopflow_model::plan::PlanApplyRequest {
            protocol_version: loopflow_model::plan::PLAN_PROTOCOL_VERSION,
            scope: store.plan_scope(repo)?.ok_or(crate::StoreError::NotFound)?,
            sender_machine: loopflow_model::durable::MachineId::new(),
            sender_seq: 1,
            records,
        },
        &Default::default(),
        None,
    )
}

/// Register saved Wave facts without authored configuration or discovery.
pub fn wave(store: &SqliteStore, wave: &crate::work::wave::Wave) {
    repository(store, wave.repo());
    assert!(store.upsert_wave_prepared(wave, None).unwrap());
}

impl SqliteStore {
    pub fn pending_task_fields(&self, task: &WorkId) -> StoreResult<Vec<TrackerAction>> {
        self.pending_fields(&ActionOwner::Task(task.clone()))
    }

    pub fn pending_project_fields(&self, project: &ProjectId) -> StoreResult<Vec<TrackerAction>> {
        self.pending_fields(&ActionOwner::Project(self.project_work(project)))
    }

    pub fn project_work(&self, project: &ProjectId) -> WorkId {
        self.project(project)
            .unwrap()
            .unwrap()
            .wave_id
            .as_str()
            .parse()
            .unwrap()
    }

    fn pending_fields(&self, owner: &ActionOwner) -> StoreResult<Vec<TrackerAction>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(unconfirmed_for_in(&conn, owner)?
            .into_iter()
            .filter(|action| action.kind == ActionKind::Field)
            .collect())
    }

    pub fn seed_project(&self, wave: &WaveId) -> StoreResult<Project> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let id = crate::sqlite::children::wave_project_in(&tx, wave)?;
        let project = crate::sqlite::children::project_in(&tx, &id)?;
        tx.commit()?;
        Ok(project)
    }

    pub fn edit_project_fields(
        &self,
        project: &ProjectId,
        values: &[loopflow_model::plan::WorkValue],
    ) -> StoreResult<()> {
        edit(self, project.as_str(), values)
    }
}

pub fn set_assignee(store: &SqliteStore, task: &WorkId, assignee: Option<&str>) {
    edit(
        store,
        task.as_str(),
        &[loopflow_model::plan::WorkValue::TaskAssignee(
            assignee.map(str::to_owned),
        )],
    )
    .unwrap();
}

pub fn edit(
    store: &SqliteStore,
    target: &str,
    values: &[loopflow_model::plan::WorkValue],
) -> StoreResult<()> {
    let mut conn = store.conn.lock().expect("store mutex poisoned");
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    crate::sqlite::planning_write::local(
        &tx,
        &crate::work::edit::WorkEdit::for_target(target, values),
    )?;
    tx.commit()?;
    Ok(())
}

pub fn project(store: &SqliteStore, repo: &str, name: &str) -> Project {
    let wave = crate::work::wave::Wave::new(WaveId::new(), name.into(), repo.into());
    self::wave(store, &wave);
    store.seed_project(wave.id()).unwrap()
}

pub fn project_task(
    store: &SqliteStore,
    repository: &RepositoryId,
    project: &ProjectId,
    title: &str,
    parent_task_id: Option<WorkId>,
) -> WorkId {
    let id = WorkId::new();
    store
        .create_task(&NewTask {
            id: id.clone(),
            repository_id: repository.clone(),
            project_id: Some(project.clone()),
            parent_task_id,
            title: title.into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();
    id
}

pub fn ownership(store: &SqliteStore, scope: TaskScope) -> OwnershipFacts {
    let local: String = store
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT id FROM machines WHERE is_local=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    OwnershipFacts {
        person: Person {
            name: Some("Fixture".into()),
            key: Some("fixture@example.com".into()),
            id: scope.placement.person_id.clone(),
        },
        scope,
        planning_connected: false,
        declared_machines: std::collections::HashMap::new(),
        local_label: "fixture".into(),
        owning_machine: loopflow_model::durable::MachineId::from_raw(local),
    }
}

pub fn steer() -> (tempfile::TempDir, SqliteStore, SteerAdapter) {
    let home = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
    let adapter = start_steer_session(&store, "session");
    (home, store, adapter)
}

/// A provider thread belongs to one Session, so only the default fixture Session owns "native".
fn native_thread(session: &str) -> String {
    match session {
        "session" => "native".into(),
        other => format!("native-{other}"),
    }
}

/// Attach a fixture Session and select its native thread for tool callbacks.
pub fn start_steer_session(store: &SqliteStore, session: &str) -> SteerAdapter {
    store.test_session(session, &crate::session_record::new_artifact_key());
    attach_steer_session(store, session, &native_thread(session), 1)
}

/// Use the test process's real start time when a Machine server can reap agents.
pub fn attach_steer_session(
    store: &SqliteStore,
    session: &str,
    thread: &str,
    started_at: i64,
) -> SteerAdapter {
    let process = store.test_lf_process();
    let claim = store
        .attach_session(
            session,
            None,
            &process,
            None,
            &crate::sqlite::SessionCaller {
                agent: None,
                capture_key: None,
            },
        )
        .unwrap();
    store
        .record_agent_process_identity(session, &claim, std::process::id(), started_at)
        .unwrap();
    let adapter = store.reserve_steer_adapter(session, &claim).unwrap();
    store
        .with_provider_context(
            &adapter,
            thread,
            crate::steer::NativeBoundary::Select { source: "startup" },
            || Ok(()),
        )
        .unwrap();
    adapter
}

/// Session `session`'s current input was captured by a step of a Graph.
pub fn capture_as_graph_step(conn: &rusqlite::Connection, session: &str) {
    let [graph, step] = [LfProcessId::new(), LfProcessId::new()];
    conn.execute(
        "INSERT INTO run_attempts(lf_process_id,graph,compiled,task_id,started_at)
         SELECT ?1,'fixture','{}',task_id,1 FROM agent_sessions WHERE id=?2",
        rusqlite::params![graph, session],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at)
         VALUES((SELECT run_id FROM run_attempts WHERE lf_process_id=?1),?1,?2,0,'[]',1)",
        rusqlite::params![graph, step],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_inputs(session_id,receipt_key,observed_at,payload,lf_process_id)
         SELECT session_id,receipt_key||':step',observed_at,payload,?2 FROM session_inputs
         WHERE seq=(SELECT current_capture FROM agent_sessions WHERE id=?1)",
        rusqlite::params![session, step],
    )
    .unwrap();
    conn.execute(
        "UPDATE agent_sessions SET current_capture=last_insert_rowid() WHERE id=?1",
        [session],
    )
    .unwrap();
}

/// Host the fixture's Session in a held terminal.
pub fn hold(store: &SqliteStore) -> TerminalId {
    let terminal = TerminalId::new();
    store.create_terminal(&terminal, "build").unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET interactive=1,held_terminal_id=?1 WHERE id='session'",
            [&terminal],
        )
        .unwrap();
    terminal
}

pub fn native_steer() -> (tempfile::TempDir, SqliteStore, SteerAdapter, TerminalId) {
    let (home, store, adapter) = steer();
    let terminal = hold(&store);
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE agent_sessions SET agent_interactive=1 WHERE agent_process_id=?1",
            [&adapter.agent_process_id],
        )
        .unwrap();
    }
    (home, store, adapter, terminal)
}
pub fn unpublished_conversation(
    task_id: Option<WorkId>,
    wave_id: Option<WaveId>,
    created_at: i64,
) -> LfSession {
    LfSession {
        captured: None,
        id: uuid::Uuid::new_v4().to_string().into(),
        artifact_key: Some(crate::session_record::new_artifact_key()),
        caller_artifact_key: None,
        input_published: false,
        cwd: "/repo".into(),
        skill: None,
        provider: None,
        model: None,
        node: None,
        iterations: None,
        task_id,
        wave_id,
        graph_lf_process_id: None,
        bound_at: None,
        interactive: false,
        repo: None,
        title: "Investigation".into(),
        title_source: TitleSource::Generated,
        request: None,
        completed_at: None,
        created_at,
    }
}

pub fn task() -> (tempfile::TempDir, SqliteStore, Task, TaskPr) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loopflow.db");
    let store = crate::test_fixture::open(&path).expect("open a fresh store");
    let wave_id = WaveId::new();
    let project_id = ProjectId::for_wave(&wave_id);
    let task_id = WorkId::new();
    let now = time::OffsetDateTime::now_utc();
    wave(
        &store,
        &crate::work::wave::Wave::new(wave_id.clone(), "probe".into(), "/repo".into()),
    );
    let project = Project {
        id: project_id.clone(),

        summary: String::new(),
        status: loopflow_model::plan::ProjectStatus::Started,
        tracker_id: Some(LinearProjectId::new("999bdbdd-c045-41a6-8ffc-a97c4a40b0b3").unwrap()),
        slug: "probe".to_string(),
        name: "Probe".to_string(),
        description: "Probe Task execution".to_string(),
        tracker_synced_at: Some(now.unix_timestamp()),

        wave_id: wave_id.clone(),
        created_at: now,
        updated_at: now,
    };
    store.insert_project(&project).unwrap();
    let task = Task {
        parent_task_id: None,
        repository_id: crate::test_fixture::repository(&store, "/repo"),
        id: task_id.clone(),

        revision: 0,
        tracker_id: Some(LinearIssueId::new("task-uuid").unwrap()),
        identifier: "PROBE-1".to_string(),
        title: "Probe Task execution".to_string(),
        description: "Exercise the Task Graph store".to_string(),
        tracker_synced_at: Some(now.unix_timestamp()),

        tracker_writeback: LinearWritebackState::Current,
        wave_id: Some(wave_id),
        project_id: Some(project_id),
        worktree: Some(PathBuf::from("/repo.probe")),
        workspace_slug: "probe".to_string(),
        branch: "probe".to_string(),
        base_commit: "deadbeef".to_string(),
        parent_pr_id: None,
        created_at: now,
        updated_at: now,
        rank: 0,
        assignee: None,
        due_date: None,
        state: None,
        completed_at: None,
        observation: crate::work::task::Observation::NotRequired,
    };
    let pr = task_pr(task_id, now);
    (dir, store, task, pr)
}

pub(crate) fn task_pr(task_id: WorkId, now: time::OffsetDateTime) -> TaskPr {
    TaskPr {
        id: TaskPrId::new(),
        task_id,
        sequence: 1,
        slug: "probe".to_string(),
        branch: "probe".to_string(),
        base_commit: "deadbeef".to_string(),
        parent_pr_id: None,
        publication: None,
        merge_commit: None,
        abandoned_at: None,
        ci_observation: None,
        github_observation: None,
        linear_attachment_id: None,
        linear_comment_id: None,
        linear_link_error: None,
        created_at: now,
        updated_at: now,
    }
}

pub fn store_with_task() -> (tempfile::TempDir, SqliteStore, WorkId) {
    let (dir, store, task, pr) = task();
    let me = ownership(
        &store,
        store
            .new_task_scope(&task.repository_id, task.project_id.as_ref())
            .unwrap(),
    );
    store.seed_task(&task, &pr, Some(&me)).unwrap();
    (dir, store, task.id)
}

pub fn conversation(
    graph_lf_process_id: Option<String>,
    task_id: Option<WorkId>,
    wave_id: Option<WaveId>,
) -> crate::session::LfSession {
    crate::session::LfSession {
        captured: None,
        id: uuid::Uuid::new_v4().to_string().into(),
        artifact_key: Some(crate::session_record::new_artifact_key()),
        caller_artifact_key: None,
        input_published: false,
        cwd: "/repo".into(),
        skill: Some("implement".into()),
        provider: None,
        model: None,
        node: None,
        iterations: None,
        task_id,
        wave_id,
        graph_lf_process_id,
        bound_at: None,
        interactive: false,
        repo: None,
        title: "Implementation".into(),
        title_source: crate::session::TitleSource::Generated,
        request: None,
        completed_at: None,
        created_at: 100,
    }
}

pub fn unregistered_task(
    store: &SqliteStore,
    existing: &WorkId,
    checkout: PathBuf,
) -> (Task, TaskPr) {
    let mut task = store.task(existing).unwrap().unwrap();
    let mut pr = store.task_prs(existing).unwrap().remove(0);
    task.id = WorkId::new();
    task.tracker_id = Some(LinearIssueId::new("later-issue").unwrap());
    task.identifier = "PROBE-2".into();
    task.worktree = Some(checkout);
    task.workspace_slug = "later-checkout".into();
    pr.id = TaskPrId::new();
    pr.task_id = task.id.clone();
    pr.slug = task.workspace_slug.clone();
    task.branch = task.workspace_slug.clone();
    pr.branch = task.branch.clone();
    (task, pr)
}

pub fn unowned_task() -> (tempfile::TempDir, SqliteStore, WorkId) {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
    let repo = dir.path().canonicalize().unwrap();
    let task = store
        .create_task(&crate::work::task::NewTask {
            parent_task_id: None,
            id: WorkId::new(),
            repository_id: crate::test_fixture::repository(&store, repo.to_str().unwrap()),
            project_id: None,
            title: "Private Machines".into(),
            description: String::new(),
            due_date: None,
        })
        .unwrap();
    (dir, store, task.id)
}

pub fn process(store: &SqliteStore, number: u32, started_at: i64) -> LfProcessId {
    let id = LfProcessId::parse(&format!("00000000-0000-0000-0000-{number:012x}")).unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO processes(id,trace_id,started_at,command,repo,cwd)
         VALUES(?1,?2,?3,?4,'/repo','/missing-checkout')",
            rusqlite::params![
                id,
                loopflow_model::id::TraceId::new(),
                started_at,
                serde_json::to_string(&["lf", "inspect"]).unwrap()
            ],
        )
        .unwrap();
    id
}

pub fn record_captured_start(store: &SqliteStore, session: &str, turn: &str) {
    let attachment = store
        .session_attachment(session)
        .unwrap()
        .unwrap_or_else(|| {
            let process = loopflow_model::id::LfProcessId::new();
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO processes(id,trace_id,started_at) VALUES(?1,'fixture',1)",
                    [&process],
                )
                .unwrap();
            store
                .attach_session(
                    session,
                    None,
                    &process,
                    None,
                    &crate::sqlite::SessionCaller {
                        agent: None,
                        capture_key: None,
                    },
                )
                .unwrap()
        });
    let origin = store.session_turn_origin(session, &attachment).unwrap();
    store.record_session_turn_origin(&"thread".into(), turn, &origin);
}

pub fn retirement() -> (
    tempfile::TempDir,
    SqliteStore,
    WorkId,
    loopflow_model::id::TerminalId,
) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("loopflow.db");
    let store = crate::test_fixture::open(&path).unwrap();
    let repo = repository(&store, "/repo");
    let task = WorkId::new();
    let viewer = loopflow_model::id::TerminalId::new();
    store.create_terminal(&viewer, "build").unwrap();
    store.test_session("viewed", &crate::session_record::new_artifact_key());
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,issue_description,
                 created_at,updated_at,planning_state,planning_completed_at)
             VALUES(?1,?2,'PLAN-1','Plan','',1,1,'completed','done')",
            rusqlite::params![task.as_str(), repo.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workspaces(work_id,path,branch,slug,repo_id) VALUES(?1,'/repo.task','task','plan',(SELECT repository_id FROM tasks WHERE id=?1))",
            [task.as_str()],
        )
        .unwrap();
        conn.execute(
            "UPDATE agent_sessions SET cwd='/repo.task/src',task_id=?2,interactive=1,held_terminal_id=?1
             WHERE id='viewed'",
            rusqlite::params![viewer, task.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_retirements(task_id,completion,checkout,branch,phase,due_at)
             VALUES(?1,'done','/repo.task','task','waiting',100)",
            [task.as_str()],
        )
        .unwrap();
    }
    (home, store, task, viewer)
}

/// Open an upgrade fence without exposing transaction internals to application fixtures.
pub fn session_fence_file(database: &Path, locator: &str) -> StoreResult<std::fs::File> {
    crate::canonical_ids::session_fence_file(database, locator)
}

pub fn validate_persisted_json(conn: &rusqlite::Connection) -> StoreResult<()> {
    crate::migration_runner::validate_persisted_json(conn)
}

/// The released adoption migration creates the IDs, including a Project
/// known only through its chapter receipt.
pub fn seed_adoption_projects(conn: &rusqlite::Connection, repo: &str) {
    use crate::migration_runner::{apply_before_migration, apply_released_planning_fixture};
    apply_before_migration(&observers(), &build(), conn, "0.12.29.001_release");
    conn.execute(
        "INSERT INTO waves(id,name,repo,created_at) VALUES
            ('11111111-2222-4333-8444-555555555555','infra',?1,1),
            ('22222222-2222-4333-8444-555555555555','ops',?1,1)",
        [repo],
    )
    .unwrap();
    conn.execute_batch(r#"
            INSERT INTO pm_snapshots(wave_id,provider,initiative,synced_at,payload)
            SELECT id,'linear','initiative',3,'{"projects":[
                {"id":"first","slug":"first","name":"First","summary":"","description":"","workflow":"","initiative_ids":[],"team_ids":[],"krs":[],"metric_targets":[],"revision":"2026-10-10T12:00:00Z"},
                {"id":"second","slug":"second","name":"Second","summary":"","description":"","workflow":"","initiative_ids":[],"team_ids":[],"krs":[],"metric_targets":[],"revision":"2026-10-10T12:00:00Z"}
            ],"items":[]}' FROM waves WHERE name='infra';
            INSERT INTO wave_chapters(wave_id,chapter_id,project_id,current,receipt)
            SELECT id,'third','third',1,'{"created_at":2}' FROM waves WHERE name='ops';
        "#).unwrap();
    apply_released_planning_fixture(&observers(), &build(), conn);
    conn.execute_batch("INSERT INTO tasks(id,project_id,external_issue_id,issue_identifier,created_at,workspace_slug)
            SELECT 'task_33333333333333333333333333333333',id,'issue','OPS-1',4,'ops-1' FROM projects WHERE external_project_id='first';").unwrap();
}

pub fn graph_launch(id: &LfProcessId, name: &str) -> crate::graph_process::GraphLaunch {
    crate::graph_process::GraphLaunch {
        id: id.clone(),
        compiled: crate::graph::CompiledGraph {
            name: name.into(),
            steps: vec![],
        },
        started: crate::graph_process::ExecutionStart::reserved(1),
        repo: None,
        cwd: None,
        held_terminal: None,
    }
}

pub fn breakpoint_handoff(
    record: String,
    text: &str,
) -> crate::sqlite::task_work::BreakpointHandoff {
    crate::sqlite::task_work::BreakpointHandoff {
        record,
        before_command: format!("{text}\n"),
        after_command: String::new(),
    }
}

/// Simulate a breakpoint arrival, including during a pause that is still draining.
pub fn park_breakpoint(store: &SqliteStore, task: &WorkId, step: &str, text: &str) -> LfProcessId {
    let attempt = LfProcessId::new();
    store
        .conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE runs SET lf_process_id=?2,run_start=json_object('index',0)
         WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL",
            rusqlite::params![task.as_str(), attempt],
        )
        .unwrap();
    let record = serde_json::json!({"id": attempt, "cursor": {"index": 1}}).to_string();
    store
        .arrive_task_graph(task, &attempt, step, Some(breakpoint_handoff(record, text)))
        .unwrap();
    attempt
}
