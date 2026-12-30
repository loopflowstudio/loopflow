//! `lf --machine M resume <session>` moves the conversation before resuming
//! it there; `lf work move X --machine M`, `lf --machine M resume --work X`
//! and resuming a Task's conversation on M move a Task with its conversation.
//! `send` runs where the work lives and `receive` on M, each locally when that
//! side is this Machine, otherwise over one SSH request, so laptop → mini,
//! rental → laptop and rental → mini are the same relay. Every request names
//! the Machine it expects, which refuses it if the route reaches another, so
//! no identity probe runs before each one.

use anyhow::{anyhow, bail, Context, Result};

pub mod packet;

use crate::durable::TaskExecutionSource;
use crate::machine::task::TaskLookup;
use crate::session::LfSession;
use crate::store::SharedStore;
use loopflow_model::durable::{Machine, MachineId, RepositoryId, TaskOwnership};
use loopflow_storage::sqlite::work_moves::ArrivalReceipt;
use loopflow_storage::work::task::Task;
use packet::Move;

/// `lf --machine M resume <session>`: move the Session, if this Machine knows
/// it, to `target` unless it is already there. A Task's conversation moves only
/// with its Task, as `lf task move` moves it, and is the conversation the Task
/// carries, its Graph continuing through `run`.
pub fn move_session(id: &str, target: &str, run: ContinueRun) -> Result<()> {
    let task = crate::runtime::block_on(async {
        let Some(store) = crate::store::open_existing_store().await? else {
            return Ok(None);
        };
        let store: SharedStore = std::sync::Arc::new(store);
        let Some(session) = crate::ops::session::session_by_id(&store, id).await? else {
            return Ok(None);
        };
        let target = crate::machine::connection::find_registered_machine(target).await?;
        if let Some(task) = packet::conversation_task(&store.sqlite, &session.id)? {
            let route = store.task_execution_route(&task).await?;
            return Ok((route.machine_id != target.id).then_some((task, session.id)));
        }
        relay(&store, &session, &target).await.map(|()| None)
    })?;
    if let Some((task, session)) = task {
        move_task(
            TaskLookup::Exact(&task),
            target,
            Some(session.as_str()),
            run,
        )?;
    }
    Ok(())
}

/// Move a conversation outside any Task to `target` unless it is already there.
async fn relay(store: &SharedStore, session: &LfSession, target: &Machine) -> Result<()> {
    let id = session.id.to_string();
    let moved_to = store.sqlite.session_moved_to(&id)?;
    if moved_to.as_ref() == Some(&target.id) {
        return Ok(());
    }
    ready(store, target, None, &format!("Session {}", session.title)).await?;
    let moved = match moved_to {
        Some(machine) => {
            let source = registered(store, &machine)?;
            let bytes = crate::machine::ssh::request(
                &source,
                &[
                    "session".into(),
                    "send".into(),
                    id.clone(),
                    "--to".into(),
                    target.id.to_string(),
                ],
                None,
            )
            .await?;
            Move::decode(&bytes).context("read the moved Session")?
        }
        None => packet::send(store, &id, &target.id).await?,
    };
    receive(store, &moved, Some(target))
        .await
        .map_err(|error| retry_session(error, &id, target))?;
    eprintln!("Moved {} to {}", session.title, target.name());
    Ok(())
}

/// How a moved Task's Graph continues: `run.continue`, sent to the Machine
/// that now runs it.
pub type ContinueRun =
    fn(&loopflow_model::id::WorkId, Option<&str>) -> Result<crate::engine::task::TaskRun>;

/// `lf task move X --machine M`. A Graph the move stopped continues where the
/// Task arrives, through `run`. `conversation` is the Session it carries;
/// `None` carries the Task's own conversation.
pub fn move_task(
    lookup: TaskLookup<'_>,
    target: &str,
    conversation: Option<&str>,
    run: ContinueRun,
) -> Result<TaskOwnership> {
    let (ownership, stopped) = crate::runtime::block_on(async {
        let store: SharedStore = std::sync::Arc::new(
            crate::store::open_existing_store()
                .await?
                .ok_or_else(|| anyhow!("no Loopflow registry on this machine; run `lf doctor`"))?,
        );
        relay_task(&store, lookup, target, conversation).await
    })?;
    if let Some(stopped) = stopped {
        stopped.resume(run);
    }
    Ok(ownership)
}

/// A Task whose running Graph a move stopped, now owned where it arrived.
struct StoppedRun {
    identifier: String,
    /// The step it was running, which runs again on arrival.
    from: Option<String>,
    task: loopflow_model::durable::TaskId,
    /// Where it arrived, as the stage lines name it.
    place: String,
}

impl StoppedRun {
    /// Start the Task's run on its new owner. The move already happened, so a
    /// run that does not start is reported, never an error.
    fn resume(&self, run: ContinueRun) {
        let name = &self.identifier;
        let started = run(&self.task, self.from.as_deref()).map_err(|error| format!("{error:#}"));
        match started {
            Ok(crate::engine::task::TaskRun::Running { run_id, merges, .. }) => {
                eprintln!("Running on {} as Run {run_id}", self.place);
                eprintln!("  follow: lf run show {run_id}");
                if merges {
                    eprintln!(
                        "  merges: this run may merge the PR; `lf work update {name} --auto off` stops it"
                    );
                }
            }
            Ok(run) => {
                if let Some(text) = run.render() {
                    eprintln!("{text}");
                }
            }
            Err(error) => {
                let from = self
                    .from
                    .as_ref()
                    .map(|step| format!(" --from '{step}'"))
                    .unwrap_or_default();
                eprintln!(
                    "{name} moved, but its Graph did not continue: {error}\n  lf run {name}{from}"
                )
            }
        }
    }
}

/// Send the Task from the Machine it leaves, receive it on `target`, and learn
/// the move's claim here too so this Machine routes it there. The Machine it
/// leaves records the move as leaving, then sent, until it arrives, so the
/// same command carries it on.
async fn relay_task(
    store: &SharedStore,
    lookup: TaskLookup<'_>,
    target: &str,
    conversation: Option<&str>,
) -> Result<(TaskOwnership, Option<StoppedRun>)> {
    let task = lookup
        .resolve(store)
        .await?
        .ok_or_else(|| anyhow!("no Task {} on this Machine", lookup.as_str()))?;
    let local = crate::store::machines::local_machine(&store.sqlite)?.id;
    let target = match crate::ops::task_ownership::resolve_machine(&store.sqlite, target) {
        Ok(target) => target,
        // The retry line the laptop printed names this Machine by the
        // laptop's label, which need not be a name here.
        Err(error) => match crate::ops::task_ownership::describe_check(
            &store.sqlite,
            &task.id,
            &task.identifier,
        )? {
            Some(check) => bail!("{error}\n{check}"),
            None => return Err(error.into()),
        },
    };
    let target = if target == local {
        None
    } else {
        Some(crate::machine::connection::find_registered_machine(target.as_str()).await?)
    };
    let to = target
        .as_ref()
        .map_or(local.clone(), |machine| machine.id.clone());
    let route = store.task_execution_route(&task.id).await?;
    let name = &task.identifier;
    let place = describe(target.as_ref());
    if route.source != TaskExecutionSource::Owner {
        let ownership = crate::store::ownership::task_ownership(&store.sqlite, &task.id)?;
        if let Some(machine) = ownership.owner_elsewhere(&local) {
            if crate::store::machines::registered_machine(&store.sqlite, machine)?.is_none() {
                bail!(
                    "{name} is owned on Machine {}, which is not registered here. Register it with `lf machine add` to transfer its checkout, or run `lf work claim {name}` to take ownership without the checkout.",
                    machine.name()
                );
            }
        }
    }
    // Already claimed for `to` here: a move that did not arrive. The Machine
    // it leaves carries on leaving, or delivers it again as it was sent.
    let resending = route.machine_id == to;
    let source = if resending {
        let source = sender(&store.sqlite, &task.id, &to)?
            .ok_or_else(|| anyhow!("{name} already runs on {place}"))?;
        eprintln!("Carrying on {name}'s move to {place}");
        source
    } else {
        if let Some(target) = &target {
            ready(
                store,
                target,
                Some((&task, &route.repository_id, &route.machine_id)),
                name,
            )
            .await?;
            eprintln!("Checked {place}: it can take {name}");
        }
        route.machine_id.clone()
    };
    let moved = send_task(
        store,
        &task,
        &route.repository_id,
        &source,
        &to,
        conversation,
    )
    .await
    .map_err(|error| {
        if to != local || source == local {
            return error;
        }
        let from = crate::store::machines::machine_by_id(&store.sqlite, &source)
            .ok()
            .flatten()
            .map_or_else(|| source.to_string(), |machine| machine.name());
        anyhow!("{error:#}\n{name} is moving here from {from}, which could not send it now; the same move run on {from} carries it on")
    })?;
    let moved_task = moved
        .task
        .as_ref()
        .ok_or_else(|| anyhow!("{name} was sent as a Session, not a Task"))?;
    // A stopped Graph continues at the step it was running; one that was
    // resting stays at its step.
    let stopped_step = moved_task
        .stopped
        .as_ref()
        .and_then(|stopped| stopped.step.clone());
    let step = stopped_step
        .clone()
        .or_else(|| moved_task.graph.as_ref().map(|graph| graph.step.clone()));
    if !resending {
        if moved_task.stopped.is_some() {
            match &stopped_step {
                Some(step) => eprintln!("Stopped {name} at `{step}`"),
                None => eprintln!("Stopped {name}'s Graph"),
            }
        }
        if let Some(checkout) = &moved.checkout {
            eprintln!("Committed and pushed {name} on {}", checkout.branch);
        }
    }
    if target.is_some() {
        crate::store::ownership::ingest_ownership_marker(
            &store.sqlite,
            &task.id,
            &moved_task.ownership_marker,
        )?;
    }
    let (receipt, continue_stopped) = receive(store, &moved, target.as_ref())
        .await
        .map_err(|error| match &target {
            Some(target) => retry_task(error, name, target),
            None => error,
        })?
        .ok_or_else(|| anyhow!("{name} arrived on {place} without a receipt"))?;
    // A Task received here recorded its arrival as it was taken in.
    if target.is_some() {
        store.sqlite.record_move_arrived(&receipt)?;
    }
    if moved.from_machine_id != local {
        tell_arrived(
            &moved.from_machine_id,
            &route.repository_id,
            &task,
            &receipt,
        )
        .await;
    }
    let at = step
        .map(|step| format!(" (Graph at `{step}`)"))
        .unwrap_or_default();
    let carried = if moved.session.is_some() {
        "; its Session moved with it"
    } else {
        ""
    };
    eprintln!("Arrived on {place}{at}{carried}");
    let should_continue = continue_stopped.unwrap_or(!resending)
        && moved_task.paused.is_none()
        && moved_task.stopped.is_some();
    let from = if moved_task
        .graph
        .as_ref()
        .and_then(|graph| graph.run_start.as_ref())
        .is_some()
    {
        None
    } else {
        stopped_step
    };
    let stopped = should_continue.then(|| StoppedRun {
        identifier: name.clone(),
        from,
        task: task.id.clone(),
        place: place.clone(),
    });
    Ok((
        crate::store::ownership::task_ownership(&store.sqlite, &task.id)?,
        stopped,
    ))
}

/// The Machine a Task moving to `to` comes from: the one `to` checked the
/// move with, when this is `to`, else the writer of the move's claim. `None`
/// once it arrived, or when `to` claimed it itself.
fn sender(
    store: &loopflow_storage::sqlite::SqliteStore,
    task: &loopflow_model::durable::TaskId,
    to: &MachineId,
) -> Result<Option<MachineId>> {
    if let Some(check) = store.task_move_check(task)? {
        return Ok(Some(check.from_machine_id));
    }
    if store.task_arrival_on(task, to)?.is_some() {
        return Ok(None);
    }
    Ok(crate::store::ownership::task_ownership(store, task)?
        .log
        .into_iter()
        .rev()
        .find(|entry| {
            entry.kind == loopflow_model::durable::OwnershipKind::Claim
                && entry.machine_id.as_ref() == Some(to)
        })
        .and_then(|entry| entry.writer_machine_id)
        .filter(|writer| writer != to))
}

/// Whether `moving`'s target holds the receipt for exactly that move; if so,
/// this Machine records it and the move settles. Best-effort: a Machine out of
/// reach, one that cannot tell, or one whose last arrival was another move
/// answers no.
pub fn arrived_on(
    task: &loopflow_model::durable::TaskId,
    moving: &loopflow_storage::sqlite::work_moves::MoveInFlight,
) -> Result<bool> {
    let to = &moving.to_machine_id;
    crate::runtime::block_on(async {
        let asked = async {
            let target = crate::machine::connection::find_registered_machine(to.as_str()).await?;
            let args = ["session", "receive", "--arrived", task.as_str()].map(String::from);
            let bytes = crate::machine::ssh::request(&target, &args, None).await?;
            Ok::<ArrivalReceipt, anyhow::Error>(serde_json::from_slice(&bytes)?)
        };
        let receipt = match asked.await {
            Ok(receipt) => receipt,
            Err(error) => {
                tracing::info!("{to} did not say Task {task} arrived there: {error:#}");
                return Ok(false);
            }
        };
        if receipt.move_id != moving.move_id || receipt.to_machine_id != *to {
            return Ok(false);
        }
        let store = crate::store::open_existing_store()
            .await?
            .context("machine commands need an initialized local store")?;
        Ok(store.sqlite.record_move_arrived(&receipt)?)
    })
}

/// The Machine the Task left keeps its move as sent until it gets the
/// receipt for that move. The move already happened, so a Machine out of
/// reach only leaves that record stale, which asking the target later clears.
async fn tell_arrived(
    source: &MachineId,
    repository: &RepositoryId,
    task: &Task,
    receipt: &ArrivalReceipt,
) {
    let sent = async {
        let input = serde_json::to_vec(receipt)?;
        send_from(
            source,
            repository,
            task,
            &receipt.to_machine_id,
            Some("--arrived"),
            Some(&input),
        )
        .await
    };
    if let Err(error) = sent.await {
        tracing::warn!(
            "{} arrived, but {source} still records it as sent: {error:#}",
            task.identifier
        );
    }
}

/// Send the Task from `source`: here, or over SSH.
async fn send_task(
    store: &SharedStore,
    task: &Task,
    repository: &RepositoryId,
    source: &MachineId,
    to: &MachineId,
    conversation: Option<&str>,
) -> Result<Move> {
    if *source == crate::store::machines::local_machine(&store.sqlite)?.id {
        return packet::send_task(store, task.id.as_str(), to, conversation).await;
    }
    let bytes = send_from(source, repository, task, to, conversation, None).await?;
    Move::decode(&bytes).context("read the moved Task")
}

/// `lf session send --task <task> --to <to> [last]` on `source`, over SSH.
async fn send_from(
    source: &MachineId,
    repository: &RepositoryId,
    task: &Task,
    to: &MachineId,
    last: Option<&str>,
    input: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let source = crate::machine::connection::find_registered_machine(source.as_str()).await?;
    let mut args = vec![
        "session".into(),
        "send".into(),
        "--task".into(),
        task.id.to_string(),
        "--to".into(),
        to.to_string(),
    ];
    args.extend(last.map(str::to_string));
    crate::machine::ssh::request_with_env(
        &source,
        &args,
        input,
        &[(crate::machine::ssh::REPO_ID_ENV, repository.as_str())],
        false,
    )
    .await
}

/// Before anything is committed, pushed, stopped or handed off, `target`
/// answers that it can receive the move and, for a Task, takes it in from
/// its plan, cloning the repository first when it has none.
async fn ready(
    store: &SharedStore,
    target: &Machine,
    task: Option<(&Task, &RepositoryId, &MachineId)>,
    what: &str,
) -> Result<()> {
    if target.id == crate::store::machines::local_machine(&store.sqlite)?.id {
        return Ok(());
    }
    let mut args = vec!["session".into(), "receive".into(), "--check".into()];
    if let Some((task, repository, from)) = task {
        args.extend([
            "--task".into(),
            task.id.to_string(),
            "--issue".into(),
            task.identifier.clone(),
            "--repository".into(),
            repository.to_string(),
            "--from".into(),
            from.to_string(),
        ]);
        if let Some(path) = store.sqlite.repository_path(repository)? {
            args.extend([
                "--origin".into(),
                crate::git::git_stdout(
                    std::path::Path::new(&path),
                    &["remote", "get-url", "origin"],
                )?
                .trim()
                .to_string(),
            ]);
        }
    }
    let mut checked = crate::machine::ssh::request(target, &args, None).await;
    // A hub without the repository holds none of its plan; the check has just
    // cloned it there, so the plan can go now and the Task is found.
    if let (Err(_), Some((_, repository, _))) = (&checked, task) {
        let hub = crate::ops::plan_hub::hub(&store.sqlite)?;
        if !hub.is_local() && hub.id == target.id {
            if let Some(path) = store.sqlite.repository_path(repository)? {
                if crate::ops::plan_hub::sync(&store.sqlite, std::path::Path::new(&path)).is_ok() {
                    checked = crate::machine::ssh::request(target, &args, None).await;
                }
            }
        }
    }
    checked.map(drop).map_err(|error| {
        anyhow!(
            "{what} did not move: {} cannot receive it; nothing was sent\n{error:#}",
            target.name()
        )
    })
}

/// Receive on `target`, over SSH unless it is this Machine (`None`). Either
/// way `lf session receive` is its own Process: a Graph it carries in arrives
/// stopped, so this move can continue it. Returns the target's receipt and
/// optional continuation signal for a moved Task.
async fn receive(
    store: &SharedStore,
    moved: &Move,
    target: Option<&Machine>,
) -> Result<Option<(ArrivalReceipt, Option<bool>)>> {
    let args = ["session", "receive", "--receipt"].map(String::from);
    let input = serde_json::to_vec(moved)?;
    let output = match target {
        Some(target) if target.id != crate::store::machines::local_machine(&store.sqlite)?.id => {
            crate::machine::ssh::request(target, &args, Some(&input)).await?
        }
        _ => receive_here(&args, &input).await?,
    };
    if moved.task.is_none() {
        return Ok(None);
    }
    packet::MoveReceipt::decode(&output)
        .map(Some)
        .context("read the arrival receipt")
}

async fn receive_here(args: &[String], input: &[u8]) -> Result<Vec<u8>> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new(crate::os_process::resolve_lf_binary()?)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("start `lf session receive`")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).await?;
    }
    let output = child.wait_with_output().await?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

/// A Session sent by hand is received by hand.
fn retry_session(error: anyhow::Error, id: &str, target: &Machine) -> anyhow::Error {
    anyhow!(
        "{error:#}\nSession {id} was sent but did not arrive on {}; where it lived, retry with\n  lf session send {id} --to {} | lf --machine {} session receive",
        target.name(),
        target.id,
        target.name(),
    )
}

/// A Task's move is recorded as sent, so the same move delivers it again.
fn retry_task(error: anyhow::Error, name: &str, target: &Machine) -> anyhow::Error {
    let place = target.name();
    anyhow!(
        "{error:#}\n{name} was sent but did not arrive on {place}\n{}",
        crate::ops::task_ownership::ways_out(name, &place),
    )
}

fn registered(store: &SharedStore, machine: &MachineId) -> Result<Machine> {
    crate::store::machines::machine_by_id(&store.sqlite, machine)?
        .ok_or_else(|| anyhow!("Machine {machine} is not registered here"))
}

fn describe(machine: Option<&Machine>) -> String {
    match machine {
        Some(machine) => machine.name(),
        None => format!("{} (this Machine)", crate::store::ownership::local_label()),
    }
}
