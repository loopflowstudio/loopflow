//! Task routing and what a command or operation sent over SSH carries.
use crate::durable::TaskExecutionRoute;
use crate::ops::task::remote::TaskSource;
use crate::store::ownership::{task_execution_route, task_pause_route, TaskRoute};
use anyhow::{Context, Result};
use loopflow_model::durable::TaskId;
use loopflow_storage::sqlite::SqliteStore;
use std::path::Path;

pub fn resident_args(
    args: &[String],
    task: Option<&String>,
    path_selected: bool,
    routed: bool,
    task_id: Option<&TaskId>,
) -> Vec<String> {
    // Automatic Work routing carries the resolved plan, not a path on this Machine.
    let task_flag = task.map(|task| format!("--task={task}"));
    let mut remove_repo = routed && path_selected;
    let mut result = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            result.push(arg.clone());
            result.extend(iter.cloned());
            break;
        }
        if remove_repo && arg == "--repo" {
            iter.next();
            remove_repo = false;
        } else if remove_repo && arg.starts_with("--repo=") {
            remove_repo = false;
        } else if let Some(task_id) = task_id.filter(|_| {
            (arg == "--task" && iter.as_slice().first() == task) || task_flag.as_ref() == Some(arg)
        }) {
            if arg == "--task" {
                iter.next();
            }
            result.push(format!("--task={task_id}"));
        } else {
            result.push(arg.clone());
        }
    }
    result
}

pub async fn resolve_task_source(selector: Option<&str>) -> Result<Option<TaskSource>> {
    let Some(selector) = selector else {
        return Ok(None);
    };
    let Some(store) = crate::store::open_existing_store().await? else {
        return Ok(None);
    };
    Ok(TaskSource::resolve(&store, selector).await?)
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

    /// A repository-scoped read needs neither a checkout nor launch settings.
    pub fn resident_read() -> Result<Self> {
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

/// The route of the Task `selector` names, when its Work lives on another
/// Machine. Reads records only.
pub fn remote_task(selector: &str, directory: Option<&Path>) -> Result<Option<TaskExecutionRoute>> {
    remote_task_via(selector, directory, task_execution_route)
}

pub fn remote_pause(
    selector: &str,
    directory: Option<&Path>,
) -> Result<Option<TaskExecutionRoute>> {
    remote_task_via(selector, directory, task_pause_route)
}

fn remote_task_via(
    selector: &str,
    directory: Option<&Path>,
    resolve: TaskRoute,
) -> Result<Option<TaskExecutionRoute>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    remote_task_in(&store, selector, directory, resolve)
}

fn remote_task_in(
    store: &SqliteStore,
    selector: &str,
    directory: Option<&Path>,
    resolve: TaskRoute,
) -> Result<Option<TaskExecutionRoute>> {
    let Some(task) = addressed_task(store, selector, directory)? else {
        return Ok(None);
    };
    let route = resolve(store, &task)?;
    Ok((route.machine_id != crate::store::machines::local_machine(store)?.id).then_some(route))
}

pub fn addressed_task(
    store: &SqliteStore,
    selector: &str,
    directory: Option<&Path>,
) -> Result<Option<TaskId>> {
    // Short IDs and tracker labels can name different Tasks in different
    // repositories. A client outside a repository can still address a Task.
    let scoped = match directory {
        Some(path) => {
            crate::store::children::resolve_task_id(store, selector, Some(&path.to_string_lossy()))?
        }
        None => None,
    };
    match scoped {
        Some(task) => Ok(Some(task)),
        None => resolve_task_id(store, selector, None),
    }
}

/// The Task's route to `machine`, wherever the Task runs now; `None` when
/// `machine` is this one or the Task is unknown here. A shell stays on the
/// Machine that started it.
pub fn task_on(
    selector: &str,
    directory: Option<&Path>,
    machine: &loopflow_model::durable::MachineId,
) -> Result<Option<TaskExecutionRoute>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    if *machine == crate::store::machines::local_machine(&store)?.id {
        return Ok(None);
    }
    let Some(task) = addressed_task(&store, selector, directory)? else {
        return Ok(None);
    };
    let mut route = crate::store::ownership::task_execution_route(&store, &task)?;
    route.machine_id = machine.clone();
    Ok(Some(route))
}

/// The other Machine that writes the Task's ownership: where it runs, unless
/// a move from here has not arrived, which leaves the next entry here. A sent
/// move's target is asked first: one that took the Task in, its answer lost,
/// writes it like any Task that runs there.
pub fn remote_ownership_writer(
    selector: &str,
    directory: Option<&Path>,
) -> Result<Option<TaskExecutionRoute>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    let Some(route) = remote_task_in(&store, selector, directory, task_execution_route)? else {
        return Ok(None);
    };
    Ok((!move_awaiting_arrival(&store, &route.task_id)?).then_some(route))
}

/// While an outgoing move is waiting to arrive, writes still belong here.
pub fn move_awaiting_arrival(store: &SqliteStore, task: &TaskId) -> Result<bool> {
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
) -> Result<Option<TaskId>> {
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
