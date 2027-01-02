//! Task routing and what a command or operation sent over SSH carries.
use crate::durable::{TaskExecutionRoute, TaskExecutionSource};
use crate::ops::task::remote::TaskSource;
use crate::store::ownership::task_execution_route;
use anyhow::{Context, Result};

use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::Task;
use loopflow_storage::StoreResult;
use std::path::Path;

pub fn resident_args(args: &[String], work: Option<&str>, task_id: Option<&WorkId>) -> Vec<String> {
    // Automatic Work routing carries the resolved plan, not a path on this Machine.
    let work_flag = work.map(|work| format!("--work={work}"));
    let mut result = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            result.push(arg.clone());
            result.extend(iter.cloned());
            break;
        }
        if let Some(task_id) = task_id.filter(|_| {
            (arg == "--work" && iter.as_slice().first().map(String::as_str) == work)
                || work_flag.as_ref() == Some(arg)
        }) {
            if arg == "--work" {
                iter.next();
            }
            result.push(format!("--work={task_id}"));
        } else {
            result.push(arg.clone());
        }
    }
    result
}

async fn find_task(store: &crate::store::Store, work: &WorkId) -> StoreResult<Option<Task>> {
    Ok(store
        .get_task(work)
        .await?
        .filter(|task| task.id.as_str() != task.repository_id.as_str()))
}

pub(crate) async fn require_task(store: &crate::store::Store, work: &WorkId) -> Result<Task> {
    find_task(store, work)
        .await?
        .with_context(|| format!("no Task {work} on this Machine"))
}

pub async fn task_source(work: &WorkId) -> Result<Option<TaskSource>> {
    let Some(store) = crate::store::open_existing_store().await? else {
        return Ok(None);
    };
    let Some(task) = find_task(&store, work).await? else {
        return Ok(None);
    };
    Ok(TaskSource::from_task(task)?)
}

/// The caller's repository by identity; `None` outside a repository or before
/// `lf repo`, when the destination runs in its home directory.
pub fn current_repository(
    directory: &std::path::Path,
) -> anyhow::Result<Option<loopflow_model::durable::RepositoryId>> {
    let Some(repo) = crate::repository::containing(directory)? else {
        return Ok(None);
    };
    let Some(store) = crate::store::read_existing_registry()? else {
        return Ok(None);
    };
    Ok(store.sqlite.repository_id(&repo.to_string())?)
}

impl crate::machine::wire::Selection {
    /// What this `lf` runs with in `directory`, for a request it sends to
    /// another Machine.
    pub fn capture(directory: &Path, source: Option<TaskSource>) -> Result<Self> {
        let origin = crate::runtime::block_on(crate::machine::connection::local_machine())?;
        Ok(Self {
            profile: crate::config::remote::outgoing(Some(directory), origin.id.as_str())?,
            participant: crate::config::participant_name_in(directory)?,
            agent: std::env::var(crate::config::AGENT_OVERRIDE_ENV).ok(),
            settings: std::env::var("LF_SETTINGS").ok(),
            source,
        })
    }

    /// Credit a checkpoint reply to this Machine without capturing launch settings.
    pub fn origin_only() -> Result<Self> {
        let store = read_registry()?.context("Machine registry is absent")?;
        let origin = store.saved_local_machine()?;
        Ok(Self {
            profile: crate::config::remote::Profile {
                origin: origin.id.to_string(),
                revision: 0,
                repository: None,
                global_path: Default::default(),
                global: Default::default(),
                repository_path: None,
                repository_values: Default::default(),
                definitions: Vec::new(),
            },
            participant: None,
            agent: None,
            settings: None,
            source: None,
        })
    }

    /// The environment a launch it starts here runs with, `secrets` included.
    pub fn environment(
        &self,
        secrets: &crate::machine::wire::Secrets,
    ) -> Result<Vec<(String, String)>> {
        use secrecy::ExposeSecret;
        let mut environment = vec![(
            crate::config::remote::PROFILE_ENV.into(),
            serde_json::to_string(&self.profile)?,
        )];
        let named = [
            (crate::config::USER_NAME_ENV, self.participant.clone()),
            (crate::config::AGENT_OVERRIDE_ENV, self.agent.clone()),
            ("LF_SETTINGS", self.settings.clone()),
            (
                crate::ops::task::TASK_SOURCE_ENV,
                self.source
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
            ),
        ];
        for (name, value) in named {
            if let Some(value) = value {
                environment.push((name.into(), value));
            }
        }
        for (name, value) in &secrets.0 {
            environment.push((name.clone(), value.expose_secret().clone()));
        }
        Ok(environment)
    }
}

/// The saved route when this Work runs on another Machine.
pub fn remote_task(work: &WorkId) -> Result<Option<TaskExecutionRoute>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    remote_task_in(&store, work)
}

fn remote_task_in(store: &SqliteStore, work: &WorkId) -> Result<Option<TaskExecutionRoute>> {
    let Some(route) = task_route_in(store, work)? else {
        return Ok(None);
    };
    Ok((route.machine_id != crate::store::machines::local_machine(store)?.id).then_some(route))
}

/// The saved route, including a Task owned here.
pub fn task_route(work: &WorkId) -> Result<Option<TaskExecutionRoute>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    task_route_in(&store, work)
}

fn task_route_in(store: &SqliteStore, work: &WorkId) -> Result<Option<TaskExecutionRoute>> {
    if !store.is_routable_task(work)? {
        return Ok(None);
    }
    Ok(Some(task_execution_route(store, work)?))
}

/// The other Machine that writes the Task's ownership: where it runs, unless
/// a move from here has not arrived, which leaves the next entry here. A sent
/// move's target is asked first: one that took the Task in, its answer lost,
/// writes it like any Task that runs there.
pub fn remote_ownership_writer(work: &WorkId) -> Result<Option<TaskExecutionRoute>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    remote_ownership_writer_in(&store, work)
}

fn remote_ownership_writer_in(
    store: &SqliteStore,
    work: &WorkId,
) -> Result<Option<TaskExecutionRoute>> {
    let Some(route) = remote_task_in(store, work)? else {
        return Ok(None);
    };
    Ok((!move_awaiting_arrival(store, work)?).then_some(route))
}

/// The Machine holding your claim elsewhere. A default for new Tasks
/// doesn't move cleanup off this Machine.
pub fn remote_holder(work: &WorkId) -> Result<Option<TaskExecutionRoute>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    remote_holder_in(&store, work)
}

pub fn remote_holder_in(store: &SqliteStore, work: &WorkId) -> Result<Option<TaskExecutionRoute>> {
    Ok(remote_ownership_writer_in(store, work)?
        .filter(|route| route.source == TaskExecutionSource::Owner))
}

/// While an outgoing move is waiting to arrive, writes still belong here.
pub fn move_awaiting_arrival(store: &SqliteStore, task: &WorkId) -> Result<bool> {
    let Some(moving) = store.task_move_in_flight(task)? else {
        return Ok(false);
    };
    let sent = matches!(
        moving.stage,
        loopflow_storage::sqlite::work_moves::MoveStage::Sent { .. }
    );
    Ok(!sent || !crate::ops::work_move::arrived_on(task, &moving)?)
}

pub fn resolve_task_id(
    store: &SqliteStore,
    selector: &str,
    repo: Option<&str>,
) -> Result<Option<WorkId>> {
    let task = crate::store::children::resolve_task_id(store, selector, repo)?;
    if let Some(repo) = repo.filter(|_| task.is_none()) {
        anyhow::ensure!(
            crate::store::children::resolve_task_id(store, selector, None)?.is_none(),
            "Task {selector} does not belong to selected repository {repo}"
        );
    }
    Ok(task)
}

pub fn read_registry() -> Result<Option<SqliteStore>> {
    Ok(crate::store::read_existing_registry()?.map(|store| store.sqlite))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_source_skips_missing_registry_and_repository_root() {
        let ledger = crate::journal::TestLedgerGuard::new();
        let db = ledger.home().join("loopflow.db");
        assert!(crate::runtime::block_on(task_source(&WorkId::new()))
            .unwrap()
            .is_none());
        assert!(!db.exists());

        let sqlite = crate::store::opening::open_ephemeral(&db).unwrap();
        let repo = crate::repository::location::ensure_repository(
            &sqlite,
            ledger.home().to_str().unwrap(),
        )
        .unwrap();
        let root = WorkId::from(&repo);
        let store = crate::store::Store { sqlite };
        assert!(crate::runtime::block_on(store.get_task(&root))
            .unwrap()
            .is_some());
        assert!(crate::runtime::block_on(require_task(&store, &root)).is_err());
        assert!(crate::runtime::block_on(task_source(&root))
            .unwrap()
            .is_none());
    }
}
