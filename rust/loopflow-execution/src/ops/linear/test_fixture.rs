use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::OptionalExtension;
use tempfile::TempDir;

use super::LinearTestContext;
use crate::store::{open_ephemeral_store, CredentialType, ProviderToken, StorageConfig, Store};
use crate::work::wave::Wave;
use loopflow_model::id::WaveId;
#[cfg(test)]
use loopflow_storage::work::task::Task;

#[cfg(test)]
pub(super) fn pending_save<T>(
    provider: &str,
    save: impl FnOnce() -> crate::ops::OpsResult<T>,
) -> (T, String) {
    use std::time::{Duration, Instant};

    let mut diagnostics = Vec::new();
    let start = Instant::now();
    let saved = crate::journal::request::diagnostics(&mut diagnostics, || Ok(save()?)).unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(6), "{elapsed:?}");
    let output = String::from_utf8(diagnostics).unwrap();
    assert_eq!(output.matches("Saved locally;").count(), 1, "{output}");
    assert!(
        output.contains(&format!("Saved locally; pending {provider} sync")),
        "{output}"
    );
    (saved, output)
}

#[derive(Debug)]
pub struct Fixture {
    pub directory: TempDir,
    pub database: PathBuf,
    pub store: Arc<Store>,
}

impl Fixture {
    #[cfg(test)]
    pub(super) fn assert_pending_wave_task(&self, repo: &Path, provider: &str) {
        use loopflow_storage::sqlite::tracker_actions::{ActionKind, ActionOwner, ActionPhase};

        let (saved, _) = pending_save(provider, || {
            crate::ops::task::task_create(
                repo,
                Some("billing"),
                Some("Hanging save".into()),
                None,
                Default::default(),
                None,
                None,
            )
        });
        assert!(saved.wave_id.is_some());
        assert!(saved.tracker_id.is_none());
        let actions = self
            .store
            .sqlite
            .tracker_actions_for(&ActionOwner::Task(saved.id))
            .unwrap();
        let creation = actions
            .iter()
            .find(|action| action.kind == ActionKind::Create)
            .unwrap();
        assert_eq!(creation.phase, ActionPhase::Sent);
        assert_eq!(creation.error.as_deref(), Some("request timed out"));
    }

    pub async fn new() -> Self {
        Self::open(tempfile::tempdir().unwrap()).await
    }

    #[cfg(test)]
    async fn upgraded() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let db = rusqlite::Connection::open(directory.path().join("loopflow.db")).unwrap();
        loopflow_storage::test_fixture::seed_adoption_projects(&db);
        let repo = directory.path().canonicalize().unwrap().join("repo");
        db.execute("UPDATE waves SET repo=?1", [repo.to_str().unwrap()])
            .unwrap();
        drop(db);
        Self::open(directory).await
    }

    async fn open(directory: TempDir) -> Self {
        let database = directory.path().join("loopflow.db");
        let store = Arc::new(
            open_ephemeral_store(&StorageConfig::sqlite(database.clone()))
                .await
                .unwrap(),
        );
        Self {
            directory,
            database,
            store,
        }
    }

    pub fn retained_task(
        &self,
        repo: &std::path::Path,
        selector: &str,
    ) -> crate::test_linear_input::IssueFixture {
        loopflow_test_support::retained_task_input(
            &self.database,
            &repo.to_string_lossy(),
            selector,
        )
    }

    pub fn wave_refresh_at(&self, wave: &Wave) -> Option<i64> {
        rusqlite::Connection::open(&self.database)
            .unwrap()
            .query_row(
                "SELECT synced_at FROM tracker_wave_sync WHERE wave_id=?1",
                [wave.id().as_str()],
                |r| r.get(0),
            )
            .optional()
            .unwrap()
    }

    pub fn context(&self, graphql_url: &str) -> LinearTestContext {
        LinearTestContext {
            path: self.database.clone(),
            store: self.store.clone(),
            graphql_url: graphql_url.into(),
        }
    }

    pub async fn seed(&self, expires_at: i64) -> ProviderToken {
        let token = token("A1", "R1", expires_at);
        self.store.upsert_provider_token(&token).await.unwrap();
        token
    }

    /// A connected repository whose Wave `product` links Linear Project
    /// `project-1`, the one the fixture servers answer with.
    pub(crate) async fn planning_repo(&self) -> (PathBuf, Wave) {
        let (repo, wave) = self.local_planning_repo().await;
        let project = serde_json::from_value(serde_json::json!({
            "id": "project-1", "revision": null, "slug": "project", "name": "Project",
            "summary": "", "status": "started", "team_ids": ["team-1"]
        }))
        .unwrap();
        loopflow_storage::sqlite::linear_events::link_wave_project_in(
            &self.store.sqlite,
            wave.id(),
            &project,
            0,
            loopflow_storage::planning_sync::TrackerKind::Linear,
        )
        .unwrap();
        (repo, wave)
    }

    pub(crate) async fn force_wave_inventory(&self, repo: &Path) -> crate::ops::OpsResult<()> {
        let wave = super::inventory_wave(&self.store, repo, "product").await?;
        super::refresh_work_inventory(
            &self.store,
            wave.repo(),
            wave.id().as_str().parse().unwrap(),
        )
        .await
    }

    pub(crate) fn unregistered_repo(&self) -> PathBuf {
        let repo = self.directory.path().join("repo");
        std::fs::create_dir_all(repo.join(".lf")).unwrap();
        // Local fixture history only; no installed Machine or remote is touched.
        for args in [
            vec!["init", "-q"],
            vec![
                "remote",
                "add",
                "origin",
                "https://github.com/loopflowstudio/fixture.git",
            ],
        ] {
            assert!(std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success());
        }
        std::fs::write(
            repo.join(".lf/config.yaml"),
            "planning:\n  provider: linear\n  team: team-1\n",
        )
        .unwrap();
        std::fs::canonicalize(repo).unwrap()
    }

    /// The same repository with Wave `product`'s Project linked to nothing yet.
    pub(crate) async fn local_planning_repo(&self) -> (PathBuf, Wave) {
        let repo = self.unregistered_repo();
        std::fs::create_dir_all(repo.join(".lf/wave/product")).unwrap();
        std::fs::write(repo.join(".lf/wave/product/GOAL.md"), "Keep working.\n").unwrap();
        let wave = Wave::new(
            WaveId::new(),
            "product".into(),
            repo.to_string_lossy().into_owned(),
        );
        self.store.create_wave(&wave).await.unwrap();
        crate::work::wave::bootstrap::ensure_wave(
            &self.store.sqlite,
            repo.to_str().unwrap(),
            "product",
        )
        .unwrap();
        (repo, wave)
    }
}

pub fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

#[cfg(test)]
pub(crate) fn commit_planning_repo(repo: &std::path::Path) {
    for args in [
        &["config", "user.email", "fixture@example.com"][..],
        &["config", "user.name", "Fixture Person"],
        &["add", ".lf"],
        &["commit", "-qm", "seed"],
    ] {
        crate::git::git_stdout(repo, args).unwrap();
    }
}

pub fn token(access: &str, refresh: &str, expires_at: i64) -> ProviderToken {
    ProviderToken {
        provider: "linear".into(),
        access_token: access.into(),
        refresh_token: Some(refresh.into()),
        oauth_client_id: Some("fixture-client".into()),
        expires_at: Some(expires_at),
        login: Some("fixture".into()),
        updated_at: now(),
        credential_type: CredentialType::OAuth,
    }
}

// Callers hold the shared test environment lock for this guard's lifetime.
pub struct PlanningEnvironment(Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>);

impl PlanningEnvironment {
    pub fn isolate() -> Self {
        let mut saved = vec![("PATH".into(), std::env::var_os("PATH"))];
        for (name, value) in
            std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
        {
            std::env::remove_var(&name);
            saved.push((name, Some(value)));
        }
        // Status reconciliation checks launch authority, but never launches lf.
        std::env::set_var("LF_BIN", std::env::current_exe().unwrap());
        Self(saved)
    }
}

impl Drop for PlanningEnvironment {
    fn drop(&mut self) {
        for (name, _) in
            std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("LF_"))
        {
            std::env::remove_var(name);
        }
        for (name, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

/// Refresh through the actual refresh path, then retain its input for replay.
pub(crate) async fn refresh_task_input(
    repo: &std::path::Path,
    selector: &str,
    refresh: super::LinearRefresh,
) -> crate::ops::OpsResult<crate::test_linear_input::IssueFixture> {
    let read = super::inspect_task_planning_async(repo, selector, refresh).await?;
    if read.issue_state.state != crate::store::PlanningState::Available {
        return Err(crate::ops::OpsError::Message(
            read.refresh_error.unwrap_or_else(|| {
                format!(
                    "Task {selector:?} planning is {:?}; run `lf work link sync {selector}`",
                    read.issue_state.state
                )
            }),
        ));
    }
    let store = super::planning_store().await?;
    let database = store.sqlite.home_dir().unwrap().join("loopflow.db");
    let scope = crate::repository::discover(repo).unwrap();
    Ok(loopflow_test_support::retained_task_input(
        &database,
        &scope.to_string(),
        selector,
    ))
}

#[cfg(test)]
impl Fixture {
    /// Exercise identical provider bodies without the high-level writer's unique marker.
    pub(super) fn save_retry(&self, task: &Task) -> String {
        use loopflow_model::comment::{TaskComment, TaskCommentAuthor};

        let id = uuid::Uuid::new_v4().to_string();
        self.store
            .sqlite
            .append_task_comment(
                &task.id,
                &TaskComment {
                    id: id.clone(),
                    body: "retry".into(),
                    author: TaskCommentAuthor::Person {
                        name: Some("Sam".into()),
                    },
                    created_at: Some("2026-10-01T00:00:00Z".into()),
                },
            )
            .unwrap();
        id
    }

    pub(super) fn comment_actions(
        &self,
        task: &Task,
    ) -> Vec<loopflow_storage::sqlite::tracker_actions::TrackerAction> {
        use loopflow_storage::sqlite::tracker_actions::{ActionKind, ActionOwner};

        self.store
            .sqlite
            .tracker_actions_for(&ActionOwner::Task(task.id.clone()))
            .unwrap()
            .into_iter()
            .filter(|action| action.kind == ActionKind::Comment)
            .collect()
    }

    pub(super) fn assert_thread(&self, task: &Task, ids: &[&str], pending: &[&str]) {
        let thread = self.store.task_comments(&task.id).unwrap();
        let mut saved = thread
            .comments
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>();
        let mut expected = ids.to_vec();
        saved.sort();
        expected.sort();
        assert_eq!(saved, expected);
        assert_eq!(thread.pending_sync, pending);
        let mut sources = self
            .store
            .sqlite
            .task_steers(&task.id)
            .unwrap()
            .into_iter()
            .map(|steer| steer.source)
            .filter(|source| source.starts_with("comment:"))
            .collect::<Vec<_>>();
        sources.sort();
        assert_eq!(
            sources,
            expected
                .iter()
                .map(|id| format!("comment:{id}"))
                .collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
pub(super) fn with_upgraded_store(test: impl FnOnce(&tokio::runtime::Runtime, &Fixture)) {
    let _lock = crate::journal::test_env_lock();
    let _restore = PlanningEnvironment::isolate();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let fixture = runtime.block_on(Fixture::upgraded());
    std::env::set_var("LF_HOME", fixture.directory.path());
    test(&runtime, &fixture);
}
