//! Selected planning identity, separate from a machine's local repository path.
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::{StoreError, StoreResult};
use loopflow_model::durable::{MachineId, RepositoryId, RepositoryIdentity};
use loopflow_model::id::WorkId;
use loopflow_model::plan::PlanField;

use super::SqliteStore;

/// The plan can carry a clone URL before this Machine has a registration.
#[derive(Debug)]
pub struct RepositoryCheckoutRecord {
    pub path: Option<String>,
    pub removed: bool,
    pub remote_url: Option<String>,
}

/// Saved execution destination; configuration explains an unclaimed destination above SQL.
#[derive(Debug)]
pub struct SavedTaskRoute {
    pub checkout: Option<String>,
    pub repository_id: RepositoryId,
    pub machine_id: loopflow_model::durable::MachineId,
    pub claimed: bool,
}

/// Saved inputs used to discover a repository outside the connection lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryRegistration {
    pub machine: loopflow_model::durable::MachineId,
    pub selected: Option<RepositoryId>,
    /// The selected identity needs a write even when its ID is unchanged.
    removed: bool,
    pub identities: Vec<RepositoryId>,
    pub checkouts: Vec<(String, String)>,
}

fn refusing_store<'a>(conn: &'a Connection, repo: &Path) -> Option<&'a str> {
    let database = conn.path().filter(|path| !path.is_empty())?;
    let roots = crate::address::TemporaryRoots::new(|path| path.canonicalize().ok());
    (roots.contains_resolving_links(repo) && !roots.contains_resolving_links(Path::new(database)))
        .then_some(database)
}

pub(super) fn registration_in(
    conn: &Connection,
    repo: &str,
) -> StoreResult<RepositoryRegistration> {
    if let Some(database) = refusing_store(conn, Path::new(repo)) {
        return Err(StoreError::InvalidData(format!(
            "refusing to register temporary checkout {repo} in persistent store {database}. Move the checkout out of temporary storage or point LF_HOME at a temporary directory"
        )));
    }
    let mut plans = conn.prepare_cached(
        "SELECT id,selected,removed_at IS NOT NULL FROM repository_plans WHERE repo=?1 ORDER BY id",
    )?;
    let mut rows = plans.query([repo])?;
    let mut identities = Vec::new();
    let mut selected = None;
    let mut removed = false;
    while let Some(row) = rows.next()? {
        let id: RepositoryId = row.get(0)?;
        if row.get(1)? {
            selected = Some(id.clone());
            removed = row.get(2)?;
        }
        identities.push(id);
    }
    // Start from the bounded repository aliases even when measured history
    // makes the planner prefer scanning Tasks or checkouts.
    let mut checkouts = conn.prepare_cached(
        "SELECT c.path,c.branch FROM repository_plans w
         CROSS JOIN workspaces c ON c.repo_id=w.id
         WHERE w.repo=?1 AND c.ended_at IS NULL AND c.path<>?1",
    )?;
    let mut checkouts = checkouts
        .query_map([repo], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    checkouts.sort_unstable();
    Ok(RepositoryRegistration {
        machine: super::task_ownership::local_machine_in(conn)?,
        selected,
        removed,
        identities,
        checkouts,
    })
}

pub(super) fn register_in(
    conn: &Connection,
    repo: &str,
    inputs: &RepositoryRegistration,
    id: &RepositoryId,
    bind: bool,
) -> StoreResult<bool> {
    if registration_in(conn, repo)? != *inputs {
        return Ok(false);
    }
    let bound: Option<String> = conn
        .query_row(
            "SELECT repo FROM repository_plans WHERE id=?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if bound.as_deref().is_some_and(|other| other != repo) {
        return Err(StoreError::InvalidData(format!(
                "repository identity {id} already locates {}; cannot associate another local checkout {repo}",
                bound.expect("conflicting path is present")
            )));
    }
    if bind
        && conn.execute(
            "UPDATE repository_plans SET selected=0 WHERE repo=?1 AND selected=1 AND id!=?2",
            params![repo, id.as_str()],
        )? != 0
        && super::plan_carriers::has_carrier(conn, repo)?
    {
        super::plan_carriers::require_plan_epoch(conn)?;
        super::plan_carriers::reset_carrier_in(conn, repo, None)?;
    }
    conn.execute(
        "INSERT INTO repository_plans(repo,id,selected) VALUES(?1,?2,1)
             ON CONFLICT(id) DO UPDATE SET selected=1,removed_at=NULL
             WHERE selected=0 OR removed_at IS NOT NULL",
        params![repo, id.as_str()],
    )?;
    Ok(true)
}

/// Checkout reads include retained plans. Like repo_paths, removal from the
/// active fleet does not erase a checkout's recorded location.
pub(super) const CHECKOUT_PLANS: &str = "SELECT id FROM repository_plans WHERE repo=?1";

/// Drive the join from the few locators even with statistics favoring a Task scan.
pub(super) fn checkout_tasks() -> String {
    format!("({CHECKOUT_PLANS}) plan CROSS JOIN tasks t ON t.repository_id=plan.id")
}

pub(super) fn repository_ids_in(
    conn: &Connection,
    repo: &str,
) -> StoreResult<Vec<(RepositoryId, bool)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id,selected FROM repository_plans WHERE repo=?1 ORDER BY selected DESC,id",
    )?;
    let rows = stmt.query_map([repo], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn repository_id_in(conn: &Connection, repo: &str) -> StoreResult<Option<RepositoryId>> {
    // Git checkout discovery reads this before an upgrade can create the repo_paths view.
    Ok(conn
        .query_row(
            "SELECT id FROM repository_plans WHERE repo=?1 AND selected=1",
            [repo],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn repository_paths_in(conn: &Connection) -> StoreResult<Vec<PathBuf>> {
    let mut query = conn.prepare_cached("SELECT path FROM repo_paths")?;
    let paths = query
        .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(paths)
}

/// Routing and transactional preparation use the same sharing boundary.
/// Shared mutation routes are planning evidence, never an execution reservation.
impl SqliteStore {
    pub fn refuses_temporary_checkout(&self, repo: &Path) -> bool {
        let conn = self.conn.lock().expect("store mutex poisoned");
        refusing_store(&conn, repo).is_some()
    }

    /// Forget a missing path on this Machine while retaining every ID for recovery.
    /// Returns false only when the path has no registration.
    pub fn remove_registration(&self, repo: &str) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE repository_plans SET removed_at=unixepoch() WHERE repo=?1 AND removed_at IS NULL",
            [repo],
        )?;
        let found = changed > 0
            || tx
                .prepare_cached("SELECT 1 FROM repository_plans WHERE repo=?1")?
                .exists([repo])?;
        tx.commit()?;
        Ok(found)
    }

    /// Move current addresses together. Captures and provider history retain
    /// the paths at which they were recorded.
    pub fn relocate_repository(&self, id: &RepositoryId, destination: &str) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // Reconciliation of an unchanged checkout should only read.
        if conn
            .prepare_cached(
                "SELECT 1 FROM repository_plans WHERE id=?1 AND repo=?2 AND removed_at IS NULL",
            )?
            .exists(params![id.as_str(), destination])?
        {
            return Ok(());
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Planning routes reference destination addresses. Move both sides
        // before checking the retained relationship at commit.
        tx.pragma_update(None, "defer_foreign_keys", true)?;
        let source: String = tx.query_row(
            "SELECT repo FROM repository_plans WHERE id=?1",
            [id.as_str()],
            |row| row.get(0),
        )?;
        if source != destination && repository_id_in(&tx, destination)?.is_some() {
            return Err(StoreError::InvalidData(format!(
                "{destination} already retains another repository; no Work was moved"
            )));
        }
        tx.execute(
            "UPDATE repository_plans SET repo=?2,removed_at=NULL WHERE repo=?1",
            params![source, destination],
        )?;
        if source == destination {
            tx.commit()?;
            return Ok(());
        }
        for table in [
            "waves",
            "agent_sessions",
            "tracker_projects",
            "tracker_items",
            "work_memories",
            "plan_changes",
            "plan_carriers",
            "plan_unsent",
        ] {
            tx.execute(
                &format!("UPDATE {table} SET repo=?2 WHERE repo=?1"),
                params![source, destination],
            )?;
        }
        // Only descendants moved with the directory. Sibling worktrees keep
        // their actual paths, even when their names retain the old prefix.
        tx.execute(
            "UPDATE agent_sessions SET cwd=?2 || substr(cwd,length(?1)+1)
             WHERE repo=?2 AND (cwd=?1 OR instr(cwd,?1||'/')=1)",
            params![source, destination],
        )?;
        super::workspaces::relocate_workspaces(&tx, &source, destination)?;
        tx.commit()?;
        Ok(())
    }

    /// Read execution only on its owning Machine. Foreign cached placements do
    /// not become another authority; peers must read that Machine themselves.
    pub fn observe_task_location(
        &self,
        repository: &RepositoryId,
        task: &WorkId,
        request: &str,
    ) -> StoreResult<crate::execution::TaskLocationObservation> {
        use crate::execution::{TaskLocation, TaskLocationObservation};
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // One snapshot that only reads: a savepoint, not the write lock.
        let tx = conn.savepoint()?;
        let machine = super::durable::map_local_machine(&tx)?.id;
        let location = (|| -> StoreResult<TaskLocation> {
            let repo: String = tx.query_row(
                "SELECT repo FROM repository_plans WHERE id=?1",
                [repository.as_str()],
                |row| row.get(0),
            )?;
            let id = super::children::resolve_task_id_in(
                &tx,
                task.as_str(),
                Some(std::slice::from_ref(&repo)),
                None,
            )?
            .ok_or(StoreError::NotFound)?;
            let checkout: Option<String> = tx
                .query_row(
                    "SELECT path FROM workspaces WHERE work_id=?1 AND ended_at IS NULL",
                    [id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            if checkout.is_none() {
                return Ok(if super::task_ownership::owned_in(&tx, &id)? {
                    TaskLocation::Unavailable {
                        reason: "not checked out on this Machine; read its owner".into(),
                    }
                } else {
                    TaskLocation::Unrecorded
                });
            }
            Ok(TaskLocation::Recorded {
                task_id: id,
                checkout,
            })
        })()
        .unwrap_or_else(|error| TaskLocation::Unavailable {
            reason: error.to_string(),
        });
        Ok(TaskLocationObservation {
            request: request.into(),
            repository_id: repository.clone(),
            task_id: task.clone(),
            machine_id: machine,
            observed_at: time::OffsetDateTime::now_utc().unix_timestamp(),
            location,
        })
    }

    pub fn task_execution_route_prepared(
        &self,
        task: &WorkId,
        me: &super::task_ownership::OwnershipFacts,
        hub: Option<&MachineId>,
    ) -> StoreResult<Option<SavedTaskRoute>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        if !me.matches_task_in(&tx, task)? {
            return Ok(None);
        }
        let (repo, checkout): (String, Option<String>) = tx.query_row(
            "SELECT w.repo,c.path
             FROM tasks t JOIN repository_plans w ON w.id=t.repository_id
             LEFT JOIN workspaces c ON c.work_id=t.id AND c.repo_id=t.repository_id AND c.ended_at IS NULL WHERE t.id=?1",
            [task.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let repository_id = repository_id_in(&tx, &repo)?.ok_or_else(|| {
            StoreError::InvalidData(format!("repository {repo} has no selected plan identity"))
        })?;
        let (machine_id, claimed) = super::task_ownership::route_in(&tx, task, me, hub)?;
        Ok(Some(SavedTaskRoute {
            checkout,
            repository_id,
            machine_id,
            claimed,
        }))
    }

    pub fn repository_registration(&self, repo: &str) -> StoreResult<RepositoryRegistration> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        registration_in(&snapshot, repo)
    }

    /// Recheck saved acquisition inputs and select the supplied identity atomically.
    pub fn register_repository(
        &self,
        repo: &str,
        inputs: &RepositoryRegistration,
        id: &RepositoryId,
        bind: bool,
        remote: Option<&str>,
    ) -> StoreResult<bool> {
        // Git can express a local path or carry credentials. Neither belongs in Work.
        let remote = remote
            .map(|url| PlanField::RemoteUrl(Some(url.to_owned())))
            .filter(|field| super::work_records::validate(field).is_ok());
        let needs_remote = |conn: &Connection| -> StoreResult<bool> {
            Ok(remote.is_some()
                && conn
                    .prepare_cached("SELECT 1 FROM tasks WHERE id=?1 AND remote_url IS NULL")?
                    .exists([id.as_str()])?)
        };
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        if !inputs.removed && inputs.selected.as_ref() == Some(id) {
            let snapshot = conn.savepoint()?;
            if !needs_remote(&snapshot)? {
                return Ok(registration_in(&snapshot, repo)? == *inputs);
            }
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !register_in(&tx, repo, inputs, id, bind)? {
            return Ok(false);
        }
        if let Some(remote) = remote.as_ref().filter(|_| !bind) {
            if needs_remote(&tx)? {
                super::work_records::apply_work(
                    &tx,
                    repo,
                    &WorkId::from(id),
                    std::slice::from_ref(remote),
                    super::planning_write::WriteOrigin::Local,
                )?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn repository_id(&self, repo: &str) -> StoreResult<Option<RepositoryId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        repository_id_in(&conn, repo)
    }

    /// None when this plan isn't registered at this checkout.
    pub fn plan_selected_at(&self, repo: &str, id: &RepositoryId) -> StoreResult<Option<bool>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT selected FROM repository_plans WHERE id=?1 AND repo=?2",
            params![id, repo],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Let `id`, the name another Machine gives this repository, find the
    /// checkout at `repo` too. The selected identity and every saved row stay.
    /// `false` when `id` already names another checkout on this Machine.
    pub fn locate_repository(&self, repo: &str, id: &RepositoryId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO repository_plans(repo,id,selected) VALUES(?1,?2,0)
             ON CONFLICT(id) DO NOTHING",
            params![repo, id.as_str()],
        )?;
        let located: String = conn.query_row(
            "SELECT repo FROM repository_plans WHERE id=?1",
            [id.as_str()],
            |row| row.get(0),
        )?;
        Ok(located == repo)
    }

    pub fn repository_identity(&self, repo: &str) -> StoreResult<Option<RepositoryIdentity>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // A single statement prevents a concurrent bind from mixing generations.
        let plans = repository_ids_in(&conn, repo)?;
        let Some((id, true)) = plans.first() else {
            return Ok(None);
        };
        let id = id.clone();
        let mut locators: Vec<_> = plans.into_iter().map(|(id, _)| id).collect();
        locators.sort_unstable();
        Ok(Some(RepositoryIdentity { id, locators }))
    }

    pub fn active_repository_paths(&self) -> StoreResult<Vec<PathBuf>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(
            "SELECT repo FROM repository_plans WHERE selected=1 AND removed_at IS NULL ORDER BY repo",
        )?;
        let paths = query.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
        Ok(paths.collect::<rusqlite::Result<_>>()?)
    }

    pub fn repository_paths(&self) -> StoreResult<Vec<PathBuf>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        repository_paths_in(&conn)
    }

    /// Bound repositories and whether they have any unsent fields. A bound
    /// checkout also polls while empty so it can receive its first Work.
    pub fn plan_sync_repositories(&self) -> StoreResult<BTreeMap<String, bool>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        super::plan_carriers::require_plan_epoch(&snapshot)?;
        let mut query = snapshot.prepare_cached(
            "SELECT r.repo, EXISTS(SELECT 1 FROM plan_unsent u WHERE u.repo=r.repo)
             FROM repository_plans r WHERE r.selected=1",
        )?;
        let repos = query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(repos)
    }

    pub fn repository_checkout_record(
        &self,
        id: &RepositoryId,
    ) -> StoreResult<RepositoryCheckoutRecord> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT r.repo, r.removed_at IS NOT NULL, t.remote_url
             FROM (SELECT ?1 AS id) key
             LEFT JOIN repository_plans r ON r.id=key.id
             LEFT JOIN tasks t ON t.id=key.id",
            [id.as_str()],
            |row| {
                Ok(RepositoryCheckoutRecord {
                    path: row.get(0)?,
                    removed: row.get(1)?,
                    remote_url: row.get(2)?,
                })
            },
        )
        .map_err(Into::into)
    }

    pub fn repository_path(&self, id: &RepositoryId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT repo FROM repository_plans WHERE id=?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// This Machine's path for the repository a Task or Wave belongs to.
    pub fn work_repository_path(
        &self,
        task: Option<&WorkId>,
        wave: Option<&loopflow_model::id::WaveId>,
    ) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT coalesce(
                (SELECT r.repo FROM tasks t JOIN repository_plans r ON r.id=t.repository_id
                 WHERE t.id=?1),
                (SELECT repo FROM waves WHERE id=?2))",
            params![task.map(WorkId::as_str), wave.map(|wave| wave.as_str())],
            |row| row.get(0),
        )
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgetting_keeps_identities_and_invalidates_registration_once() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("db")).unwrap();
        let id = crate::test_fixture::repository(&store, "/app");
        let alias = RepositoryId::new();
        assert!(store.locate_repository("/app", &alias).unwrap());
        let inputs = store.repository_registration("/app").unwrap();
        let before = store.planning_revision().unwrap();
        assert!(!store.remove_registration("/unknown").unwrap());
        assert_eq!(store.planning_revision().unwrap(), before);
        assert!(store.remove_registration("/app").unwrap());
        let removed = store.planning_revision().unwrap();
        assert!(removed > before);
        assert!(store.remove_registration("/app").unwrap());
        assert_eq!(store.planning_revision().unwrap(), removed);
        assert_eq!(store.repository_id("/app").unwrap(), Some(id.clone()));
        assert_eq!(
            store.repository_path(&alias).unwrap().as_deref(),
            Some("/app")
        );
        let facts = store.repository_plan_facts().unwrap();
        assert_eq!(facts.len(), 2);
        assert!(facts.iter().all(|row| row.removed_at.is_some()));

        // A registration prepared before removal must reacquire its inputs.
        assert!(!store
            .register_repository("/app", &inputs, &id, false, None)
            .unwrap());
        let refreshed = store.repository_registration("/app").unwrap();
        assert!(store
            .register_repository("/app", &refreshed, &id, false, None)
            .unwrap());
        assert!(store.planning_revision().unwrap() > removed);
        assert_eq!(store.repository_registration("/app").unwrap(), inputs);
    }

    #[test]
    fn temporary_checkout_registration_rechecks_prepared_writes() {
        use crate::test_fixture::{build, key, observers, open};
        use crate::work::wave::Wave;
        use loopflow_model::id::WaveId;

        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let repo = repo.to_str().unwrap();
        let disposable = open(&temp.path().join("db")).unwrap();
        let conn = Connection::open_in_memory().unwrap();
        crate::migration_runner::apply_sqlite(&build(), &conn, &observers()).unwrap();
        let memory = SqliteStore::with_history(conn, key, None);
        let id = RepositoryId::new();
        let wave = Wave::new(WaveId::new(), "sample".into(), repo.into());
        for store in [&memory, &disposable] {
            let inputs = store.wave_bootstrap_inputs(repo, &[]).unwrap();
            assert!(store
                .register_repository(repo, &inputs.repository, &id, false, None)
                .unwrap());
            let saved = store.repository_registration(repo).unwrap();
            assert!(store
                .upsert_wave_prepared(&wave, Some((&saved, &id)))
                .unwrap());
        }

        let Some(home) = crate::test_fixture::persistent_home() else {
            return;
        };
        let store = open(&home.path().join("db")).unwrap();
        let link = home.path().join("link");
        std::os::unix::fs::symlink(temp.path(), &link).unwrap();
        assert!(store.refuses_temporary_checkout(&link.join("missing")));
        let inputs = store.wave_bootstrap_inputs("/normal", &[]).unwrap();
        let registration = Some((&inputs.repository, &id));
        for result in [
            store.register_repository(repo, &inputs.repository, &id, false, None),
            store.upsert_wave_prepared(&wave, registration),
            store.commit_wave_bootstrap(repo, &inputs, registration, &[], &[], None),
        ] {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("temporary checkout"));
        }
        assert!(store.repository_paths().unwrap().is_empty());
    }

    #[test]
    fn relocation_rolls_back_and_moves_nested_checkouts() {
        use loopflow_model::durable::ProjectId;
        use loopflow_model::id::{WaveId, WorkId};
        use rusqlite::params;
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let id = crate::test_fixture::repository(&store, "/before");
        let wave = WaveId::new();
        let project = ProjectId::new();
        let task = WorkId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO waves(id,name,repo,created_at) VALUES(?1,'proof','/before',1)",
                [&wave],
            )
            .unwrap();
            conn.execute("INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES(?1,?2,'project',1)", params![project.as_str(),wave]).unwrap();
            conn.execute("INSERT INTO repository_plans(id,repo,selected) SELECT 'repo_'||lower(hex(randomblob(16))),w.repo,1 FROM waves w WHERE NOT EXISTS(SELECT 1 FROM repository_plans r WHERE r.repo=w.repo AND r.selected=1) GROUP BY w.repo", []).unwrap();
            conn.execute("INSERT INTO tasks(repository_id,id,project_id,external_issue_id,issue_identifier,created_at) VALUES((SELECT r.id FROM projects p JOIN waves w ON w.id=p.wave_id JOIN repository_plans r ON r.repo=w.repo AND r.selected=1 WHERE p.id=?2),?1,?2,'issue','PROOF-1',1)",params![task.as_str(),project.as_str()]).unwrap();
            conn.execute(
                "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,'/before/task',(SELECT repository_id FROM tasks WHERE id=?1))",
                [task.as_str()],
            )
            .unwrap();
            conn.execute_batch("CREATE TRIGGER interrupt_move BEFORE UPDATE OF path ON workspaces BEGIN SELECT RAISE(ABORT,'interrupted'); END;").unwrap();
        }
        assert!(store.remove_registration("/before").unwrap());
        assert!(store.relocate_repository(&id, "/after").is_err());
        assert!(store.repository_plan_facts().unwrap()[0]
            .removed_at
            .is_some());
        assert_eq!(
            store.repository_path(&id).unwrap().as_deref(),
            Some("/before")
        );
        assert_eq!(store.get_wave(&wave).unwrap().unwrap().repo(), "/before");
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER interrupt_move;")
            .unwrap();
        store.relocate_repository(&id, "/after").unwrap();
        assert!(store.repository_plan_facts().unwrap()[0]
            .removed_at
            .is_none());
        assert!(store.remove_registration("/after").unwrap());
        store.relocate_repository(&id, "/after").unwrap();
        assert!(store.repository_plan_facts().unwrap()[0]
            .removed_at
            .is_none());
        let restored = store.planning_revision().unwrap();
        store.relocate_repository(&id, "/after").unwrap();
        assert_eq!(store.planning_revision().unwrap(), restored);
        let conn = store.conn.lock().unwrap();
        let worktree: String = conn
            .query_row(
                "SELECT path FROM workspaces WHERE work_id=?1 AND ended_at IS NULL",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(worktree, "/after/task");
    }
}
