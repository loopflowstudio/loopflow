//! A Session moves to another Machine: its branch through the remote, its
//! provider transcript inside the move, its identity unchanged. `send` runs
//! where it lives and completes it there, naming where it went; `receive`
//! checks out the branch where it arrives and admits the same Session, so the
//! same provider conversation resumes there.
//!
//! A Task moves the same way with its ownership and Graph: `send_task`
//! claims it for the target, stops its Graph, checkpoints its worktree and
//! takes its conversation along; `receive` takes in that claim before
//! checking it out.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::machine::files::MovedFile;
use crate::machine::task::require_task;
use crate::ops::session::{provider_conversation, session_by_id, session_not_found};
use crate::process::Departure;
use crate::provider_auth::Provider;
use crate::repository::CanonicalRepo;
use crate::session::{LfSession, PrimaryScope, TitleSource};
use crate::store::task_work::TaskGraphRecord;
use crate::store::ProcessIdentityEvidence;
use crate::store::SharedStore;
use crate::transcript::Located;
use loopflow_harness::transcript::Source;
use loopflow_harness::HarnessKind;
use loopflow_model::durable::{MachineId, MoveId, RepositoryId, TaskOwnershipEntry};
use loopflow_model::id::{AgentSessionId, LfSessionId, WorkId};
use loopflow_storage::graph_process::Execution;
use loopflow_storage::sqlite::work_moves::{ArrivalReceipt, MoveInFlight, MoveStage};
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::task::Task;

/// One Session, or one Task with its Session, on its way from one Machine to another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub from_machine_id: MachineId,
    /// Absent for a Task with no conversation.
    pub session: Option<MovedSession>,
    /// Absent for a Task not checked out where it lived.
    pub checkout: Option<MovedCheckout>,
    /// Absent before the conversation's first turn: nothing to resume yet.
    pub history: Option<MovedHistory>,
    /// Present when a Task moves, not only a conversation.
    pub task: Option<MovedTask>,
}

impl Move {
    /// Read persisted moves and moves from released peers. Their working notes are on
    /// the pushed branch, so receiving them leaves local untracked notes alone,
    /// and they name no move.
    /// LOO-1233 removes this after those senders and persisted moves drain.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if let Ok(moved) = serde_json::from_slice(bytes) {
            return Ok(moved);
        }
        let mut wire: Value = serde_json::from_slice(bytes)?;
        if let Some(checkout) = wire.get_mut("checkout").and_then(Value::as_object_mut) {
            checkout.entry("scratch").or_insert(Value::Null);
        }
        // A released sender names no move; derive a deterministic ID from the
        // Task and ownership claim so retries deduplicate on arrival.
        if let Some(task) = wire.get_mut("task").and_then(Value::as_object_mut) {
            if !task.contains_key("move_id") {
                let id = legacy_move_id(task);
                task.insert("move_id".into(), id.as_str().into());
            }
            if !task.contains_key("ownership_log") {
                let claim = task
                    .get("ownership_marker")
                    .and_then(Value::as_str)
                    .and_then(loopflow_storage::sqlite::task_ownership::parse_marker);
                task.insert(
                    "ownership_log".into(),
                    serde_json::to_value(claim.as_slice())?,
                );
            }
            task.entry("open_at").or_insert(Value::Null);
            // Only the old "delivery" shape implies direct Task ownership.
            let task_id = task.get("task_id").cloned();
            let steers = task.entry("steers").or_insert(serde_json::json!([]));
            if let (Some(task_id), Value::Array(steers)) = (task_id, steers) {
                for steer in steers.iter_mut().filter_map(Value::as_object_mut) {
                    if steer.contains_key("delivery_mode") || steer.contains_key("work_id") {
                        continue;
                    }
                    if let Some(mode) = steer.remove("delivery") {
                        steer.insert("delivery_mode".into(), mode);
                        steer.insert("work_id".into(), task_id.clone());
                    }
                }
            }
        }
        Ok(serde_json::from_value(wire)?)
    }
}

fn legacy_move_id(task: &serde_json::Map<String, Value>) -> MoveId {
    let task_id = task.get("task_id").and_then(Value::as_str).unwrap_or("");
    let marker = task
        .get("ownership_marker")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut name = Vec::with_capacity(12 + task_id.len() + marker.len() + 2);
    name.extend_from_slice(b"legacy-move\0");
    name.extend_from_slice(task_id.as_bytes());
    name.push(0);
    name.extend_from_slice(marker.as_bytes());
    let uuid = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, &name);
    MoveId::parse(&format!("move_{}", uuid.simple())).expect("UUIDv5 formats a valid MoveId")
}

/// The target's reply to `lf session receive --receipt`: the exact
/// [`ArrivalReceipt`] plus whether the caller should resume a stopped Run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveReceipt {
    #[serde(flatten)]
    pub receipt: ArrivalReceipt,
    pub continue_stopped: bool,
}

impl MoveReceipt {
    /// Read a receiver's reply, accepting a bare 5-key [`ArrivalReceipt`] from
    /// a released receiver without `continue_stopped`.
    /// LOO-1233 removes the legacy fallback after released receivers drain.
    pub fn decode(bytes: &[u8]) -> Result<(ArrivalReceipt, Option<bool>)> {
        let wire: Value = serde_json::from_slice(bytes)?;
        if wire
            .as_object()
            .is_some_and(|object| object.contains_key("continue_stopped"))
        {
            let reply: Self = serde_json::from_value(wire)?;
            return Ok((reply.receipt, Some(reply.continue_stopped)));
        }
        let receipt: ArrivalReceipt = serde_json::from_value(wire)?;
        Ok((receipt, None))
    }
}

/// What a Task carries beyond its conversation and branch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovedTask {
    pub task_id: WorkId,
    /// The move this packet belongs to; its arrival receipt names it, and
    /// only that receipt settles the move where it was sent from.
    pub move_id: MoveId,
    pub identifier: String,
    /// The move claim and all predecessors its writer saw, in order.
    pub ownership_log: Vec<TaskOwnershipEntry>,
    /// The final claim for released receivers (LOO-1233).
    pub ownership_marker: String,
    /// Absent before the Task takes up a Graph.
    pub graph: Option<TaskGraphRecord>,
    /// The Task's auto mark. Absent when nobody set one, and from a released
    /// sender, whose Task arrives with none.
    pub auto: Option<loopflow_storage::sqlite::Auto>,
    pub paused: Option<loopflow_storage::sqlite::task_pause::TaskPause>,
    /// When the Task was opened to a person; absent while it is closed, and
    /// from a released sender, whose Task arrives closed.
    pub open_at: Option<i64>,
    /// Unread Task, ancestor Wave and repository direction with its original owner.
    pub steers: Vec<loopflow_storage::steer::PendingSteer>,
    /// Absent unless the move stopped a running Graph, which continues where
    /// the Task arrives.
    pub stopped: Option<StoppedGraph>,
    /// Auto on, as a released receiver reads it: its Task ships there.
    /// Receivers read `auto`; LOO-971 deletes the key.
    pub approval: Option<ReleasedShipApproval>,
}

/// The approval a released receiver takes in; it names no Process here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasedShipApproval {
    pub at: i64,
    pub by: Option<loopflow_model::id::LfProcessId>,
    pub session: Option<LfSessionId>,
}

/// A Graph the move stopped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoppedGraph {
    /// The step it was running, which runs again from the checkpoint; absent
    /// when no step was running, so the run starts again where it began.
    pub step: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovedSession {
    pub id: LfSessionId,
    pub title: String,
    pub title_source: TitleSource,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// The Wave or repository whose ongoing conversation this is.
    pub primary: Option<MovedPrimary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MovedPrimary {
    Repository,
    Wave { wave_id: WorkId },
}

/// A pushed commit and the working notes Git leaves in its checkout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovedCheckout {
    pub repository_id: RepositoryId,
    /// Where a Machine without a checkout of the repository clones it from.
    pub origin: String,
    pub branch: String,
    pub commit: String,
    /// Null when a released sender carried its notes on the pushed branch. Paths are relative to scratch.
    #[serde(deserialize_with = "Option::deserialize")]
    pub scratch: Option<Vec<MovedFile>>,
}

/// The provider's own transcript, file by file. Claude's paths are relative to
/// its project directory, which is named for the checkout; Codex's to its home.
/// Empty for a harness whose transcript does not move (Antigravity, OpenCode,
/// Pi): the receiver seeds a fresh conversation from `log`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovedHistory {
    pub agent_session_id: AgentSessionId,
    pub files: Vec<MovedFile>,
    /// The conversation as plain text, for a Machine whose provider cannot
    /// read these files.
    pub log: String,
}

/// Commit and push the Session's branch, stop its agent, read its transcript
/// and complete it here as moved to `to`. Repeating it after a failed receive
/// reads the same Session again. A Task's conversation moves only with its
/// Task, so it sends the Task.
pub async fn send(store: &SharedStore, id: &str, to: &MachineId) -> Result<Move> {
    let session = session_by_id(store, id)
        .await?
        .ok_or_else(|| session_not_found(id))?;
    if let Some(task) = conversation_task(&store.sqlite, &session.id)? {
        return send_task(store, &task, to, Some(session.id.as_str())).await;
    }
    let name = &session.title;
    let root = crate::git::worktree_root(&session.cwd).map_err(|_| {
        anyhow!(
            "Session {name} runs outside a repository ({}); only a conversation in a Git checkout moves",
            session.cwd.display()
        )
    })?;
    refuse_mid_operation(&root, name)?;
    let checkout = checkpoint(&store.sqlite, &root, name, to)?;
    let (moved, history) = take(
        store,
        &session,
        Departure::Machine {
            machine: to.clone(),
            task: None,
        },
    )?;
    store.sqlite.complete_moved_session(&session.id, to)?;
    Ok(Move {
        from_machine_id: crate::store::machines::local_machine(&store.sqlite)?.id,
        session: Some(moved),
        checkout: Some(checkout),
        history,
        task: None,
    })
}

/// The Task whose conversation `session` is: the Task it is the primary
/// Session of, else the one Task it belongs to.
pub fn conversation_task(store: &SqliteStore, session: &str) -> Result<Option<WorkId>> {
    if let Some(PrimaryScope::Task(task)) = store.primary_scope(session)? {
        return Ok(Some(task));
    }
    Ok(store.session_task(session)?)
}

/// Where the conversation runs if it moved or its Task runs elsewhere.
pub fn other_machine(store: &SqliteStore, id: &str) -> Result<Option<MachineId>> {
    Ok(match conversation_task(store, id)? {
        Some(task) => {
            let owner = crate::store::ownership::task_execution_route(store, &task)?.machine_id;
            (owner != crate::store::machines::local_machine(store)?.id).then_some(owner)
        }
        None => store.session_moved_to(id)?,
    })
}

/// Claim the Task for `to`, then stop its Graph, commit and push its
/// worktree and take `conversation` (the Task's own conversation when `None`).
/// From its claim until it is sent the move is leaving: a repeat naming the
/// same Machine carries on from there, with the Graph it stopped. A failure
/// in those steps hands it back here. The move is recorded as sent before it
/// returns, so a repeat returns what was sent, even when the first reply never
/// reached the caller.
pub async fn send_task(
    store: &SharedStore,
    work: &WorkId,
    to: &MachineId,
    conversation: Option<&str>,
) -> Result<Move> {
    let task = require_task(store, work).await?;
    let name = &task.identifier;
    let cleanup = crate::ops::task::pause::cleanup_lock(&task.id)?;
    let moving = store.sqlite.task_move_in_flight(&task.id)?;
    if let Some(MoveInFlight {
        to_machine_id,
        stage: MoveStage::Sent { packet },
        ..
    }) = &moving
    {
        if to_machine_id == to {
            let mut moved = Move::decode(packet.as_bytes()).context("read the sent move")?;
            // The store has the full history even for a saved marker-only packet.
            if let Some(sent) = &mut moved.task {
                sent.ownership_log = store.sqlite.saved_task_ownership(&task.id)?.1.log;
            }
            if let Some(session) = &moved.session {
                store
                    .sqlite
                    .complete_task_conversation(&session.id, &task.id)?;
            }
            return Ok(moved);
        }
    }
    let worktree = task.worktree.clone().filter(|path| path.exists());
    if let Some(root) = &worktree {
        refuse_mid_operation(root, name)?;
    }
    // Owned by `to` from here, so nothing on this Machine (recovery carrying
    // a dead run again, a run waiting out a limit) starts the Task again while
    // the move stops it. If it cannot leave, it is handed back.
    let (claim, stopped) = match moving {
        Some(MoveInFlight {
            to_machine_id,
            stage: MoveStage::Leaving { claim_id, stopped },
            ..
        }) if &to_machine_id == to => {
            let claim = store
                .sqlite
                .saved_task_ownership(&task.id)?
                .1
                .log
                .into_iter()
                .find(|entry| entry.id == claim_id)
                .ok_or_else(|| anyhow!("{name}'s move claim {claim_id} is gone"))?;
            let stopped = stopped
                .map(|stopped| serde_json::from_str(&stopped))
                .transpose()
                .context("read the stopped Graph")?;
            (claim, stopped)
        }
        Some(
            leaving @ MoveInFlight {
                stage: MoveStage::Leaving { .. },
                ..
            },
        ) => bail!(
            "{}",
            crate::ops::task_ownership::describe_move(&store.sqlite, name, &leaving)?
        ),
        _ => {
            let _admission = crate::ops::task::pause::admission(&task.id)?;
            (claim_for(&store.sqlite, &task, to)?, None)
        }
    };
    let move_id = store
        .sqlite
        .task_move_in_flight(&task.id)?
        .ok_or_else(|| anyhow!("{name}'s move is no longer leaving"))?
        .move_id;
    drop(cleanup); // Pause may still stop the source while its checkpoint is pushed.
    let (stopped, checkout, conversation, taken) =
        match leave(store, &task, worktree.as_deref(), to, conversation, stopped).await {
            Ok(left) => left,
            Err(error) => {
                crate::store::ownership::hand_back(&store.sqlite, &task.id, &claim)?;
                return Err(error);
            }
        };
    let (session, history) =
        taken.map_or((None, None), |(session, history)| (Some(session), history));
    // A pause on the sender either joins this packet or sees the sent move.
    let _cleanup = crate::ops::task::pause::cleanup_lock(&task.id)?;
    let auto = store.sqlite.task_auto(&task.id)?;
    let moved = Move {
        from_machine_id: crate::store::machines::local_machine(&store.sqlite)?.id,
        session,
        checkout,
        history,
        task: Some(MovedTask {
            task_id: task.id.clone(),
            move_id,
            identifier: task.identifier.clone(),
            ownership_log: store.sqlite.saved_task_ownership(&task.id)?.1.log,
            ownership_marker: loopflow_storage::sqlite::task_ownership::marker(&claim)?,
            graph: crate::store::task_work::task_graph_record(&store.sqlite, &task.id)?,
            paused: store.sqlite.task_pause(&task.id)?,
            open_at: store.sqlite.task_open_at(&task.id)?,
            steers: store.sqlite.pending_task_steers(&task.id)?,
            auto: auto.clone(),
            stopped,
            approval: auto
                .filter(|mark| mark.state == loopflow_storage::sqlite::AutoState::On)
                .map(|mark| ReleasedShipApproval {
                    at: mark.at,
                    by: None,
                    session: match mark.by {
                        crate::process::Starter::Session { id, .. } => Some(id),
                        _ => None,
                    },
                }),
        }),
    };
    store
        .sqlite
        .record_move_sent(&task.id, &serde_json::to_string(&moved)?)?;
    if let Some(session) = &conversation {
        store
            .sqlite
            .complete_task_conversation(&session.id, &task.id)?;
    }
    Ok(moved)
}

/// The target's receipt for a move this Machine sent: that move, and only
/// that one, is no longer in flight.
pub fn sent_task_arrived(store: &SharedStore, receipt: &ArrivalReceipt) -> Result<()> {
    store.sqlite.record_move_arrived(receipt)?;
    Ok(())
}

type Left = (
    Option<StoppedGraph>,
    Option<MovedCheckout>,
    Option<LfSession>,
    Option<(MovedSession, Option<MovedHistory>)>,
);

/// What leaves with the Task: its stopped Graph, its pushed checkpoint and
/// its stopped conversation, `conversation` or else the Task's own. A Graph
/// stopped by an earlier attempt of this move is `stopped`: nothing of it is
/// left running to stop again.
async fn leave(
    store: &SharedStore,
    task: &Task,
    worktree: Option<&Path>,
    to: &MachineId,
    conversation: Option<&str>,
    stopped: Option<StoppedGraph>,
) -> Result<Left> {
    let name = &task.identifier;
    let stopped = match stop_graphs(store, task).await? {
        Some(now) => {
            store
                .sqlite
                .record_move_stopped(&task.id, &serde_json::to_string(&now)?)?;
            Some(now)
        }
        None => stopped,
    };
    let checkout = worktree
        .map(|root| checkpoint(&store.sqlite, root, name, to))
        .transpose()?;
    let conversation = match conversation {
        Some(id) => Some(
            session_by_id(store, id)
                .await?
                .ok_or_else(|| session_not_found(id))?,
        ),
        None => crate::ops::session::primary::task_conversation(store, &task.id).await?,
    };
    let taken = match conversation.as_ref() {
        Some(session) => {
            await_provider_identity(&store.sqlite, &session.id).await?;
            Some(take(
                store,
                session,
                Departure::Machine {
                    machine: to.clone(),
                    task: Some(task.id.clone()),
                },
            )?)
        }
        None => None,
    };
    Ok((stopped, checkout, conversation, taken))
}

/// A conversation checked out moments ago may still be launching: its
/// attachment exists, but its provider has not recorded a PID. Give it the
/// owner's bind time so the stop meets a provider, or an attempt that ended.
async fn await_provider_identity(store: &SqliteStore, session: &str) -> Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let starting = store
            .session_attachment(session)?
            .is_some_and(|attachment| {
                crate::process::os_process::agent_evidence(store, &attachment.agent_process_id)
                    == ProcessIdentityEvidence::Unknown
            });
        if !starting || std::time::Instant::now() >= deadline {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// The Session as it leaves: its agent stopped, its transcript read.
fn take(
    store: &SharedStore,
    session: &LfSession,
    departure: Departure,
) -> Result<(MovedSession, Option<MovedHistory>)> {
    crate::harness::agent_process::stop_session_agent(&store.sqlite, &session.id, departure)?;
    let history = history(&store.sqlite, session)?;
    let primary = match store.sqlite.primary_scope(&session.id)? {
        Some(PrimaryScope::Repository(_)) => Some(MovedPrimary::Repository),
        Some(PrimaryScope::Named(work)) => Some(MovedPrimary::Wave { wave_id: work }),
        _ => None,
    };
    Ok((
        MovedSession {
            id: session.id.clone(),
            title: session.title.clone(),
            title_source: session.title_source,
            provider: session.provider.clone(),
            model: session.model.clone(),
            primary,
        },
        history,
    ))
}

/// The claim naming `to`, written here with the move leaving: this Machine's
/// claim moves there. An unowned Task is claimed first; one `to` already owns
/// has nothing to send.
fn claim_for(store: &SqliteStore, task: &Task, to: &MachineId) -> Result<TaskOwnershipEntry> {
    let owner = crate::store::ownership::task_ownership(store, &task.id)?
        .owner
        .and_then(|owner| owner.machine.id);
    if owner.as_ref() == Some(to) {
        bail!("{} already runs on {to}", task.identifier);
    }
    Ok(crate::store::ownership::begin_task_move(
        store, &task.id, to,
    )?)
}

/// Interrupt the Task so nothing starts again, then end each Graph still
/// running and the recorded step Processes it started. Each is signalled
/// only once its pid is proven to be that recorded Process. Returns the
/// stopped Graph, if one was running.
pub(in crate::ops) async fn stop_graphs(
    store: &SharedStore,
    task: &Task,
) -> Result<Option<StoppedGraph>> {
    let is_live = |pid: u32, birth: i64| {
        crate::process::os_process::process_identity_evidence(pid, birth)
            == ProcessIdentityEvidence::Live
    };
    let live = |run: &Execution| {
        crate::process::RecordedProcess::from(run).evidence() == ProcessIdentityEvidence::Live
    };
    let graphs: Vec<_> = store.sqlite.open_task_graphs(&task.id)?;
    let mut step = graphs.iter().find_map(|graph| {
        graph
            .latest()
            .filter(|step| live(&step.run))
            .map(|step| step.label(&graph.compiled))
    });
    let processes: Vec<(loopflow_model::id::LfProcessId, u32, i64)> = graphs
        .into_iter()
        .flat_map(|graph| {
            std::iter::once(graph.run).chain(graph.steps.into_iter().map(|step| step.run))
        })
        .filter(|process| live(process))
        .filter_map(|process| {
            process
                .pid
                .zip(process.os_started_at)
                .map(|(pid, birth)| (process.id, pid, birth))
        })
        .collect();
    if processes.is_empty() {
        return Ok(None);
    }
    if step.is_none() {
        if let Some(row) = crate::store::task_work::task_graph_row(&store.sqlite, &task.id)? {
            if row.evidence == ProcessIdentityEvidence::Live {
                step = row
                    .run
                    .map(|(cursor, _)| row.graph.step_name_of(&cursor).unwrap_or(row.step));
            }
        }
    }
    store.append_interrupt(&task.id).await?;
    for &(_, pid, birth) in &processes {
        if is_live(pid, birth) {
            // SAFETY: the pid was just proven to be the recorded Process.
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let running: Vec<String> = processes
            .iter()
            .filter(|&&(_, pid, birth)| is_live(pid, birth))
            .map(|(id, _, _)| id.to_string())
            .collect();
        if running.is_empty() {
            return Ok(Some(StoppedGraph { step }));
        }
        if std::time::Instant::now() >= deadline {
            bail!(
                "{}'s Graph did not stop ({})",
                task.identifier,
                running.join(", ")
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

fn refuse_mid_operation(root: &Path, name: &str) -> Result<()> {
    if let Some(state) = crate::git::intervention_state(root)? {
        bail!("{name}'s worktree is mid-{state}; finish or abort the {state}, then move it");
    }
    Ok(())
}

pub(in crate::ops) fn push_checkpoint(root: &Path, branch: &str, message: &str) -> Result<()> {
    crate::git::stage_all(root)?;
    if crate::git::has_staged_changes(root, &|_| {})? {
        crate::git::commit(root, message, &|_| {})?;
    }
    crate::git::push_with_upstream(root, "origin", branch)?;
    Ok(())
}

/// Bring the checkout's code to the remote: commit what is uncommitted and push
/// its branch. The default branch is never committed to or pushed; it moves
/// only when clean.
fn checkpoint(
    store: &SqliteStore,
    root: &Path,
    name: &str,
    to: &MachineId,
) -> Result<MovedCheckout> {
    let branch = crate::git::current_branch(root)?.ok_or_else(|| {
        anyhow!("{name}'s worktree has no branch checked out; check one out, then move it")
    })?;
    crate::git::scratch::exclude(root)?;
    if branch == crate::git::get_default_branch(root)? {
        anyhow::ensure!(
            crate::git::is_clean(root)?,
            "{name}'s checkout has uncommitted work on {branch}; move it to a branch first"
        );
    } else {
        push_checkpoint(root, &branch, &format!("Move {name} to {to}"))
            .with_context(|| format!("push {branch} before moving {name}"))?;
        crate::git::scratch::back_up(root);
    }
    let canonical = crate::repository::discover(root)?;
    let repository = store
        .repository_id(&canonical.to_string())?
        .ok_or_else(|| {
            anyhow!("repository identity unavailable; run `lf repo identity` in {canonical}")
        })?;
    MovedCheckout::read(
        root,
        repository,
        branch,
        crate::git::scratch::read_scratch(root)?,
    )
}

impl MovedCheckout {
    pub(crate) fn read(
        root: &Path,
        repository_id: RepositoryId,
        branch: String,
        scratch: Vec<MovedFile>,
    ) -> Result<Self> {
        Ok(Self {
            repository_id,
            origin: crate::git::git_stdout(root, &["remote", "get-url", "origin"])?
                .trim()
                .to_string(),
            branch,
            commit: crate::git::rev_parse(root, "HEAD")?,
            scratch: Some(scratch),
        })
    }
}

fn history(store: &SqliteStore, session: &LfSession) -> Result<Option<MovedHistory>> {
    let Some(key) = session.artifact_key.as_deref() else {
        return Ok(None);
    };
    let Some(reference) = store.input_provider_session(key)? else {
        return Ok(None);
    };
    let named = session.provider.as_deref().unwrap_or_default();
    let Some(harness) = HarnessKind::parse(named) else {
        bail!(
            "Session {} runs on {}, whose conversations do not move between Machines",
            session.id,
            session.provider.as_deref().unwrap_or("an unknown provider")
        );
    };
    let log = || crate::ops::session::conversation_log::read(store, session);
    let Ok(provider) = named.parse::<Provider>() else {
        // No provider here can take this harness's transcript files: the
        // receiver starts a fresh conversation from the log.
        return Ok(Some(MovedHistory {
            agent_session_id: reference.agent_session,
            files: Vec::new(),
            log: log()?,
        }));
    };
    let thread = reference.agent_session;
    let located = crate::transcript::locate(store, harness, &thread, &session.cwd)?;
    let (path, home) = match located {
        Located::Found {
            source: Source::File(path),
            home: Some(home),
        } => (path, home),
        Located::Found { .. } => bail!("{provider} conversation {thread} has no transcript file"),
        Located::Gone(gap) => bail!(
            "the {provider} transcript of Session {} ({thread}) is unavailable ({gap:?}); nothing moved",
            session.id
        ),
    };
    let base = match provider {
        Provider::Claude => path
            .parent()
            .expect("a Claude transcript is in its project directory")
            .to_path_buf(),
        _ => home,
    };
    let mut files = vec![MovedFile::read(&base, &path)?];
    let sibling = path.with_extension("");
    if provider == Provider::Claude && sibling.is_dir() {
        read_tree(&base, &sibling, &mut files)?;
    }
    Ok(Some(MovedHistory {
        agent_session_id: thread,
        files,
        log: log()?,
    }))
}

fn read_tree(base: &Path, dir: &Path, files: &mut Vec<MovedFile>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            read_tree(base, &path, files)?;
        } else {
            files.push(MovedFile::read(base, &path)?);
        }
    }
    Ok(())
}

/// The Task a move carries: saved here, else fetched from the tracker of
/// `main`, the repository it arrives in.
pub async fn arriving_task(
    store: &SharedStore,
    main: &Path,
    task: &WorkId,
    identifier: &str,
) -> Result<Task> {
    let find = async || -> Result<Option<Task>> {
        if let Some(saved) = store.get_task(task).await? {
            return Ok(Some(saved));
        }
        Ok(crate::ops::planning_sync::find_task(
            store,
            &main.to_string_lossy(),
            identifier,
        )?)
    };
    let mut found = find().await?;
    if found.is_none() && super::sync_remote_hub(store, main).await {
        found = find().await?;
    }
    let arriving = match found {
        Some(task) => task,
        None => {
            crate::ops::task::fetch_from_tracker(
                main,
                identifier,
                crate::ops::linear::LinearRefresh::Auto,
            )
            .await?
        }
    };
    anyhow::ensure!(
        arriving.id == *task,
        "{identifier} in {} is Task {}, not the moving Task {task}",
        main.display(),
        arriving.id
    );
    Ok(arriving)
}

/// What arrived here: the Session, when one moved, and the receipt for a
/// moved Task, which settles its move where it was sent from.
#[derive(Debug)]
pub struct Received {
    pub session: Option<LfSession>,
    pub receipt: Option<MoveReceipt>,
}

/// Check out the moved branch in a worktree of this repository, admit the
/// same Session there and place its transcript where its provider resumes it.
/// For a moved Task, filesystem staging (worktree, scratch, and transcript
/// files) runs first with zero SQLite writes, Session admission runs next, and
/// ownership, Workspace placement, Run, steers, pause/auto/open state, and the
/// arrival receipt commit together in one SQLite transaction.
pub async fn receive(store: &SharedStore, moved: Move) -> Result<Received> {
    let Some(moved_task) = moved.task.as_ref() else {
        return Ok(Received {
            session: receive_session_only(store, moved).await?,
            receipt: None,
        });
    };
    let (task_id, move_id) = (moved_task.task_id.clone(), moved_task.move_id.clone());
    let _cleanup = crate::ops::task::pause::cleanup_lock(&task_id)?;
    // After a lost reply the Task may already have run here.
    // Acknowledge the original arrival without reapplying its settings.
    if let Some(receipt) = store.sqlite.move_arrival(&move_id)? {
        let session = match &moved.session {
            Some(session) => store.session(&session.id).await?,
            None => None,
        };
        let continue_stopped = should_continue_stopped(&store.sqlite, moved_task, None)?;
        return Ok(Received {
            session,
            receipt: Some(MoveReceipt {
                receipt,
                continue_stopped,
            }),
        });
    }

    let repo = repository(store, &moved).await?;
    let main = crate::git::worktrees::main_repo_root(&repo)?;
    let existing_task = arriving_task(store, &main, &task_id, &moved_task.identifier).await?;

    // Phase 1: Pure filesystem staging (zero SQLite writes).
    let staged_checkout = match &moved.checkout {
        Some(checkout) => {
            let source = crate::ops::task::remote::TaskSource {
                branch: checkout.branch.clone(),
                commit: checkout.commit.clone(),
                task_id: moved_task.task_id.clone(),
                identifier: moved_task.identifier.clone(),
            };
            let staged =
                crate::ops::task::stage_moved_task_checkout(store, &main, &existing_task, &source)
                    .await?;
            if let Some(scratch) = &checkout.scratch {
                crate::git::scratch::write_scratch(&staged.worktree, scratch)?;
            }
            Some(staged)
        }
        None => None,
    };
    let session_target = match (&moved.session, &staged_checkout, &existing_task.worktree) {
        (Some(moved_session), Some(staged), _) => Some((moved_session, staged.worktree.as_path())),
        (Some(moved_session), None, Some(worktree)) => Some((moved_session, worktree.as_path())),
        (Some(_), None, None) => {
            bail!(
                "Task {} arrived without a checkout",
                existing_task.identifier
            )
        }
        (None, _, _) => None,
    };
    let placed_provider = match session_target {
        Some((moved_session, cwd)) => stage_transcript_files(
            &store.sqlite,
            moved_session.provider.as_deref(),
            moved.history.as_ref(),
            cwd,
        )?,
        None => None,
    };

    // Phase 2: Idempotent Session admission + provider conversation/log setup.
    // Must precede receipt commit so primary-session conflicts fail cleanly.
    let session = match session_target {
        Some((moved_session, cwd)) => Some(
            admit_session(
                store,
                moved_session,
                Some(&existing_task),
                cwd,
                moved.history.as_ref(),
                placed_provider,
            )
            .await?,
        ),
        None => None,
    };

    // Phase 3: Single atomic SQLite arrival commit.
    let saved_graph = moved_task
        .graph
        .as_ref()
        .map(crate::store::task_work::saved_graph_record)
        .transpose()?;
    let current_process = crate::journal::current_lf_process_id();
    let arrival = crate::store::ownership::arrive_moved_task(
        &store.sqlite,
        &loopflow_storage::sqlite::work_moves::MovedTaskArrival {
            task: &moved_task.task_id,
            move_id: &moved_task.move_id,
            from: &moved.from_machine_id,
            ownership_log: &moved_task.ownership_log,
            checkout: staged_checkout
                .as_ref()
                .map(crate::ops::task::StagedMovedCheckout::commit),
            paused: moved_task.paused.as_ref(),
            auto: moved_task.auto.as_ref(),
            open_at: moved_task.open_at,
            steers: &moved_task.steers,
            graph: saved_graph.as_ref(),
            by: current_process.as_ref(),
        },
    )?;
    if !arrival.already_arrived
        && staged_checkout
            .as_ref()
            .is_some_and(crate::ops::task::StagedMovedCheckout::is_new_placement)
    {
        crate::ops::task_ownership::assert_assignee(
            &store.sqlite,
            &main,
            &moved_task.task_id,
            crate::ops::planning_sync::save_deadline(),
        )
        .await;
    }
    let continue_stopped =
        should_continue_stopped(&store.sqlite, moved_task, saved_graph.as_ref())?;
    Ok(Received {
        session,
        receipt: Some(MoveReceipt {
            receipt: arrival.receipt,
            continue_stopped,
        }),
    })
}

fn should_continue_stopped(
    store: &SqliteStore,
    moved_task: &MovedTask,
    saved_graph: Option<&loopflow_storage::sqlite::task_work::SavedTaskGraphRecord>,
) -> Result<bool> {
    if moved_task.paused.is_some() || moved_task.stopped.is_none() {
        return Ok(false);
    }
    let Some(graph) = &moved_task.graph else {
        return Ok(false);
    };
    let owned;
    let saved = match saved_graph {
        Some(saved) => saved,
        None => {
            owned = crate::store::task_work::saved_graph_record(graph)?;
            &owned
        }
    };
    Ok(store.moved_run_awaiting_continuation(&moved_task.task_id, &moved_task.move_id, saved)?)
}

async fn receive_session_only(store: &SharedStore, moved: Move) -> Result<Option<LfSession>> {
    let repo = repository(store, &moved).await?;
    let main = crate::git::worktrees::main_repo_root(&repo)?;
    let Some(moved_session) = &moved.session else {
        return Ok(None);
    };
    let Some(checkout) = &moved.checkout else {
        bail!("Session {} moved without its checkout", moved_session.id);
    };
    let sqlite = store.sqlite.clone();
    let checkout = checkout.clone();
    let cwd = crate::journal::request::spawn_blocking(move || check_out(&sqlite, &main, &checkout))
        .await??;
    let placed_provider = stage_transcript_files(
        &store.sqlite,
        moved_session.provider.as_deref(),
        moved.history.as_ref(),
        &cwd,
    )?;
    admit_session(
        store,
        moved_session,
        None,
        &cwd,
        moved.history.as_ref(),
        placed_provider,
    )
    .await
    .map(Some)
}

fn stage_transcript_files(
    store: &SqliteStore,
    provider: Option<&str>,
    history: Option<&MovedHistory>,
    cwd: &Path,
) -> Result<Option<Provider>> {
    let (Some(provider), Some(history)) = (provider, history) else {
        return Ok(None);
    };
    let Some(harness) = HarnessKind::parse(provider) else {
        bail!("unknown provider {provider}");
    };
    match provider.parse::<Provider>() {
        Ok(native) => {
            let home =
                crate::transcript::conversation_home(store, native, &history.agent_session_id)?
                    .unwrap_or_else(|| crate::transcript::native_home(native));
            let base = match native {
                Provider::Claude => loopflow_harness::transcript::live::claude_project(&home, cwd),
                _ => home,
            };
            for file in &history.files {
                file.write(&base)?;
            }
            Ok(readable(harness, &base, &history.files).then_some(native))
        }
        Err(_) => Ok(None),
    }
}

async fn admit_session(
    store: &SharedStore,
    moved_session: &MovedSession,
    task: Option<&Task>,
    cwd: &Path,
    history: Option<&MovedHistory>,
    placed_provider: Option<Provider>,
) -> Result<LfSession> {
    let canonical = crate::repository::discover(cwd)?;
    let session = admit(store, moved_session, task, cwd, &canonical).await?;
    let (Some(history), Some(provider)) = (history, moved_session.provider.as_deref()) else {
        return Ok(session);
    };
    let Some(native) = placed_provider else {
        // This Machine's provider cannot read the transcript, or the harness
        // keeps none that moves: a fresh conversation starts from its log.
        let request =
            crate::ops::session::conversation_log::continue_from(&session, provider, &history.log)?;
        let mut next = session;
        next.skill = None;
        next.request = Some(request);
        return crate::ops::session::append_input(store, next).await;
    };
    provider_conversation::select(
        store,
        &session,
        native,
        history.agent_session_id.as_str(),
        None,
    )
    .await
}

/// This Machine's checkout of the moved repository.
async fn repository(store: &SharedStore, moved: &Move) -> Result<PathBuf> {
    let repository = match (&moved.checkout, &moved.task) {
        (Some(checkout), _) => checkout.repository_id.clone(),
        (None, Some(task)) => {
            store
                .get_task(&task.task_id)
                .await?
                .ok_or_else(|| {
                    anyhow!(
                        "Task {} moved without a checkout and is unknown here",
                        task.identifier
                    )
                })?
                .repository_id
        }
        (None, None) => bail!("the move names neither a checkout nor a Task"),
    };
    let origin = moved
        .checkout
        .as_ref()
        .map(|checkout| checkout.origin.as_str());
    crate::repository::location::checkout_of(&store.sqlite, &repository, origin)
}

/// Whether the placed transcript reads as turns here. A provider version this
/// Machine's reader does not know yields none.
fn readable(harness: HarnessKind, base: &Path, files: &[MovedFile]) -> bool {
    files.first().is_some_and(|file| {
        loopflow_harness::transcript::read(harness, &Source::File(base.join(&file.path)))
            .is_ok_and(|turns| !turns.is_empty())
    })
}

/// The worktree holding `checkout.branch` at `checkout.commit` or later:
/// the main checkout for the default branch, else the branch's worktree,
/// created from origin when there is none.
pub(crate) fn check_out(
    store: &loopflow_storage::sqlite::SqliteStore,
    main: &Path,
    checkout: &MovedCheckout,
) -> Result<PathBuf> {
    let path = crate::ops::workspace::place_moved(
        store,
        main,
        &checkout.repository_id,
        &checkout.branch,
        &checkout.commit,
    )?;
    if let Some(scratch) = &checkout.scratch {
        crate::git::scratch::write_scratch(&path, scratch)?;
    }
    Ok(path)
}

/// The moved Session here, open in `cwd`: the row it left, reopened, or a new
/// row with its identity. A moved Task's Session is its conversation here.
async fn admit(
    store: &SharedStore,
    moved: &MovedSession,
    task: Option<&Task>,
    cwd: &Path,
    repo: &CanonicalRepo,
) -> Result<LfSession> {
    if store.session(&moved.id).await?.is_some() {
        store.sqlite.reopen_moved_session(&moved.id, cwd)?;
        return store
            .session(&moved.id)
            .await?
            .ok_or_else(|| session_not_found(&moved.id));
    }
    let session = LfSession {
        captured: None,
        id: moved.id.clone(),
        artifact_key: Some(crate::session_record::new_artifact_key()),
        caller_artifact_key: None,
        input_published: false,
        cwd: cwd.to_path_buf(),
        skill: None,
        provider: moved.provider.clone(),
        model: moved.model.clone(),
        node: None,
        iterations: None,
        task_id: task.map(|task| task.id.clone()),
        wave_id: task.and_then(|task| task.wave_id.clone()),
        graph_lf_process_id: None,
        bound_at: None,
        interactive: true,
        repo: Some(repo.to_string()),
        title: moved.title.clone(),
        title_source: moved.title_source,
        request: None,
        completed_at: None,
        created_at: loopflow_storage::rows::now_unix(),
    };
    let scope = match (&moved.primary, task) {
        (_, Some(task)) => PrimaryScope::Task(task.id.clone()),
        (None, None) => return Ok(store.create_session(session).await?),
        (Some(MovedPrimary::Repository), None) => PrimaryScope::Repository(repo.clone()),
        (Some(MovedPrimary::Wave { wave_id }), None) => PrimaryScope::Named(wave_id.clone()),
    };
    let admitted = store.ensure_primary_session(&scope, session).await?;
    anyhow::ensure!(
        admitted.id == moved.id,
        "this Machine already runs its own Session {} for that scope; complete it, then move again",
        admitted.id
    );
    Ok(admitted)
}

#[cfg(test)]
mod tests {
    use super::Move;
    use serde_json::Value;

    const FIXTURE: &str = include_str!("../../../../../tests/fixtures/dto/move.json");

    #[test]
    fn a_move_round_trips_and_requires_its_source() {
        let moved: Move = serde_json::from_str(FIXTURE).unwrap();
        assert_eq!(
            serde_json::from_str::<Move>(&serde_json::to_string(&moved).unwrap()).unwrap(),
            moved
        );
        let scratch = moved.checkout.as_ref().unwrap().scratch.as_ref().unwrap();
        assert_eq!(scratch[0].path, "plan.md");
        assert_eq!(scratch[0].bytes().unwrap(), b"# Plan\n");

        let mut missing_scratch: Value = serde_json::from_str(FIXTURE).unwrap();
        missing_scratch["checkout"]
            .as_object_mut()
            .unwrap()
            .remove("scratch");
        assert!(serde_json::from_value::<Move>(missing_scratch.clone()).is_err());
        let old = Move::decode(&serde_json::to_vec(&missing_scratch).unwrap()).unwrap();
        assert!(old.checkout.unwrap().scratch.is_none());
        let mut released: Value = serde_json::from_str(FIXTURE).unwrap();
        released["task"].as_object_mut().unwrap().remove("move_id");
        assert!(serde_json::from_value::<Move>(released.clone()).is_err());
        released["task"].as_object_mut().unwrap().remove("open_at");
        released["task"].as_object_mut().unwrap().remove("steers");
        let minted = Move::decode(&serde_json::to_vec(&released).unwrap())
            .unwrap()
            .task
            .unwrap();
        assert_ne!(minted.move_id, moved.task.as_ref().unwrap().move_id);
        assert!(minted.open_at.is_none() && minted.steers.is_empty());
        let task = moved.task.unwrap();
        assert_eq!(task.steers[0].work_id, task.task_id);
        assert_eq!(
            task.steers[1].work_id.as_str(),
            "0199a213-81c0-7800-8aa1-bbab2a035a54"
        );
        assert_eq!(task.open_at, Some(1767225600));
        assert_eq!(
            task.steers[0].delivery,
            loopflow_storage::steer::SteerDeliveryMode::AfterTurn
        );
        assert_eq!(task.graph.unwrap().step, "explore");
        assert_eq!(task.stopped.unwrap().step.as_deref(), Some("implement"));
        let mut missing: Value = serde_json::from_str(FIXTURE).unwrap();
        missing.as_object_mut().unwrap().remove("from_machine_id");
        assert!(serde_json::from_value::<Move>(missing).is_err());
    }

    #[test]
    fn only_legacy_packets_infer_the_log_from_the_claim() {
        let mut wire: Value = serde_json::from_str(FIXTURE).unwrap();
        let task = wire["task"].as_object_mut().unwrap();
        let log = task.remove("ownership_log").unwrap();
        let bytes = serde_json::to_vec(&wire).unwrap();
        assert!(serde_json::from_slice::<Move>(&bytes).is_err());
        let old = Move::decode(&bytes).unwrap().task.unwrap();
        assert_eq!(serde_json::to_value(old.ownership_log).unwrap(), log);
        wire["task"]["ownership_log"] = Value::Null;
        assert!(Move::decode(&serde_json::to_vec(&wire).unwrap()).is_err());
    }

    #[test]
    fn only_legacy_task_steers_infer_their_owner() {
        let moved: Move = serde_json::from_str(FIXTURE).unwrap();
        let mut packet = serde_json::to_value(&moved).unwrap();
        let steers = packet["task"]["steers"].as_array_mut().unwrap();
        steers.truncate(1);
        let steer = steers[0].as_object_mut().unwrap();
        assert!(
            !steer.contains_key("delivery"),
            "a Task-only receiver must reject this packet"
        );
        steer.remove("work_id");
        let bytes = serde_json::to_vec(&packet).unwrap();
        assert!(serde_json::from_slice::<Move>(&bytes).is_err());
        assert!(Move::decode(&bytes).is_err());

        let old = packet["task"]["steers"][0].as_object_mut().unwrap();
        let mode = old.remove("delivery_mode").unwrap();
        old.insert("delivery".into(), mode);
        let bytes = serde_json::to_vec(&packet).unwrap();
        assert!(serde_json::from_slice::<Move>(&bytes).is_err());
        let task = Move::decode(&bytes).unwrap().task.unwrap();
        assert_eq!(task.steers, moved.task.unwrap().steers[..1]);
    }

    #[test]
    fn legacy_move_decode_derives_deterministic_valid_move_id() {
        let mut released: Value = serde_json::from_str(FIXTURE).unwrap();
        released["task"].as_object_mut().unwrap().remove("move_id");
        let bytes = serde_json::to_vec(&released).unwrap();
        let first = Move::decode(&bytes).unwrap().task.unwrap().move_id;
        let second = Move::decode(&bytes).unwrap().task.unwrap().move_id;
        assert_eq!(first, second);
        assert!(loopflow_model::durable::MoveId::parse(first.as_str()).is_ok());

        released["task"]["ownership_marker"] = Value::String("different-claim".into());
        let other = Move::decode(&serde_json::to_vec(&released).unwrap())
            .unwrap()
            .task
            .unwrap()
            .move_id;
        assert_ne!(first, other);
    }

    #[test]
    fn move_receipt_round_trips_and_decodes_legacy_five_key_receipt() {
        const RECEIPT_FIXTURE: &str =
            include_str!("../../../../../tests/fixtures/dto/move_receipt.json");
        let reply: super::MoveReceipt = serde_json::from_str(RECEIPT_FIXTURE).unwrap();
        let encoded = serde_json::to_vec(&reply).unwrap();
        assert_eq!(
            serde_json::from_slice::<super::MoveReceipt>(&encoded).unwrap(),
            reply
        );
        // Released callers decoding bare ArrivalReceipt ignore `continue_stopped`.
        assert_eq!(
            serde_json::from_slice::<super::ArrivalReceipt>(&encoded).unwrap(),
            reply.receipt
        );
        assert_eq!(
            super::MoveReceipt::decode(&encoded).unwrap(),
            (reply.receipt.clone(), Some(true))
        );

        // Bare 5-key ArrivalReceipt from a released receiver fails strict parsing
        // but decodes through `MoveReceipt::decode` with `continue_stopped: None`.
        let bare = serde_json::to_vec(&reply.receipt).unwrap();
        assert!(serde_json::from_slice::<super::MoveReceipt>(&bare).is_err());
        assert_eq!(
            super::MoveReceipt::decode(&bare).unwrap(),
            (reply.receipt.clone(), None)
        );

        // Malformed `continue_stopped` or missing ArrivalReceipt fields must fail.
        let mut null_flag: Value = serde_json::from_str(RECEIPT_FIXTURE).unwrap();
        null_flag["continue_stopped"] = Value::Null;
        assert!(super::MoveReceipt::decode(&serde_json::to_vec(&null_flag).unwrap()).is_err());

        let mut missing_move_id: Value = serde_json::from_slice(&bare).unwrap();
        missing_move_id.as_object_mut().unwrap().remove("move_id");
        assert!(
            super::MoveReceipt::decode(&serde_json::to_vec(&missing_move_id).unwrap()).is_err()
        );
    }

    #[tokio::test]
    async fn stop_graphs_stops_a_live_attempt_even_when_the_claim_names_no_process() {
        let home = tempfile::tempdir().unwrap();
        let sqlite = crate::store::opening::open_ephemeral(&home.path().join("store.db")).unwrap();
        let store: crate::store::SharedStore =
            std::sync::Arc::new(crate::store::Store::from_sqlite_for_test(sqlite));
        let repo = loopflow_storage::test_fixture::repository(&store.sqlite, "/repo");
        let task = store
            .sqlite
            .create_task(&loopflow_storage::work::task::NewTask {
                parent_task_id: None,
                id: loopflow_model::id::WorkId::new(),
                repository_id: repo,
                project_id: None,
                title: "Starting Run".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let skill = |name: &str| {
            serde_json::json!({
                "Skill": {
                    "skill": { "name": name },
                    "id": null,
                    "human": false,
                    "returns": null,
                    "sources": []
                }
            })
        };
        let graph: crate::task_graph::CapturedGraph = serde_json::from_value(serde_json::json!({
            "name": "proof",
            "steps": [skill("explore"), skill("implement")]
        }))
        .unwrap();
        let cursor = crate::graph::runner::ExecutionCursor {
            index: 1,
            ..Default::default()
        };
        let attempt_id = loopflow_model::id::LfProcessId::new();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        let birth = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        crate::store::task_work::place_moved_task_graph(
            &store.sqlite,
            &task.id,
            &crate::store::task_work::TaskGraphRecord {
                breakpoint: None,
                graph: graph.clone(),
                step: "explore".into(),
                run_start: Some(cursor),
            },
            None,
        )
        .unwrap();
        {
            let conn = store.sqlite.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO run_attempts(run_id,task_id,lf_process_id,graph,compiled,started_at,pid,os_started_at)
                 SELECT run_id,task_id,?5,'proof',?4,?3,?2,?3 FROM primary_runs WHERE task_id=?1",
                rusqlite::params![task.id.as_str(), pid, birth, serde_json::to_string(
                    &crate::graph::compiled::compile(&graph.name, &graph.steps)
                ).unwrap(), attempt_id],
            )
            .unwrap();
        }
        // A live pre-upgrade Graph can have a different ID from the cursor claim.
        let state = || {
            crate::ops::machine_state::execution(&store.sqlite, &task.id)
                .unwrap()
                .primary_run
                .unwrap()
                .state
        };
        assert_eq!(state(), loopflow_model::contract::RunState::Running);
        assert!(
            crate::ops::task_execution::open_graph_execution(&store.sqlite, &task.id)
                .unwrap()
                .is_some()
        );
        let stopped = super::stop_graphs(&store, &task).await.unwrap();
        let _ = child.wait();
        assert_eq!(state(), loopflow_model::contract::RunState::Interrupted);
        assert!(
            crate::ops::task::run_recovery::died_run(&store.sqlite, &task.id)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            stopped,
            Some(super::StoppedGraph {
                step: Some("implement".into()),
            })
        );
        assert_ne!(
            crate::process::os_process::process_identity_evidence(pid, birth),
            crate::store::ProcessIdentityEvidence::Live
        );
    }
}
