//! Work chooses execution; SSH transports the ordinary command unchanged.
use std::path::Path;
use std::time::{Duration, Instant};

use crate::lf::{Cli, Commands, SessionCommand, TaskCommand};
use anyhow::{anyhow, Result};
use loopflow_execution::durable::TaskExecutionRoute;
use loopflow_execution::machine::task::{read_registry, remote_task, resolve_task_id, task_route};
use loopflow_execution::ops::work_move::packet::other_machine;
use loopflow_model::durable::{Machine, MachineId, RepositoryId, RepositoryIdentity, TaskRunsOn};
use loopflow_model::id::WorkId;
use loopflow_storage::sqlite::repositories::RepositoryCheckoutRecord;
use loopflow_storage::sqlite::SqliteStore;

use super::rental::{release_if_unstarted, PlacedTask};

/// The Machine claiming a Task elsewhere and its SSH route, when registered.
pub(super) struct TaskPeer {
    pub runs_on: TaskRunsOn,
    pub registered: Option<Machine>,
}

impl TaskPeer {
    pub fn resolve(store: &SqliteStore, task: &WorkId) -> Result<Option<Self>> {
        let (local, ownership) = store.saved_task_ownership(task)?;
        let Some(mut runs_on) = ownership.runs_on(&local) else {
            return Ok(None);
        };
        if loopflow_execution::machine::task::move_awaiting_arrival(store, task)? {
            return Ok(None);
        }
        let registered =
            loopflow_execution::store::machines::registered_machine(store, &runs_on.machine)?;
        if let Some(peer) = &registered {
            runs_on.machine.label.clone_from(&peer.label);
        }
        Ok(Some(Self {
            runs_on,
            registered,
        }))
    }

    /// The SSH route to that Machine.
    pub fn machine(&self) -> Result<Machine> {
        match &self.registered {
            Some(machine) => Ok(machine.clone()),
            None => {
                owner_machine(
                    self.runs_on.machine.id.as_ref().ok_or_else(|| {
                        anyhow!("{} has no Machine ID", self.runs_on.machine.name())
                    })?,
                )
            }
        }
    }

    pub fn deadline() -> Instant {
        Instant::now() + Duration::from_secs(15)
    }
}

/// Resolve an execution owner using the local registry first, then the hub
/// for rentals. The returned rental route lives only in OpenSSH's config.
pub(crate) fn owner_machine(id: &MachineId) -> Result<Machine> {
    if let Some(store) = read_registry()? {
        if let Some(machine) = loopflow_execution::store::machines::machine_by_id(&store, id)?
            .filter(|machine| !machine.route.is_empty())
        {
            return Ok(machine);
        }
        if let Some(rental) = super::rental::route_from_hub(&store, id)? {
            return Ok(rental);
        }
    }
    // Nothing has been sent, so a client may retry once the Machine is added.
    Err(loopflow_execution::engine::Error::new(
        loopflow_execution::engine::ErrorCode::Unavailable,
        format!("machine {id} is not added; run lf machine add {id} first"),
    )
    .into())
}

pub(super) fn creation_outcome_unknown(
    id: &MachineId,
    error: &anyhow::Error,
) -> loopflow_execution::engine::Error {
    use loopflow_execution::engine::Error;
    Error::unconfirmed(format!(
        "Cannot confirm creation on its origin Machine {id}."
    ))
    .because(format!("{error:#}"))
    .with(serde_json::json!({ "machine_id": id }))
}

/// Resolve an explicit destination. Naming this Machine executes locally.
pub(crate) fn explicit_peer(id: &MachineId) -> Result<Option<Machine>> {
    if is_local_machine(id)? {
        return Ok(None);
    }
    owner_machine(id).map(Some)
}

pub(crate) fn is_local_machine(id: &MachineId) -> Result<bool> {
    let Some(store) = read_registry()? else {
        return Ok(false);
    };
    Ok(store.saved_local_machine()?.id == *id)
}

pub(super) fn local_work(selector: &str) -> Result<Option<WorkId>> {
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    resolve_task_id(&store, selector, None)
}

/// The Work a Task selector names, for an operation addressed by its ID.
pub fn addressed_work(selector: &str) -> Result<WorkId> {
    // A bare UUID can name a tracker issue whose local ID has a task_ prefix.
    if let Some(work) = local_work(selector)? {
        return Ok(work);
    }
    // A peer may know Work that has not synced here yet.
    WorkId::parse(selector).map_err(|_| {
        loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            format!("Work {selector} was not found"),
        )
        .into()
    })
}

/// The route to `work`: on `machine` when named, else wherever it runs.
/// `None` is here.
pub(crate) fn route_to(
    work: &WorkId,
    machine: Option<&MachineId>,
) -> Result<Option<TaskExecutionRoute>> {
    let Some(id) = machine else {
        return remote_task(work);
    };
    if explicit_peer(id)?.is_none() {
        return Ok(None);
    }
    let mut route = task_route(work)?.ok_or_else(|| {
        use loopflow_execution::engine::{Error, ErrorCode};
        Error::new(ErrorCode::NotFound, format!("Work {work} was not found"))
            .with(serde_json::json!({ "id": work }))
    })?;
    route.machine_id = id.clone();
    Ok(Some(route))
}

/// A mutation based on an observed Work owner must not follow a newer route.
pub(crate) fn pinned_work_route(work: &WorkId, expected: &MachineId) -> Result<TaskExecutionRoute> {
    use loopflow_execution::engine::{Error, ErrorCode};
    let route = task_route(work)?
        .ok_or_else(|| Error::new(ErrorCode::NotFound, format!("Work {work} was not found")))?;
    require_placement(expected, &route.machine_id)?;
    Ok(route)
}

pub(crate) fn require_local_machine(expected: &MachineId) -> Result<()> {
    let store = read_registry()?.ok_or_else(|| anyhow!("Machine registry is absent"))?;
    require_placement(expected, &store.saved_local_machine()?.id)
}

fn require_placement(expected: &MachineId, actual: &MachineId) -> Result<()> {
    if expected != actual {
        use loopflow_execution::engine::{Error, ErrorCode};
        return Err(Error::new(
            ErrorCode::Conflict,
            format!("Expected Machine {expected}, but found {actual}"),
        )
        .with(serde_json::json!({"reason": "moved", "machine_id": actual}))
        .into());
    }
    Ok(())
}

pub fn identity(
    bind: Option<&RepositoryId>,
    relocate: Option<&RepositoryId>,
    path: bool,
    json: bool,
) -> Result<()> {
    let (repo, identity) = repository_identity(&std::env::current_dir()?, bind, relocate)?;
    if path {
        println!("{repo}");
    } else if json {
        println!("{}", serde_json::to_string(&identity)?);
    } else {
        println!("{}", identity.id);
    }
    Ok(())
}

/// The repository containing `directory` and its planning identity,
/// registering it on first sight as `lf repo` does.
pub fn repository_identity(
    directory: &std::path::Path,
    bind: Option<&RepositoryId>,
    relocate: Option<&RepositoryId>,
) -> Result<(
    loopflow_execution::repository::CanonicalRepo,
    RepositoryIdentity,
)> {
    let repo = loopflow_execution::repository::containing(directory)?
        .ok_or_else(|| anyhow!("run `lf repo` in a repository"))?;
    let identity = loopflow_execution::runtime::block_on(async {
        let store = loopflow_execution::store::open_store(
            &loopflow_execution::store::storage_config_from_env()?,
        )
        .await?;
        loopflow_execution::repository::location::reconcile(&store.sqlite, &repo, bind, relocate)?;
        store
            .sqlite
            .repository_identity(&repo.to_string())?
            .ok_or_else(|| anyhow!("repository identity disappeared after registration"))
    })?;
    Ok((repo, identity))
}

pub fn repository_path(id: &RepositoryId) -> Result<std::path::PathBuf> {
    Ok(registered_directory(read_registry()?.as_ref(), id)?.into())
}

pub(super) fn registration(
    store: Option<&SqliteStore>,
    id: &RepositoryId,
) -> Result<RepositoryCheckoutRecord> {
    Ok(match store {
        Some(store) => store.repository_checkout_record(id)?,
        None => RepositoryCheckoutRecord {
            path: None,
            removed: false,
            remote_url: None,
        },
    })
}

fn registered_directory(store: Option<&SqliteStore>, id: &RepositoryId) -> Result<String> {
    let record = registration(store, id)?;
    // Addressed reads may still enter a removed folder. Launches check standing separately.
    if let Some(path) = &record.path {
        if Path::new(path).is_dir() {
            return Ok(path.clone());
        }
    }
    Err(loopflow_execution::repository::location::checkout_refusal(store, id, &record).into())
}

/// A repository Work selector can be resolved after CLI entry set up the cwd.
pub(super) fn selected_directory(cli: &Cli) -> Result<std::path::PathBuf> {
    match &cli.repository {
        Some(id) => repository_path(id),
        None => Ok(std::env::current_dir()?),
    }
}

/// Check the peer's Work belongs to the repository it addressed.
pub(crate) fn require_peer_work(repository: &RepositoryId, work: &WorkId) -> Result<()> {
    use loopflow_storage::steer::SteerOwner;
    let missing = || {
        loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            format!("Work {work} was not found in repository {repository}"),
        )
    };
    let store = read_registry()?.ok_or_else(missing)?;
    let path = match store.steer_owner(work)? {
        Some(SteerOwner::Task(_)) => return require_peer_task(repository, work),
        Some(SteerOwner::Wave(wave)) => store.get_wave(&wave)?.map(|wave| wave.repo().to_string()),
        Some(SteerOwner::Repository(path)) => Some(path),
        None => None,
    };
    let identity = path
        .map(|path| store.repository_identity(path.as_str()))
        .transpose()?
        .flatten();
    if !identity.is_some_and(|identity| {
        identity.id == *repository || identity.locators.contains(repository)
    }) {
        return Err(missing().into());
    }
    Ok(())
}

/// Check the peer's Task ID belongs to the repository it addressed.
pub(crate) fn require_peer_task(repository: &RepositoryId, work: &WorkId) -> Result<()> {
    let missing = || {
        loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            format!("Work {work} was not found in repository {repository}"),
        )
    };
    let store = read_registry()?.ok_or_else(missing)?;
    if store.work_repository_id(work)?.as_ref() != Some(repository) {
        return Err(missing().into());
    }
    Ok(())
}

/// Check the peer's Workspace belongs to the repository it addressed.
pub(crate) fn require_peer_workspace(
    repository: &RepositoryId,
    workspace: &loopflow_model::id::WorkspaceId,
) -> Result<()> {
    if loopflow_execution::ops::workspace::live(workspace)?.repo_id != *repository {
        return Err(loopflow_execution::engine::Error::new(
            loopflow_execution::engine::ErrorCode::NotFound,
            format!("Workspace {workspace} was not found in repository {repository}"),
        )
        .into());
    }
    Ok(())
}

/// Resolve scoped selectors once, carrying exact IDs to downstream consumers.
/// Routing reads existing records only: initialization and schema upgrades
/// belong to the operation that takes up Work, and that command fetches
/// unknown Tasks from the repository's tracker.
pub fn resolve_repository_selection(cli: &mut Cli) -> Result<()> {
    let directory = loopflow_execution::repo::working_directory()?;
    resolve_navigation(cli, &directory)?;
    if matches!(
        cli.command,
        Some(Commands::Task {
            cmd: TaskCommand::Location { .. }
        })
    ) {
        return Ok(()); // Keep the requested portable ID in the reply envelope.
    }
    let explicit_repository = cli.selects_repository();
    let takes_checkout = matches!(
        cli.command,
        Some(Commands::Task {
            cmd: TaskCommand::Run(_) | TaskCommand::Checkout { .. },
        })
    );
    let (command_task, parent_task, listed_work) = match &mut cli.command {
        Some(Commands::Task {
            cmd:
                TaskCommand::Run(crate::lf::TaskRunArgs {
                    issue, stack_on, ..
                })
                | TaskCommand::Checkout {
                    issue, stack_on, ..
                },
        }) => (issue.as_mut(), stack_on.as_mut(), None),
        Some(Commands::Task {
            cmd: TaskCommand::Create(crate::lf::TaskCreateArgs { parent, .. }),
        }) => (None, parent.as_mut(), None),
        Some(Commands::Task {
            cmd: TaskCommand::Update { issue, parent, .. },
        }) => (Some(issue), parent.as_mut(), None),
        Some(Commands::Task {
            cmd: TaskCommand::List(crate::lf::TaskListArgs { work, .. }),
        }) => (None, None, work.as_mut()),
        Some(Commands::Task { cmd }) => (cmd.selector_mut(), None, None),
        Some(Commands::Session {
            cmd:
                SessionCommand::Bind { task, .. }
                | SessionCommand::Send {
                    task: Some(task), ..
                },
        }) => (Some(task), None, None),
        _ => (None, None, None),
    };
    if cli.task.is_none()
        && command_task.is_none()
        && parent_task.is_none()
        && listed_work.is_none()
        && cli.work.is_none()
    {
        return Ok(());
    }
    let Some(store) = read_registry()? else {
        return Ok(());
    };
    let repository = loopflow_execution::repository::current()?.map(|repo| repo.to_string());
    let scope = if repository.is_some() {
        checkout_owner(&store, &directory)?
    } else {
        None
    };
    let compare = cli.task.is_some() && command_task.is_some();
    for selector in cli
        .task
        .as_mut()
        .into_iter()
        .chain(command_task)
        .chain(parent_task.filter(|parent| parent.as_str() != "none"))
        .chain(listed_work)
        .chain(cli.work.as_mut())
    {
        if let Some(repo) = &repository {
            if let Some(work) = store.work_at_from(repo, selector, scope.as_ref())? {
                anyhow::ensure!(
                    !takes_checkout || !work.is_repository(),
                    "the repository root has no Work checkout; select a child to run"
                );
                *selector = work.id.to_string();
                continue;
            }
        }
        if explicit_repository || compare {
            if let Some(id) = resolve_task_id(&store, selector, repository.as_deref())? {
                *selector = id.to_string();
            }
        }
    }
    Ok(())
}

pub(crate) fn checkout_owner(store: &SqliteStore, directory: &Path) -> Result<Option<WorkId>> {
    let Ok(root) = loopflow_execution::git::worktree_root(directory) else {
        return Ok(None);
    };
    Ok(store.task_checkout_owner(&root)?)
}

/// Select the existing conversation or execution role from the Work row.
pub(crate) fn resolve_navigation(cli: &mut Cli, directory: &Path) -> Result<()> {
    let connects = matches!(
        &cli.command,
        Some(Commands::Session {
            cmd: SessionCommand::Resume { .. } | SessionCommand::New { .. }
        })
    );
    if connects && !(cli.task.is_some() && cli.wave.is_some()) {
        cli.work = cli.work.take().or(cli.task.take()).or(cli.wave.take());
    }
    let Some(address) = cli.work.as_deref() else {
        return Ok(());
    };
    let execution = matches!(
        &cli.command,
        Some(Commands::Task {
            cmd: TaskCommand::Run(_) | TaskCommand::Checkout { .. }
        })
    );
    if !connects
        && !execution
        && !cli.may_launch_agent()
        && !matches!(
            &cli.command,
            Some(
                Commands::Open(_)
                    | Commands::Steer { .. }
                    | Commands::Ws { .. }
                    | Commands::Worktree { .. }
            )
        )
    {
        return Ok(());
    }
    anyhow::ensure!(
        !matches!(
            &cli.command,
            Some(Commands::Steer {
                target: Some(_),
                ..
            })
        ),
        "select Work with either --work or a positional target"
    );
    let exact_session = matches!(
        &cli.command,
        Some(Commands::Session {
            cmd: SessionCommand::Resume { id: Some(_), .. }
                | SessionCommand::New { id: Some(_), .. }
        })
    );
    let Some(store) = read_registry()? else {
        if exact_session {
            cli.work = None;
            return Ok(());
        }
        if cli.explain {
            cli.task = cli.work.take();
            return Ok(());
        }
        anyhow::bail!("cannot resolve Work {address:?}: planning registry unavailable");
    };
    let selected = super::work::select(&store, directory, address, !cli.selects_repository())?;
    let Some(work) = selected else {
        // Run and checkout can take up a tracker issue that is not saved here yet.
        if exact_session {
            cli.work = None;
            return Ok(());
        }
        if cli.selects_repository() {
            if let Ok(id) = WorkId::parse(address) {
                anyhow::ensure!(
                    store.work_by_id(&id)?.is_none(),
                    "Work {address} does not belong to selected repository {}",
                    directory.display()
                );
            }
        }
        if execution || cli.explain {
            cli.task = cli.work.take();
            return Ok(());
        }
        anyhow::bail!("unknown Work {address:?}");
    };
    if let Some(repository) = work.repository_id {
        cli.work = None;
        anyhow::ensure!(
            !execution,
            "the repository root has no Work checkout; select a child to run"
        );
        cli.repository = Some(repository);
        return Ok(());
    }
    let id = work.id.to_string();
    if let Some(task) = &cli.task {
        let other = super::work::select(&store, directory, task, !cli.selects_repository())?;
        anyhow::ensure!(
            other.as_ref().is_some_and(|other| other.id == work.id),
            "conflicting Work selections: {task} and {address}"
        );
    }
    cli.work = None;
    let overview = matches!(&cli.command, Some(Commands::Open(args)) if args.workspace);
    if !execution
        && work.short_name.is_some()
        && (connects
            || (matches!(&cli.command, Some(Commands::Open(_))) && !overview)
            || loopflow_model::id::WaveId::parse(&id).is_ok())
        && (overview
            || (store.task_checkout(&work.id)?.is_none()
                && TaskPeer::resolve(&store, &work.id)?.is_none()))
    {
        if !connects && cli.may_launch_agent() {
            cli.work = Some(id.clone());
        }
        cli.wave = Some(id);
    } else {
        anyhow::ensure!(
            cli.ws.is_none(),
            "--work selects a checkout; use --cwd to choose a directory"
        );
        cli.task = Some(id);
    }
    Ok(())
}

fn launch_task(cli: &Cli) -> Option<&str> {
    match &cli.command {
        Some(Commands::Open(_) | Commands::Page { .. })
        | Some(Commands::Task {
            cmd: TaskCommand::Review { .. } | TaskCommand::Show { .. } | TaskCommand::Location { .. },
        })
        | Some(Commands::Session {
            cmd: SessionCommand::Transcript { .. },
        })
        // Admission chooses and freezes its own destination by request ID.
        | Some(Commands::Task {
            cmd: TaskCommand::Admit { .. },
        }) => None,
        Some(Commands::Task {
            cmd:
                TaskCommand::Run(crate::lf::TaskRunArgs { issue, .. })
                | TaskCommand::Checkout { issue, .. },
        }) => issue
            .as_deref()
            .or(cli.task.as_deref())
            .or(cli.work.as_deref()),
        Some(Commands::Steer {
            target: Some(target),
            ..
        }) if cli.task.as_ref() == Some(target) => None,
        Some(Commands::Task {
            cmd: TaskCommand::Detail { issue, .. },
        }) => Some(issue),
        // Auto is turned on where the Task runs; `off` routes itself.
        Some(Commands::Task {
            cmd:
                TaskCommand::Update {
                    issue,
                    auto: Some(crate::lf::AutoSwitch::On),
                    ..
                },
        }) => Some(issue.as_str()),
        // These writes follow the selected Task, independent of --work.
        Some(Commands::Task {
            cmd:
                TaskCommand::Claim { issue, .. }
                | TaskCommand::Unassign { issue, .. }
                | TaskCommand::Pause { issue, .. }
                | TaskCommand::Abandon { issue, .. },
        }) => Some(issue.as_str()),
        _ => cli
            .task
            .as_deref()
            .or(cli.work.as_deref().filter(|_| cli.wave.is_none())),
    }
}

/// Bare `lf resume` in a Task's worktree acts on that Task, so it routes to
/// its Machine exactly as `--work` does. A worktree nested inside the Task's
/// checkout is not the Task's.
fn worktree_task(cli: &Cli, directory: &Path) -> Result<Option<String>> {
    let bare = match &cli.command {
        Some(Commands::Session {
            cmd:
                SessionCommand::Resume {
                    id: None,
                    connection,
                    ..
                },
        }) => cli.wave.is_none() && !connection.repository && !cli.selects_repository(),
        _ => false,
    };
    if !bare || cli.task.is_some() {
        return Ok(None);
    }
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    Ok(store
        .task_checkout_owner(directory)?
        .map(|task| task.to_string()))
}

/// A command `lf` sends to another Machine instead of running here.
#[derive(Debug)]
pub struct Forward {
    pub machine: MachineId,
    args: Vec<String>,
    pub(super) route: Option<TaskExecutionRoute>,
    /// The repository the destination resolves its own checkout from.
    pub(super) repository: Option<RepositoryId>,
}

impl Forward {
    pub(super) fn run(
        self,
        cli: &Cli,
        directory: &Path,
        io: &mut loopflow_execution::command::CommandIo<'_>,
    ) -> Result<()> {
        // `directory` selected Work on this host. Its spelling is not a
        // destination path; the route carries the repository's portable ID.
        let mut args = Vec::new();
        let mut words = self.args.iter();
        while let Some(word) = words.next() {
            if word == "--" {
                args.push(word.clone());
                args.extend(words.cloned());
                break;
            }
            if word == "--cwd" {
                words.next();
            } else if !word.starts_with("--cwd=") {
                args.push(word.clone());
            }
        }
        super::ssh::run_with_io(
            self.machine.as_str(),
            false,
            cli,
            &args,
            self.route,
            self.repository.as_ref(),
            directory,
            Some(io),
        )
    }
}

/// Return whether dispatch completed remotely. No Task Graph or checkout is
/// mutated before routing. Unknown tracker aliases are still fetched as usual.
pub fn dispatch(cli: &Cli, args: &[String], placed: Option<&PlacedTask>) -> Result<bool> {
    let task_run = matches!(
        cli.command,
        Some(Commands::Task {
            cmd: TaskCommand::Run(_)
        })
    );
    let mut machine = placed.map(|placed| placed.machine.id.clone());
    let result = (|| {
        let forward = forward(cli, args, &std::env::current_dir()?)?;
        if let Some(placed) = placed {
            anyhow::ensure!(
                forward
                    .as_ref()
                    .is_some_and(|forward| forward.machine == placed.machine.id),
                "Task no longer routes to {}; check its ownership and retry",
                placed.machine.name(),
            );
        }
        let Some(forward) = forward else {
            return Ok(false);
        };
        // The captured invocation and its worker belong to the Machine that
        // admitted the step. Forwarding just the inner argv would run live input.
        anyhow::ensure!(
            cli.skill_input.is_none() && cli.output_schema.is_none(),
            "Cannot forward a captured Flow step. Work now routes to {}",
            forward.machine
        );
        machine = Some(forward.machine.clone());
        super::ssh::run(
            forward.machine.as_str(),
            false,
            cli,
            &forward.args,
            forward.route,
            forward.repository.as_ref(),
        )?;
        Ok(true)
    })();
    if let (Err(_), Some(placed)) = (&result, placed) {
        release_if_unstarted(placed);
    }
    if let (true, Some(machine)) = (task_run, machine) {
        // The laptop waited for the run; a rented machine whose work drained goes back now.
        loopflow_execution::rental::recovery::settle(
            &machine,
            crate::server::plan_sync::drain_rental,
        );
    }
    result
}

/// Where `lf <args>` run from `directory` goes instead of running here, if
/// anywhere. Reads records only; nothing is sent.
pub fn forward(cli: &Cli, args: &[String], directory: &Path) -> Result<Option<Forward>> {
    let worktree_task = worktree_task(cli, directory)?;
    let Some(selector) = launch_task(cli).or(worktree_task.as_deref()) else {
        if let Some(forward) = moved_session(cli, args)? {
            return Ok(Some(forward));
        }
        return primary_session(cli, args, directory);
    };
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    let Some(route) = resolve_task(&store, cli, selector, directory)? else {
        return Ok(None);
    };
    if route.machine_id == loopflow_execution::store::machines::local_machine(&store)?.id {
        return Ok(None);
    }
    let ownership = matches!(
        cli.command,
        Some(Commands::Task {
            cmd: TaskCommand::Claim { .. } | TaskCommand::Unassign { .. }
        })
    );
    // A move from here that has not arrived leaves the next entry here.
    if ownership && store.task_move_in_flight(&route.task_id)?.is_some() {
        return Ok(None);
    }
    // A command that arrived over SSH runs where it arrived.
    if std::env::var_os(loopflow_execution::machine::ssh::EXPECTED_MACHINE_ID_ENV).is_some() {
        return Err(anyhow!("Task {selector} resolves to Machine {} on the destination; reconcile its planning/location before retrying (no work was started)", route.machine_id));
    }
    if let Some(Commands::Task {
        cmd:
            TaskCommand::Abandon {
                children,
                reason,
                force,
                ..
            },
    }) = &cli.command
    {
        // Only this Machine may know the original selector. Send the exact
        // Task even when the same text is also part of the reason.
        let mut args = vec!["work".into(), "abandon".into(), route.task_id.to_string()];
        if let Some(policy) = children {
            use clap::ValueEnum;
            let value = policy
                .to_possible_value()
                .expect("child policies are CLI values");
            args.push(format!("--children={}", value.get_name()));
        }
        if let Some(reason) = reason {
            args.push(format!("--reason={reason}"));
        }
        if *force {
            args.push("--force".into());
        }
        if cli.json {
            args.push("--json".into());
        }
        return Ok(Some(Forward {
            machine: route.machine_id.clone(),
            args,
            route: Some(route),
            repository: None,
        }));
    }
    let mut forwarded = args[1..].to_vec();
    if ownership {
        // Ownership needs no checkout on the writer; name the exact Task in place.
        match forwarded.iter().rposition(|arg| arg == selector) {
            Some(position) => forwarded[position] = route.task_id.to_string(),
            None => forwarded.extend(["--work".into(), route.task_id.to_string()]),
        }
        return Ok(Some(Forward {
            machine: route.machine_id.clone(),
            args: forwarded,
            route: Some(route),
            repository: None,
        }));
    }
    // Carry the observed exact target in addition to the positional selector.
    // Destination resolution rejects an alias that now names different Work.
    let mut found = false;
    let mut i = 0;
    while i < forwarded.len() {
        if forwarded[i] == "--" {
            break;
        }
        let (name, attached) = forwarded[i]
            .split_once('=')
            .map_or((forwarded[i].as_str(), false), |(name, _)| (name, true));
        if name == "--work" {
            if attached {
                forwarded[i] = format!("--work={}", route.task_id);
                found = true;
            } else if i + 1 < forwarded.len() {
                forwarded[i] = "--work".into();
                forwarded[i + 1] = route.task_id.to_string();
                found = true;
                i += 1;
            }
        }
        i += 1;
    }
    if !found {
        forwarded.splice(0..0, ["--work".into(), route.task_id.to_string()]);
    }
    if matches!(
        cli.command,
        Some(Commands::Task {
            cmd: TaskCommand::Run(_)
        })
    ) {
        // Placement already chose this Machine; the destination runs in place.
        forwarded = without_placement(forwarded);
    }
    Ok(Some(Forward {
        machine: route.machine_id.clone(),
        args: forwarded,
        route: Some(route),
        repository: None,
    }))
}

/// The Session an explicit `resume <session>` names.
pub(super) fn resumed_session(cli: &Cli) -> Option<&str> {
    match &cli.command {
        Some(Commands::Session {
            cmd: SessionCommand::Resume { id: Some(id), .. },
        }) => Some(id),
        _ => None,
    }
}

/// `lf resume --work X` names the Task rather than one of its Sessions.
pub(super) fn resumes_task(cli: &Cli) -> bool {
    cli.work.is_some()
        && matches!(
            &cli.command,
            Some(Commands::Session {
                cmd: SessionCommand::Resume { id: None, .. },
            })
        )
}

/// A Session resumes where it is: a Task's conversation where its Task runs
/// (the ownership log), any other Session on the Machine it moved to.
fn moved_session(cli: &Cli, args: &[String]) -> Result<Option<Forward>> {
    let Some(id) = resumed_session(cli) else {
        return Ok(None);
    };
    // A command that arrived over SSH runs where it arrived.
    if std::env::var_os(loopflow_execution::machine::ssh::EXPECTED_MACHINE_ID_ENV).is_some() {
        return Ok(None);
    }
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    let machine = session_machine(&store, id)?;
    Ok(machine.map(|machine| Forward {
        machine,
        args: args[1..].to_vec(),
        route: None,
        repository: None,
    }))
}

/// The other Machine a Session recorded here runs on: where its Task runs,
/// else where the Session moved.
fn session_machine(store: &SqliteStore, id: &str) -> Result<Option<MachineId>> {
    let id = loopflow_model::id::canonical_session(id);
    other_machine(store, &id)
}

/// The other Machine whose held terminal runs `session`: the explicit
/// Machine, the Work's owner, or where this Machine's records say it went.
/// `None` runs it here.
pub(crate) fn terminal_machine(
    session: &loopflow_model::id::LfSessionId,
    work: Option<&WorkId>,
    machine: Option<MachineId>,
) -> Result<Option<loopflow_model::durable::Machine>> {
    let runs_on = match (work, machine) {
        (_, Some(machine)) => return explicit_peer(&machine),
        (Some(work), None) => remote_task(work)?.map(|route| route.machine_id),
        (None, None) => match read_registry()? {
            Some(store) => session_machine(&store, session.as_str())?,
            None => None,
        },
    };
    runs_on.as_ref().map(owner_machine).transpose()
}

/// `lf task run`'s `--pool`, `--rent` and `--quote`, removed before `--`.
fn without_placement(args: Vec<String>) -> Vec<String> {
    let mut kept = Vec::with_capacity(args.len());
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            kept.push(arg);
            kept.extend(args);
            break;
        }
        match arg.as_str() {
            "--pool" | "--rent" => {
                args.next();
            }
            "--quote" => {}
            _ if arg.starts_with("--pool=") || arg.starts_with("--rent=") => {}
            _ => kept.push(arg),
        }
    }
    kept
}

/// A Wave's or repository's Session lives on your Session Machine for it. The
/// destination runs it wherever it arrives, even if its own copy differs. A
/// bare resume resolves its scope from the worktree exactly as the local
/// resume would, then routes the same way.
fn primary_session(cli: &Cli, args: &[String], directory: &Path) -> Result<Option<Forward>> {
    let (
        Some(Commands::Session {
            cmd:
                SessionCommand::Resume {
                    id: None,
                    connection,
                    ..
                },
        }),
        None,
    ) = (&cli.command, cli.task.as_deref())
    else {
        return Ok(None);
    };
    // A command that arrived over SSH runs where it arrived.
    if std::env::var_os(loopflow_execution::machine::ssh::EXPECTED_MACHINE_ID_ENV).is_some() {
        return Ok(None);
    }
    let Some(registry) = loopflow_execution::store::read_existing_registry()? else {
        return Ok(None);
    };
    let registry: loopflow_execution::store::SharedStore = std::sync::Arc::new(registry);
    let store = &registry.sqlite;
    use loopflow_execution::ops::session::{connection_scope, SessionTarget};
    use loopflow_execution::session::PrimaryScope;

    let target = connection.target(cli, None)?;
    let scope =
        match loopflow_execution::runtime::block_on(connection_scope(&registry, directory, target))
        {
            Ok(scope) => scope,
            Err(_) if matches!(target, SessionTarget::Context) => return Ok(None),
            Err(error) => return Err(error),
        };
    let (machine, repository, wave) = match scope {
        PrimaryScope::Named(id) => {
            let task = store
                .task(&id)?
                .ok_or_else(|| anyhow!("Work {id} is unavailable"))?;
            (
                loopflow_execution::store::placement::work_session_machine(store, &id)?,
                task.repository_id,
                Some(id.to_string()),
            )
        }
        PrimaryScope::Repository(repo) => {
            let repository = cli
                .repository
                .clone()
                .or(store.repository_id(&repo.to_string())?);
            let Some(repository) = repository else {
                return Ok(None);
            };
            (
                loopflow_execution::store::placement::repository_owning_machine(
                    store,
                    &repository,
                    loopflow_model::durable::MachineSetting::Session,
                )?
                .0,
                repository,
                None,
            )
        }
        _ => return Ok(None), // Task conversations follow their claim.
    };
    if machine == loopflow_execution::store::machines::local_machine(store)?.id {
        return Ok(None);
    }
    // The destination finds its own checkout by identity, never by this path.
    let mut forwarded = Vec::new();
    let mut iter = args[1..].iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            forwarded.push(arg.clone());
            forwarded.extend(iter.cloned());
            break;
        }
        if arg == "--work" {
            iter.next();
        } else if !arg.starts_with("--work=") {
            forwarded.push(arg.clone());
        }
    }
    if let Some(wave) = &wave {
        forwarded.splice(0..0, ["--work".into(), wave.clone()]);
    }
    Ok(Some(Forward {
        machine,
        args: forwarded,
        route: None,
        repository: Some(repository),
    }))
}

/// Inspect known Work only. Tracker fetches and plan exchange have their
/// own owners; neither is run merely to choose a launch destination.
pub(super) fn resolve(cli: &Cli) -> Result<Option<TaskExecutionRoute>> {
    let Some(selector) = launch_task(cli) else {
        return Ok(None);
    };
    let Some(store) = read_registry()? else {
        return Ok(None);
    };
    resolve_task(&store, cli, selector, &std::env::current_dir()?)
}

fn resolve_task(
    store: &SqliteStore,
    cli: &Cli,
    selector: &str,
    directory: &Path,
) -> Result<Option<TaskExecutionRoute>> {
    let repo = if let Some(id) = &cli.repository {
        Some(registered_directory(Some(store), id)?)
    } else if cli.remote_repo.is_some() {
        Some(
            loopflow_execution::repository::containing(directory)?
                .ok_or_else(|| anyhow!("selected repository is unavailable"))?
                .to_string(),
        )
    } else {
        None
    };
    let Some(task) = resolve_task_id(store, selector, repo.as_deref())? else {
        return Ok(None);
    };
    use loopflow_execution::store::ownership::{task_execution_route, task_pause_route};
    match cli.command {
        Some(Commands::Task {
            cmd: TaskCommand::Abandon { .. },
        }) => loopflow_execution::machine::task::remote_holder_in(store, &task),
        Some(Commands::Task {
            cmd: TaskCommand::Pause { .. },
        }) => Ok(Some(task_pause_route(store, &task)?)),
        _ => Ok(Some(task_execution_route(store, &task)?)),
    }
}

pub fn location(
    cli: &Cli,
    selector: &str,
    peers: bool,
    request: Option<&str>,
    json: bool,
) -> Result<()> {
    let store = read_registry()?
        .ok_or_else(|| anyhow!("execution location unavailable: local registry is absent"))?;
    // Desktop and peers already name the plan. Its execution reading does not
    // require a local checkout (including an unrecorded Task on this Machine).
    let (repository, repo) = if let Some(repository) = &cli.repository {
        (repository.clone(), store.repository_path(repository)?)
    } else {
        let repo = loopflow_execution::repository::current()?
            .ok_or_else(|| anyhow!("select a repository before reading execution location"))?
            .to_string();
        let repository = store
            .repository_id(&repo)?
            .ok_or_else(|| anyhow!("repository identity unavailable"))?;
        (repository, Some(repo))
    };
    // A full unknown Task ID remains an unavailable observation, not creation input.
    let task = resolve_task_id(&store, selector, repo.as_deref())?
        .or_else(|| WorkId::parse(selector).ok())
        .ok_or_else(|| anyhow!("Task {selector} is unavailable"))?;
    if let Some(global) = cli.task.as_deref() {
        anyhow::ensure!(
            global == selector || {
                let selected = resolve_task_id(&store, selector, repo.as_deref())?;
                selected.is_some() && selected == resolve_task_id(&store, global, repo.as_deref())?
            },
            "conflicting Task selections: {global} and {selector}"
        );
    }
    let request = request
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let readings =
        loopflow_execution::runtime::block_on(loopflow_execution::ops::task_location::observe(
            &store,
            &repository,
            &task,
            peers,
            &request,
        ))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&readings)?);
    } else {
        println!(
            "{}",
            loopflow_execution::ops::task_location::render(&readings)
        );
    }
    Ok(())
}

/// Scope aliases and prefixes before routing, just as entry dispatch does.
/// An unknown selector may still be acquired; known Work in another repo may not.
#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{launch_task, repository_path, resolve, resolve_task, without_placement};
    use crate::lf::Cli;

    use clap::Parser;
    use loopflow_model::durable::RepositoryId;
    use loopflow_model::id::WorkId;
    use loopflow_storage::work::task::NewTask;

    #[test]
    fn routing_resolves_task_prefixes_within_historical_repository_locators() {
        let home = tempfile::tempdir().unwrap();
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("db")).unwrap();
        let first = WorkId::parse("task_abcd1234400080000000000000000001").unwrap();
        let second = WorkId::parse("task_abcd1235400080000000000000000002").unwrap();
        let selected_path = home.path().join("selected");
        let other_path = home.path().join("other");
        std::fs::create_dir(&selected_path).unwrap();
        std::fs::create_dir(&other_path).unwrap();
        let selected_path = selected_path.canonicalize().unwrap();
        let other_path = other_path.canonicalize().unwrap();
        let selected_repo = selected_path.to_str().unwrap();
        for (repo, id) in [
            (selected_repo, &first),
            (other_path.to_str().unwrap(), &second),
        ] {
            let project =
                loopflow_execution::test_support::seed_wave_project(&store, repo, "inbox").unwrap();
            store
                .create_task(&NewTask {
                    parent_task_id: None,
                    repository_id: loopflow_execution::repository::location::ensure_repository(
                        &store, repo,
                    )
                    .unwrap(),
                    due_date: None,
                    id: id.clone(),
                    project_id: Some(project.id),
                    title: repo.into(),
                    description: String::new(),
                })
                .unwrap();
        }
        let prior = store.repository_id(selected_repo).unwrap().unwrap();
        let selected = RepositoryId::new();
        loopflow_execution::repository::location::bind_repository(&store, selected_repo, &selected)
            .unwrap();
        let cli = Cli {
            repository: Some(prior.clone()),
            ..Default::default()
        };
        assert_eq!(
            resolve_task(&store, &cli, "abcd", Path::new("/")).unwrap(),
            Some(
                loopflow_execution::store::ownership::task_execution_route(&store, &first).unwrap()
            )
        );
        assert_eq!(
            resolve_task(&store, &cli, first.as_str(), Path::new("/"))
                .unwrap()
                .unwrap()
                .repository_id,
            selected
        );
        assert!(resolve_task(&store, &cli, second.as_str(), Path::new("/"))
            .unwrap_err()
            .to_string()
            .contains("does not belong"));
        assert!(resolve_task(&store, &cli, "UNKNOWN-1", Path::new("/"))
            .unwrap()
            .is_none());
        let unbound = RepositoryId::new();
        let cli = Cli {
            repository: Some(unbound.clone()),
            ..Default::default()
        };
        assert!(resolve_task(&store, &cli, first.as_str(), Path::new("/"))
            .unwrap_err()
            .to_string()
            .contains("No checkout of this repository"));
    }

    #[test]
    fn tracker_uuid_resolves_only_at_selector_entry() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let uuid = "abcd1234-4000-4000-8000-000000000001";
        let bare = WorkId::parse(uuid).unwrap();
        assert_eq!(super::addressed_work(uuid).unwrap(), bare);

        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("loopflow.db"))
                .unwrap();
        let repo = home.path().to_str().unwrap();
        let repository_id =
            loopflow_execution::repository::location::ensure_repository(&store, repo).unwrap();
        let root = WorkId::from(&repository_id);
        let task = WorkId::from_issue(uuid);
        store
            .create_task(&NewTask {
                id: task.clone(),
                repository_id,
                project_id: None,
                parent_task_id: None,
                due_date: None,
                title: "Imported issue".into(),
                description: String::new(),
            })
            .unwrap();

        assert_eq!(super::addressed_work(uuid).unwrap(), task);
        assert_eq!(super::addressed_work("abcd").unwrap(), task);
        let unknown = WorkId::new();
        assert_eq!(super::addressed_work(unknown.as_str()).unwrap(), unknown);
        let here = store.saved_local_machine().unwrap().id;
        assert_eq!(
            super::pinned_work_route(&task, &here).unwrap().task_id,
            task
        );
        let store = std::sync::Arc::new(loopflow_execution::store::Store { sqlite: store });
        let error = loopflow_execution::runtime::block_on(
            loopflow_execution::ops::work_move::packet::send_task(&store, &bare, &here, None),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), format!("no Task {bare} on this Machine"));

        for id in [bare, root, unknown] {
            let error = super::pinned_work_route(&id, &here).unwrap_err();
            assert_eq!(
                error
                    .downcast::<loopflow_execution::engine::Error>()
                    .unwrap()
                    .code,
                loopflow_execution::engine::ErrorCode::NotFound
            );
        }
    }

    #[test]
    fn destination_lookup_preserves_missing_and_unreadable_registry() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let path = home.path().join("loopflow.db");
        let cli = Cli::try_parse_from(["lf", "--work", "UNKNOWN-1"]).unwrap();
        let id = RepositoryId::new();
        assert!(resolve(&cli).unwrap().is_none());
        assert!(repository_path(&id).is_err());
        assert!(!path.exists());

        std::fs::write(&path, b"unreadable registry").unwrap();
        assert!(resolve(&cli).is_err());
        assert!(repository_path(&id).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"unreadable registry");
    }

    #[test]
    fn repository_lookup_does_not_register_an_unselected_plan() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let store =
            loopflow_execution::store::opening::open_ephemeral(&home.path().join("loopflow.db"))
                .unwrap();
        let selected = home.path().join("selected");
        std::fs::create_dir(&selected).unwrap();
        let id = loopflow_execution::repository::location::ensure_repository(
            &store,
            selected.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(repository_path(&id).unwrap(), selected);
        let absent = RepositoryId::new();
        assert!(repository_path(&absent).is_err());
        assert!(store.repository_path(&absent).unwrap().is_none());
    }

    #[test]
    fn open_does_not_route_to_the_execution_machine() {
        let cli = Cli::try_parse_from(["lf", "--work", "LOO-427", "open"]).unwrap();
        assert_eq!(launch_task(&cli), None);
    }

    #[test]
    fn a_placed_run_arrives_without_placement_flags() {
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(
            without_placement(args(&[
                "--work",
                "task_1",
                "task",
                "run",
                "LOO-570",
                "--pool",
                "lab",
                "--rent=code",
                "--quote",
                "--",
                "--rent",
                "x"
            ])),
            args(&["--work", "task_1", "task", "run", "LOO-570", "--", "--rent", "x"])
        );
    }
}
