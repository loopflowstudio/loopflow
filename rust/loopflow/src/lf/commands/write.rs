//! Writes submitted by native clients to the Loopflow server. [`Write::run`]
//! calls the shared functions the CLI handlers call and returns the value the
//! CLI prints with `--json`; the carrier owns its trace. A write for a Task or
//! Session another Machine runs goes to that Machine's server as this same
//! value, over SSH, with the [`Sender`] it runs with there.

use std::path::{Path, PathBuf};

use super::desktop::TileEdit;
use super::memory::{self, Change as MemoryChange, MemorySaved, Target as MemoryTarget};
use anyhow::{anyhow, Context};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use loopflow_execution::engine::steer::{
    SteerDelivery, SteerDeliveryContext, SteerReached, SteerReceipt,
};
use loopflow_execution::engine::task;
use loopflow_execution::engine::{launch, Error, ErrorCode};
use loopflow_execution::machine::client::Response;
use loopflow_execution::machine::wire::{Secrets, Selection, Sender};
use loopflow_model::contract::{
    CheckpointReplyRequest, CheckpointReplyResult, RunAdmitRequest, RunAdmitResult, SteerTarget,
    WorkAttendance,
};
use loopflow_model::durable::{Machine, MachineId, TaskId};
use loopflow_model::id::{LfSessionId, WorkId, WorkspaceId};
use loopflow_storage::sqlite::work_tree::WorkLink;

/// Moving a Task changes its Wave membership or its Machine ownership.
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
#[schemars(inline)]
pub(crate) enum TaskMoveResult {
    Wave(Box<loopflow_execution::ops::task::TaskEdit>),
    Machine(Box<loopflow_model::durable::TaskOwnership>),
}

// Each result type supplies both its response variant and its schema. Dispatch
// constructs that variant before the server serializes it, so returning a
// different Rust type is a compile error.
macro_rules! writes {
    (run($this:ident, $directory:ident, $task_repo:ident, $remote:ident, $environment:ident, $origin:ident, $steering:ident, $key:ident); $(
        $(#[$meta:meta])*
        $name:ident $fields:tt
        => $output:ty;
        $binding:tt => $run:expr
    ),* $(,)?) => {
        /// A typed mutation with the same defaults and effects as its CLI spelling.
        /// On the wire each write is a resource-named `kind` (`task.complete`);
        /// `desktop.*` writes are Desktop's own arrangement state.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(tag = "kind", deny_unknown_fields)]
        // Exhaustive on purpose: the equivalence test matches every variant.
        pub enum Write {
            $(
                $(#[$meta])*
                #[schemars(extend("x-result" = generator.subschema_for::<$output>()))]
                $name $fields,
            )*
        }

        /// A write's typed answer; serialization adds no wrapper or result tag.
        #[derive(Debug, Serialize)]
        #[serde(untagged)]
        pub(crate) enum WriteResult {
            $($name(Box<$output>),)*
        }

        impl Write {
            /// Run a write another Machine sent here, never sending it on: in
            /// this Machine's checkout of the sender's repository, a launch
            /// it starts running with the sender's selection and secrets.
            pub(crate) fn run_here(mut self, sender: &Sender, steering: SteerDeliveryContext<'_>, key: Option<&str>) -> anyhow::Result<WriteResult> {
                match &self {
                    Self::RunAdmit(RunAdmitRequest { machine: Some(expected), .. }) => {
                        use loopflow_execution::machine::task::read_registry;
                        let store = read_registry()?.context("Machine registry is absent")?;
                        let here = store.saved_local_machine()?.id;
                        if expected != &here {
                            return Err(admission_destination_conflict(expected, &here).into());
                        }
                    }
                    Self::RunAnswer { work_id: None, .. } => {
                        return Err(Error::new(ErrorCode::Invalid, "A forwarded checkpoint reply requires work").into());
                    }
                    Self::WorkAttend { work_id: work, .. }
                    | Self::WorkAuto { work_id: work, .. }
                    | Self::WorkComplete { work_id: work, .. }
                    | Self::WorkReopen { work_id: work }
                    | Self::WorkAbandon { work_id: work }
                    | Self::WorkUpdate { work_id: work, .. }
                    | Self::WorkClaim { work_id: work }
                    | Self::WorkUnassign { work_id: work }
                    | Self::WorkMove { work_id: work, .. }
                    | Self::RunPause { work_id: work, .. }
                    | Self::RunContinue { work_id: work, .. }
                    | Self::SteerRetract { work_id: Some(work), .. }
                    | Self::SessionRename { work_id: Some(work), .. }
                    | Self::SessionBind { work_id: Some(work), .. }
                    | Self::SessionTurnFork { work_id: Some(work), .. }
                    | Self::RunAnswer { work_id: Some(work), .. } => {
                        super::work_route::require_peer_task(&sender.repository, work.as_str())?;
                    }
                    Self::SteerSend { target: SteerTarget::Work { work_id: work }, .. }
                    | Self::SteerSend { work_id: Some(work), .. }
                    | Self::WorkCreate { parent_id: work, .. }
                    | Self::WorkLinkAdd { work_id: work, .. }
                    | Self::WorkLinkRm { work_id: work, .. }
                    | Self::WorkLinkSync { work_id: work } => {
                        super::work_route::require_peer_work(&sender.repository, work)?;
                    }
                    _ => {}
                }
                if let Some(workspace) = self.workspace_id() {
                    super::work_route::require_peer_workspace(&sender.repository, workspace)?;
                }
                if let Self::RunAnswer { work_id: Some(work), machine: Some(expected), .. } = &self {
                    super::work_route::require_local_machine(expected)?;
                    super::work_route::pinned_work_route(work.as_str(), None, expected)?;
                }
                if let Self::WorkAttend { machine: Some(expected), .. }
                | Self::WorkAuto { machine: Some(expected), .. }
                | Self::RunPause { machine: Some(expected), .. }
                | Self::RunContinue { machine: Some(expected), .. }
                | Self::SessionRename { machine: Some(expected), .. }
                | Self::SessionBind { machine: Some(expected), .. }
                | Self::SessionTurnFork { machine: Some(expected), .. } = &self
                {
                    super::work_route::require_local_machine(expected)?;
                }
                if let Some(directory) = self.directory_mut() {
                    *directory = super::work_route::repository_path(&sender.repository)?;
                }
                if let Self::RunAdmit(request) = &self {
                    super::work_route::require_peer_task(&sender.repository, request.work_id.as_str())?;
                }
                if let Self::TaskSave { issue, .. }
                | Self::SessionResume { task: Some(issue), .. }
                | Self::SessionNew { task: Some(issue), .. } = &self
                {
                    super::work_route::require_peer_task(&sender.repository, issue)?;
                }
                self.execute(None, Some(sender), steering, key)
            }

            /// `remote` is the Machine a Task or Session write goes to instead.
            fn execute(&$this, $remote: Option<Remote>, $origin: Option<&Sender>, $steering: SteerDeliveryContext<'_>, $key: Option<&str>) -> anyhow::Result<WriteResult> {
                let environment = $origin.map(|sender| sender.selection.environment(&sender.secrets)).transpose()?.unwrap_or_default();
                let $environment = environment.as_slice();
                let $directory = $this.directory();
                let $task_repo = |issue: &str| loopflow_execution::ops::task::task_repository($directory, Some(issue));
                match $this {
                    $(Self::$name $binding => {
                        let result: $output = $run;
                        Ok(WriteResult::$name(Box::new(result)))
                    },)*
                }
            }
        }
    };
}

writes! {
    run(self, directory, task_repo, remote, environment, origin, steering, key);
    /// File or adopt a Task, with a durable request identity; optionally start it.
    #[serde(rename = "task.create")]
    TaskCreate {
        directory: PathBuf,
        request_id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        title: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        request: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        wave: Option<String>,
        /// The Task this one is filed from, by ID or identifier; `null` files top-level.
        #[serde(deserialize_with = "Option::deserialize")]
        parent: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        graph: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        session: Option<String>,
        run: bool,
    } => super::task_create::TaskCreated;
    { request_id, title, request, wave, parent, graph, session, run, .. } => {
    // Served, planning exchange starts once the answer is written.
    let created = loopflow_execution::engine::creation::create(
        request_id,
        loopflow_execution::engine::creation::TaskCreation {
            directory: directory.to_path_buf(),
            title: title.clone(),
            request: request.clone(),
            wave: wave.clone(),
            parent: parent.clone(),
            graph: graph.clone(),
            session: session.clone(),
            worktree: None,
            run: *run,
            agent: None,
            approve: false,
        },
    )?;
    super::task_create::answer(request_id, created.receipt, created.session)?
    },

    /// `lf work create`: file Work under `parent_id`, a repository's Work for
    /// top-level, with a durable creation identity; `run` also starts it.
    #[serde(rename = "work.create")]
    WorkCreate {
        creation_id: String,
        parent_id: WorkId,
        #[serde(deserialize_with = "Option::deserialize")]
        title: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        request: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        flow: Option<String>,
        /// A Session the new Work adopts.
        #[serde(deserialize_with = "Option::deserialize")]
        session_id: Option<LfSessionId>,
        run: bool,
    } => super::task_create::TaskCreated;
    { creation_id, parent_id, title, request, flow, session_id, run } => {
        let ParentScope { directory, wave, parent } = parent_scope(parent_id)?;
        let created = loopflow_execution::engine::creation::create(
            creation_id,
            loopflow_execution::engine::creation::TaskCreation {
                directory,
                title: title.clone(),
                request: request.clone(),
                wave,
                parent,
                graph: flow.clone(),
                session: session_id.as_ref().map(ToString::to_string),
                worktree: None,
                run: *run,
                agent: None,
                approve: false,
            },
        )?;
        super::task_create::answer(creation_id, created.receipt, created.session)?
    },

    /// `lf memory add`: save a note on this Work for its descendants.
    #[serde(rename = "memory.add")]
    MemoryAdd {
        directory: PathBuf,
        target: MemoryTarget,
        body: String,
    } => MemorySaved;
    { target, body, .. } => memory::write(directory, MemoryChange::Add {
        target,
        text: body,
        source: "server",
    })?,

    /// `lf memory edit`: replace a note's text.
    #[serde(rename = "memory.edit")]
    MemoryEdit {
        directory: PathBuf,
        id: String,
        body: String,
    } => MemorySaved;
    { id, body, .. } => memory::write(directory, MemoryChange::Edit { id, text: body })?,

    /// `lf memory promote`: move a note to the selected ancestor; ambient moves it one step up.
    #[serde(rename = "memory.promote")]
    MemoryPromote {
        directory: PathBuf,
        id: String,
        target: MemoryTarget,
    } => MemorySaved;
    { id, target, .. } => memory::write(directory, MemoryChange::Promote { id, target })?,

    /// `lf memory retire`: stop including a note in default reads and launches.
    #[serde(rename = "memory.retire")]
    MemoryRetire { directory: PathBuf, id: String } => MemorySaved;
    { id, .. } => memory::write(directory, MemoryChange::Retire { id })?,

    /// `lf task complete <issue> [--children rehome|abandon]`.
    #[serde(rename = "task.complete")]
    TaskComplete {
        directory: PathBuf,
        issue: String,
        /// What happens to open children; `null` refuses while any are open.
        #[serde(deserialize_with = "Option::deserialize")]
        children: Option<loopflow_storage::sqlite::children::ChildPolicy>,
    } => super::waves::TaskCompleted;
    { issue, children, .. } => complete(&task_repo(issue)?, issue, *children)?,

    /// `lf task reopen <issue>`.
    #[serde(rename = "task.reopen")]
    TaskReopen { directory: PathBuf, issue: String } => loopflow_storage::work::task::Task;
    { issue, .. } => loopflow_execution::ops::task::task_reopen(issue, None)?,

    /// `lf task edit <issue> [--notes=<notes>] [--rank=<rank>]`: a new brief,
    /// a new position in its Project, or both.
    #[serde(rename = "task.update")]
    TaskUpdate {
        directory: PathBuf,
        issue: String,
        notes: Option<String>,
        rank: Option<u32>,
    } => loopflow_execution::ops::task::TaskEdit;
    { issue, notes, rank, .. } => update(&task_repo(issue)?, issue, notes, *rank)?,

    /// `lf task abandon <issue>`: cancels the Task and removes its PRs and
    /// branches.
    #[serde(rename = "task.abandon")]
    TaskAbandon { directory: PathBuf, issue: String } => String;
    { issue, .. } => abandon(&task_repo(issue)?, issue)?,

    /// `lf task claim <issue> --json`.
    #[serde(rename = "task.claim")]
    TaskClaim { directory: PathBuf, issue: String } => loopflow_model::durable::TaskOwnership;
    { issue, .. } => match remote {
        Some(remote) => remote.call()?,
        None => task::ownership(
            directory,
            issue,
            loopflow_execution::ops::task_ownership::OwnershipChange::Claim,
        )?,
    },

    /// `lf task unassign <issue> --json`.
    #[serde(rename = "task.unassign")]
    TaskUnassign { directory: PathBuf, issue: String } => loopflow_model::durable::TaskOwnership;
    { issue, .. } => match remote {
        Some(remote) => remote.call()?,
        None => task::ownership(
            directory,
            issue,
            loopflow_execution::ops::task_ownership::OwnershipChange::Unassign,
        )?,
    },

    /// Reserve a Workspace and start a new Run, or recover this request's Run.
    #[serde(rename = "run.admit")]
    RunAdmit(RunAdmitRequest) => RunAdmitResult;
    (request) => {
        task::admit(&work_repository(&request.work_id)?, request, environment)?
    },

    /// Answer a waiting checkpoint once, by its exact step and generation:
    /// the winner advances the Run, a late or concurrent reply reads the
    /// winning answer, and a stale generation is a `conflict`.
    #[serde(rename = "run.answer")]
    RunAnswer {
        /// The Work whose checkpoint this is; `null` answers on this Machine.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        #[serde(flatten)]
        reply: CheckpointReplyRequest,
        /// The Session answering, recorded on the answer; `null` is the person.
        #[serde(deserialize_with = "Option::deserialize")]
        session_id: Option<LfSessionId>,
    } => CheckpointReplyResult;
    { work_id, reply, session_id, .. } => carry_checkpoint_reply(work_id.as_ref(), reply, session_id.as_ref(), origin)?,

    /// `lf run pause [--stop]`: hold the Work behind its current Run, or end
    /// that Run. Answers the Run as it now reads.
    #[serde(rename = "run.pause")]
    RunPause {
        work_id: WorkId,
        run_id: loopflow_model::id::RunId,
        stop: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => loopflow_model::contract::Run;
    { work_id, run_id, stop, .. } => loopflow_execution::ops::run::pause(work_id, run_id, *stop)?,

    /// `lf work complete`: the Work is delivered.
    #[serde(rename = "work.complete")]
    WorkComplete {
        work_id: WorkId,
        /// What happens to open children; `null` refuses while any are open.
        #[serde(deserialize_with = "Option::deserialize")]
        children: Option<loopflow_storage::sqlite::children::ChildPolicy>,
    } => super::waves::TaskCompleted;
    { work_id, children } => complete(&work_repository(work_id)?, work_id.as_str(), *children)?,

    /// `lf work reopen`.
    #[serde(rename = "work.reopen")]
    WorkReopen { work_id: WorkId } => loopflow_storage::work::task::Task;
    { work_id } => loopflow_execution::ops::task::task_reopen(work_id.as_str(), None)?,

    /// `lf work abandon`: cancels the Work and removes its PRs and branches.
    #[serde(rename = "work.abandon")]
    WorkAbandon { work_id: WorkId } => String;
    { work_id } => abandon(&work_repository(work_id)?, work_id.as_str())?,

    /// `lf work edit`: a new brief, a new position in its Project, or both.
    #[serde(rename = "work.update")]
    WorkUpdate {
        work_id: WorkId,
        #[serde(deserialize_with = "Option::deserialize")]
        notes: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        rank: Option<u32>,
    } => loopflow_execution::ops::task::TaskEdit;
    { work_id, notes, rank } => update(&work_repository(work_id)?, work_id.as_str(), notes, *rank)?,

    /// `lf work claim`, on the Machine that writes the Work's ownership.
    #[serde(rename = "work.claim")]
    WorkClaim { work_id: WorkId } => loopflow_model::durable::TaskOwnership;
    { work_id } => match remote {
        Some(remote) => remote.call()?,
        None => task::ownership(
            &work_repository(work_id)?,
            work_id.as_str(),
            loopflow_execution::ops::task_ownership::OwnershipChange::Claim,
        )?,
    },

    /// `lf work unassign`, on the Machine that writes the Work's ownership.
    #[serde(rename = "work.unassign")]
    WorkUnassign { work_id: WorkId } => loopflow_model::durable::TaskOwnership;
    { work_id } => match remote {
        Some(remote) => remote.call()?,
        None => task::ownership(
            &work_repository(work_id)?,
            work_id.as_str(),
            loopflow_execution::ops::task_ownership::OwnershipChange::Unassign,
        )?,
    },

    /// `lf work move --machine`: continue the Work on another Machine.
    #[serde(rename = "work.move")]
    WorkMove {
        work_id: WorkId,
        machine: MachineId,
    } => loopflow_model::durable::TaskOwnership;
    { work_id, machine } => loopflow_execution::ops::work_move::move_task(work_id.as_str(), machine.as_str(), None, continue_work)?,

    /// `lf work link add`: link a tracker Project; `null` creates one.
    #[serde(rename = "work.link.add")]
    WorkLinkAdd {
        work_id: WorkId,
        /// `linear:project` or `asana:project`.
        target: String,
        #[serde(deserialize_with = "Option::deserialize")]
        project: Option<String>,
    } => Vec<WorkLink>;
    { work_id, target, project } => {
        let directory = parent_scope(work_id)?.directory;
        super::work::change_project_link(&directory, work_id.as_str(), target, project.as_deref(), false)?;
        super::work::work_links(work_id)?
    },

    /// `lf work link rm`: remove the Project link directly on this Work.
    #[serde(rename = "work.link.rm")]
    WorkLinkRm {
        work_id: WorkId,
        target: String,
    } => Vec<WorkLink>;
    { work_id, target } => {
        let directory = parent_scope(work_id)?.directory;
        super::work::change_project_link(&directory, work_id.as_str(), target, None, true)?;
        super::work::work_links(work_id)?
    },

    /// `lf work link sync`: exchange this Work with its tracker.
    #[serde(rename = "work.link.sync")]
    WorkLinkSync { work_id: WorkId } => String;
    { work_id } => super::tracker::sync_task(&parent_scope(work_id)?.directory, work_id.as_str())?,

    /// Attend Work, or stop, on the Machine that runs it, or on `machine`.
    #[serde(rename = "work.attend")]
    WorkAttend {
        work_id: WorkId,
        attended: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => WorkAttendance;
    { work_id, attended, .. } => loopflow_execution::runtime::block_on(async {
        let store = super::session::open_shared_store().await?;
        loopflow_execution::ops::work::set_attended(&store.sqlite, work_id, *attended, key)
    })?,

    /// `lf work auto on|off`: turn the Task's auto setting on or off on the
    /// Machine that runs it, or on `machine`. Turning it on starts its Run.
    #[serde(rename = "work.auto")]
    WorkAuto {
        work_id: WorkId,
        auto: bool,
        /// Why auto was turned off, saved as a comment on the Task.
        #[serde(deserialize_with = "Option::deserialize")]
        reason: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => loopflow_model::contract::WorkAutoChange;
    { work_id, auto, reason, .. } => super::work::set_auto(work_id, *auto, reason.as_deref(), environment)?,

    /// `lf [-b] [-a <agent>] task run <issue> [--from <step>] --json`, started
    /// detached: the Graph process it started, or where the Task now waits.
    /// `approve` is `-b`: every step headless to `end`; it writes no auto.
    #[serde(rename = "task.run")]
    TaskRun {
        directory: PathBuf,
        issue: String,
        #[serde(flatten)]
        request: task::TaskRunRequest,
    } => task::TaskRun;
    { issue, request, .. } => match remote {
        Some(remote) => remote.call()?,
        None => task::run(directory, issue, request, environment)?,
    },

    /// `lf run <ID> [--from <step>]`: continue Work's primary Run, or start
    /// one, on the Machine that runs it, or on `machine`. A `null` `flow`,
    /// `from` or `agent` keeps what the Work would run next.
    #[serde(rename = "run.continue")]
    RunContinue {
        work_id: WorkId,
        #[serde(deserialize_with = "Option::deserialize")]
        flow: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        from: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => task::TaskRun;
    { work_id, flow, from, agent, .. } => match remote {
        Some(remote) => remote.call()?,
        None => super::work::continue_run(work_id, task::TaskRunRequest {
            graph: flow.clone(),
            from: from.clone(),
            agent: agent.clone(),
            approve: false,
            at_arrival: None,
            decision: None,
            reason: None,
        }, environment)?,
    },

    /// `lf task auto on <issue> --json`, started detached: turns auto on and returns the run, as
    /// `task.run` does. Nothing else turns auto on.
    #[serde(rename = "task.auto.on")]
    TaskAutoOn { directory: PathBuf, issue: String } => task::TaskRun;
    { issue, .. } => match remote {
        Some(remote) => remote.call()?,
        None => task::auto_on(directory, issue, environment)?,
    },

    /// `lf task auto off <issue> --json`: turns the Task's auto setting off.
    #[serde(rename = "task.auto.off")]
    TaskAutoOff {
        directory: PathBuf,
        issue: String,
        /// Why, saved as a comment on the Task.
        #[serde(deserialize_with = "Option::deserialize")]
        reason: Option<String>,
    } => task::AutoOff;
    { issue, reason, .. } => match remote {
        Some(remote) => remote.call()?,
        None => task::auto_off(issue, reason.as_deref())?,
    },

    /// `lf work link sync <issue>`: exchange the Task with its tracker now.
    /// Answers what the command prints.
    #[serde(rename = "task.sync")]
    TaskSync {
        directory: PathBuf,
        issue: String,
    } => String;
    { issue, .. } => super::tracker::sync_task(&task_repo(issue)?, issue)?,

    /// Stop work and hold the Task on its execution Machine. Returns the pause receipt.
    #[serde(rename = "task.pause")]
    TaskPause { directory: PathBuf, issue: String } => String;
    { issue, .. } => match remote {
        Some(remote) => remote.call()?,
        None => loopflow_execution::ops::task::pause::pause(issue)?,
    },

    /// `lf task interrupt <issue> --json`.
    #[serde(rename = "task.interrupt")]
    TaskInterrupt { directory: PathBuf, issue: String } => loopflow_execution::ops::task::TaskControlResult;
    { issue, .. } => task::interrupt(issue)?,

    /// `lf task move <issue> --wave <wave>`, or `--no-wave` without one.
    #[serde(rename = "task.move")]
    TaskMove {
        directory: PathBuf,
        issue: String,
        wave: Option<String>,
        machine: Option<String>,
    } => TaskMoveResult;
    { issue, wave, machine, .. } => match machine {
        Some(machine) => TaskMoveResult::Machine(Box::new(loopflow_execution::ops::work_move::move_task(issue, machine, None, continue_work)?)),
        None => TaskMoveResult::Wave(Box::new(loopflow_execution::ops::task::task_move_membership(
            &task_repo(issue)?, issue, wave.as_deref(),
        )?)),
    },

    /// `lf task save <issue> <path> --revision <revision> --json`, with
    /// `content` on stdin.
    #[serde(rename = "task.save")]
    TaskSave {
        directory: PathBuf,
        issue: String,
        path: String,
        revision: String,
        content: String,
    } => loopflow_execution::ops::task::TaskFileSave;
    {
        issue,
        path,
        revision,
        content,
        ..
    } => {
        let content = super::mutation::read_task_draft(&mut content.as_bytes())?;
        loopflow_execution::ops::task::task_save(issue, path, revision, &content)?
    },

    /// `lf steer`: save `body` for a Work or a Session, wherever it runs, and
    /// return its delivery receipt.
    #[serde(rename = "steer.send")]
    SteerSend {
        target: SteerTarget,
        body: String,
        /// `after_turn` holds the steer until its reader's turn ends.
        delivery: loopflow_storage::steer::SteerDeliveryMode,
        /// A Session target's Work: the server finds where the Session runs.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        /// Save on this Machine and no other.
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => SteerReceipt;
    { target, body, delivery, .. } => send_steer(target, body, *delivery, origin, steering)?,

    /// Withdraw a steer saved on this Machine before any Session claims it,
    /// so none ever reads it; a claimed steer stays delivered.
    #[serde(rename = "steer.retract")]
    SteerRetract {
        steer_id: loopflow_model::id::SteerId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => loopflow_storage::steer::SteerRetraction;
    { steer_id, .. } => loopflow_execution::runtime::block_on(async {
        let store = super::session::open_shared_store().await?;
        store.sqlite.retract_steer(steer_id)?.ok_or_else(|| {
            anyhow::Error::from(loopflow_execution::engine::Error::new(
                loopflow_execution::engine::ErrorCode::NotFound,
                format!("steer {steer_id} was not saved on this Machine"),
            ))
        })
    })?,

    /// Fork a Session's turn into a child Work whose checkout holds the turn's
    /// captured tree as uncommitted changes (`after_oid` from `session.turn_diffs`).
    #[serde(rename = "session.turn_fork")]
    SessionTurnFork {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        after_oid: String,
    } => loopflow_execution::ops::turn_fork::TurnFork;
    { session_id, after_oid, .. } => loopflow_execution::ops::turn_fork::turn_fork(session_id, after_oid)?,

    /// `lf session rename --json -- <id> <name>`.
    #[serde(rename = "session.rename")]
    SessionRename {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        name: String,
    } => loopflow_execution::ops::session::SessionRecord;
    { session_id, name, .. } => super::session::renamed(session_id.as_str(), name)?,

    /// `lf session observe-status --json <id> --terminal <terminal> --stream
    /// <stream> --sequence <n> [--agent-process <id>]`, `records` on stdin: one
    /// Program Status reading from the terminal showing the Session.
    #[serde(rename = "session.status")]
    SessionStatus {
        session_id: String,
        terminal: String,
        #[serde(deserialize_with = "Option::deserialize")]
        agent_process: Option<String>,
        stream: String,
        sequence: i64,
        records: loopflow_model::program_status::Records,
    } => super::session::StatusRecorded;
    {
        session_id, terminal, agent_process, stream, sequence, records
    } => loopflow_execution::runtime::block_on(super::session::status_recorded(
        session_id,
        terminal,
        agent_process.as_deref(),
        stream,
        *sequence,
        records,
    ))?,

    /// `lf session bind --json --task <task> -- <id>`; with `preview`,
    /// `--dry-run`: the Task a bind would assign, assigning nothing.
    #[serde(rename = "session.bind")]
    SessionBind {
        session_id: LfSessionId,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        /// The Task selector a person typed; a preview resolves it.
        task: String,
        preview: bool,
    } => super::session::SessionBinding;
    {
        session_id, task, preview, ..
    } => super::session::bound(session_id.as_str(), task, *preview)?,

    /// `lf [--agent <agent>] session resume [<id>] [--task <task>] [--wave <wave>]
    /// --prepare --json`, with `--repo <directory>` when it names none of them:
    /// the conversation and the command that opens it, no provider started.
    #[serde(rename = "session.resume")]
    SessionResume {
        directory: PathBuf,
        id: Option<String>,
        task: Option<String>,
        wave: Option<String>,
        agent: Option<String>,
    } => loopflow_execution::ops::session::SessionRecord;
    { .. } => self.prepare_session(remote)?,

    /// `lf [--agent <agent>] session restart <id> --prepare --json`: the
    /// conversation on a fresh provider thread, not yet started.
    #[serde(rename = "session.new")]
    SessionNew {
        directory: PathBuf,
        request_id: String,
        id: String,
        /// The Task whose conversation this is; it is prepared where that Task runs.
        #[serde(deserialize_with = "Option::deserialize")]
        task: Option<String>,
        agent: Option<String>,
    } => loopflow_execution::ops::session::SessionRecord;
    { .. } => self.prepare_session(remote)?,

    #[serde(rename = "wave.rename")]
    WaveRename {
        directory: PathBuf,
        wave: String,
        name: String,
    } => loopflow_execution::ops::wave_lifecycle::WaveRenamed;
    { wave, name, .. } => loopflow_execution::runtime::block_on(
        loopflow_execution::ops::wave_lifecycle::rename(directory, wave, Some(name), None),
    )?,

    #[serde(rename = "wave.remove")]
    WaveRemove {
        directory: PathBuf,
        wave: String,
        preview: bool,
    } => loopflow_execution::ops::wave_lifecycle::WaveRemoval;
    { wave, preview, .. } => loopflow_execution::ops::wave_lifecycle::remove(directory, wave, *preview)?,

    #[serde(rename = "wave.machine")]
    WaveMachine {
        directory: PathBuf,
        wave: String,
        machine: String,
    } => loopflow_execution::engine::config::Declaration;
    { wave, machine, .. } => loopflow_execution::engine::config::set(
        &loopflow_execution::config::files::Destination::PersonalWave {
            repository: directory.to_path_buf(),
            wave: wave.clone(),
        },
        "machine",
        machine,
    )?,

    /// `lf --agent <agent> session restart --all --on <harness[:model]>
    /// --json`: the open Sessions the selector names continue on the agent;
    /// the report says which moved, which move after their turn, and which
    /// were skipped.
    #[serde(rename = "session.move")]
    SessionMove {
        directory: PathBuf,
        on: Option<String>,
        agent: String,
    } => loopflow_execution::ops::session::moves_bulk::MoveReport;
    {
        on, agent, ..
    } => super::session::moved(on.as_deref(), agent, steering)?,

    /// Register a Wave and save its objective. An existing Wave keeps its identity.
    #[serde(rename = "wave.create")]
    WaveCreate {
        directory: PathBuf,
        wave: String,
        objective: Option<String>,
    } => loopflow_execution::ops::wave_lifecycle::WaveAdded;
    {
        wave, objective, ..
    } => {
        let repo = loopflow_execution::repo::require_repo_root(directory, "this command")?;

        loopflow_execution::runtime::block_on(loopflow_execution::ops::wave_lifecycle::add(
            &repo,
            wave,
            objective.as_deref(),
        ))?
    },

    /// Refresh the selected Wave's planning for Desktop.
    #[serde(rename = "wave.sync")]
    WaveSync { directory: PathBuf, wave: String } => Option<crate::lf::commands::waves::WaveDetailSnapshot>;
    { wave, .. } => {
        let refreshed = super::ops::refresh_status(
            directory, Some(wave), loopflow_execution::ops::planning_sync::WaveInventory::IfStale,
        )?;
        super::waves::desktop_status(directory, refreshed.as_deref().unwrap_or(wave))?
    },

    /// Connect Waves to the repository's Linear Team. Returns one receipt per Wave.
    #[serde(rename = "wave.plan.connect")]
    WavePlanConnect {
        directory: PathBuf,
        #[serde(deserialize_with = "Option::deserialize")]
        wave: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        project: Option<String>,
        all: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        team_key: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        team_name: Option<String>,
    } => Vec<loopflow_execution::ops::linear::LinearInitResult>;
    {
        wave,
        project,
        all,
        team_key,
        team_name,
        ..
    } => loopflow_execution::engine::wave::planning_connect(
        directory,
        wave.as_deref(),
        project.as_deref(),
        *all,
        team_key.as_deref(),
        team_name.as_deref(),
        &loopflow_execution::engine::Diagnostics,
    )?,

    /// Plan or apply the tracker moves onto the repository's Linear Team.
    #[serde(rename = "wave.plan.reteam")]
    WavePlanReteam { directory: PathBuf, apply: bool } => loopflow_execution::ops::linear::LinearReteamResult;
    { apply, .. } => {
        loopflow_execution::engine::wave::planning_reteam(directory, *apply, &loopflow_execution::engine::Diagnostics)?
    },

    /// `lf flow customize <name>` in `directory`.
    #[serde(rename = "flow.customize")]
    FlowCustomize { directory: PathBuf, name: String } => super::graph::Customized;
    { name, .. } => super::graph::customize(name, directory)?,

    /// `lf skill customize <name> [--full]` in `directory`.
    #[serde(rename = "skill.customize")]
    SkillCustomize { directory: PathBuf, name: String, full: bool } => super::graph::Customized;
    { name, full, .. } => super::graph::Customized {
        path: loopflow_execution::skills::customize(
            name,
            &loopflow_execution::repo::working_directory_in(directory)?,
            *full,
        )?,
    },

    /// Commit in a Workspace, on the Machine that holds it.
    #[serde(rename = "workspace.commit")]
    WorkspaceCommit {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        #[serde(deserialize_with = "Option::deserialize")]
        message: Option<String>,
        push: bool,
        no_add: bool,
        paths: Vec<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<String>,
    } => loopflow_execution::engine::checkout::Committed;
    {
        workspace_id,
        message,
        push,
        no_add,
        paths,
        agent,
        ..
    } => loopflow_execution::engine::checkout::commit(
        &loopflow_execution::ops::workspace::live(workspace_id)?.path,
        message.as_deref(),
        *push,
        *no_add,
        paths,
        agent.as_deref(),
        &loopflow_execution::engine::Diagnostics,
    )?,

    /// Sync a Workspace's branch, on the Machine that holds it.
    #[serde(rename = "workspace.sync")]
    WorkspaceSync {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        #[serde(deserialize_with = "Option::deserialize")]
        onto: Option<String>,
        preview: bool,
        manual: bool,
        #[serde(rename = "continue")]
        continue_sync: bool,
        abort: bool,
        adopt: bool,
    } => loopflow_execution::engine::checkout::Sync;
    {
        workspace_id,
        onto,
        preview,
        manual,
        continue_sync,
        abort,
        adopt,
        ..
    } => loopflow_execution::engine::checkout::sync(
        &loopflow_execution::ops::workspace::live(workspace_id)?.path,
        &loopflow_execution::engine::checkout::SyncInput {
            onto: onto.as_deref(),
            preview: *preview,
            manual: *manual,
            continue_sync: *continue_sync,
            abort: *abort,
            adopt: *adopt,
        },
    )?,

    /// Save one file of a Workspace over the `revision` that was read.
    #[serde(rename = "workspace.file.save")]
    WorkspaceFileSave {
        workspace_id: WorkspaceId,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
        path: String,
        revision: String,
        content: String,
    } => loopflow_execution::ops::task::TaskFileSave;
    {
        workspace_id,
        path,
        revision,
        content,
        ..
    } => {
        let content = super::mutation::read_task_draft(&mut content.as_bytes())?;
        let task = loopflow_execution::ops::workspace::task_of(workspace_id)?;
        loopflow_execution::ops::task::task_save(task.as_str(), path, revision, &content)?
    },

    /// `lf worktree create <name> [--plan] [--persistent] [--stack] --json`.
    #[serde(rename = "checkout.create")]
    CheckoutCreate {
        directory: PathBuf,
        name: String,
        preview: bool,
        persistent: bool,
        stack: bool,
    } => loopflow_execution::engine::checkout::Checkout;
    {
        name,
        preview,
        persistent,
        stack,
        ..
    } => loopflow_execution::engine::checkout::create(
        directory,
        name,
        *preview,
        *persistent,
        *stack,
        &loopflow_execution::engine::Diagnostics,
    )?,

    /// `lf -b [--agent <agent>] graph <name> [message]`, started detached: the
    /// Process carrying the Graph.
    #[serde(rename = "flow.run")]
    FlowRun {
        directory: PathBuf,
        name: String,
        #[serde(deserialize_with = "Option::deserialize")]
        message: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<String>,
    } => loopflow_execution::engine::launch::Launched;
    {
        name,
        message,
        agent,
        ..
    } => loopflow_execution::engine::graph::run(directory, name, message.as_deref(), agent.as_deref())?,

    /// `lf -b [--agent <agent>] skill <name> [message]`, started detached: the
    /// Process carrying the skill's headless run.
    #[serde(rename = "skill.run")]
    SkillRun {
        directory: PathBuf,
        name: String,
        #[serde(deserialize_with = "Option::deserialize")]
        message: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<String>,
    } => loopflow_execution::engine::launch::Launched;
    {
        name,
        message,
        agent,
        ..
    } => loopflow_execution::engine::skill::run(directory, name, message.as_deref(), agent.as_deref())?,

    /// `lf desktop portfolio <change> --json`, run from `/`: which
    /// repositories the app shows.
    #[serde(rename = "desktop.portfolio.set")]
    DesktopPortfolioSet {
        change: loopflow_execution::portfolio::PortfolioCommand,
    } => loopflow_execution::portfolio::Portfolio;
    { change } => loopflow_execution::portfolio::change(change, directory)?,

    /// `lf desktop dashboard query [--revision <revision>] -- <id> <expression>`.
    #[serde(rename = "desktop.dashboard.query")]
    DesktopDashboardQuery {
        directory: PathBuf,
        id: String,
        expression: String,
        revision: Option<i64>,
    } => loopflow_storage::work::selection::Dashboard;
    {
        id,
        expression,
        revision,
        ..
    } => super::desktop::save_dashboard(
        None,
        directory,
        &crate::lf::DashboardCommand::Query {
            container: id.clone(),
            expression: expression.clone(),
            revision: *revision,
        },
        &mut std::io::empty(),
    )?,

    /// `lf desktop dashboard pin <id> --revision <revision>`.
    #[serde(rename = "desktop.dashboard.pin")]
    DesktopDashboardPin {
        directory: PathBuf,
        id: String,
        revision: i64,
    } => loopflow_storage::work::selection::Dashboard;
    { id, revision, .. } => super::desktop::save_dashboard(
        None,
        directory,
        &crate::lf::DashboardCommand::Pin {
            query: id.clone(),
            revision: *revision,
        },
        &mut std::io::empty(),
    )?,

    /// `lf desktop dashboard unpin <id> --revision <revision>`.
    #[serde(rename = "desktop.dashboard.unpin")]
    DesktopDashboardUnpin {
        directory: PathBuf,
        id: String,
        revision: i64,
    } => loopflow_storage::work::selection::Dashboard;
    { id, revision, .. } => super::desktop::save_dashboard(
        None,
        directory,
        &crate::lf::DashboardCommand::Unpin {
            query: id.clone(),
            revision: *revision,
        },
        &mut std::io::empty(),
    )?,

    /// `lf desktop dashboard rename --revision <revision> -- query:<id> <name>`.
    #[serde(rename = "desktop.dashboard.rename")]
    DesktopDashboardRename {
        directory: PathBuf,
        id: String,
        name: String,
        revision: i64,
    } => loopflow_storage::work::selection::Dashboard;
    {
        id, name, revision, ..
    } => super::desktop::save_dashboard(
        None,
        directory,
        &crate::lf::DashboardCommand::Rename {
            target: format!("query:{id}"),
            name: name.clone(),
            revision: u64::try_from(*revision)?,
        },
        &mut std::io::empty(),
    )?,

    /// `lf desktop dashboard hide query:<id>/<member>`.
    #[serde(rename = "desktop.dashboard.hide")]
    DesktopDashboardHide {
        directory: PathBuf,
        id: String,
        member: String,
    } => crate::lf::commands::desktop::DesktopTileRecord;
    { id, member, .. } => super::desktop::save_tile(
        None,
        directory,
        &format!("query:{id}"),
        member,
        TileEdit::Hide,
    )?,

    /// `lf desktop dashboard show query:<id>/<member>`.
    #[serde(rename = "desktop.dashboard.show")]
    DesktopDashboardShow {
        directory: PathBuf,
        id: String,
        member: String,
    } => crate::lf::commands::desktop::DesktopTileRecord;
    { id, member, .. } => super::desktop::save_tile(
        None,
        directory,
        &format!("query:{id}"),
        member,
        TileEdit::Show,
    )?,

    /// `lf desktop dashboard slots query:<id> --revision <revision>`, with
    /// `slots` (JSON) on stdin.
    #[serde(rename = "desktop.dashboard.slots")]
    DesktopDashboardSlots {
        directory: PathBuf,
        id: String,
        revision: i64,
        slots: String,
    } => loopflow_storage::work::selection::Dashboard;
    {
        id,
        revision,
        slots,
        ..
    } => super::desktop::save_dashboard(
        None,
        directory,
        &crate::lf::DashboardCommand::Slots {
            query: format!("query:{id}"),
            revision: *revision,
        },
        &mut slots.as_bytes(),
    )?,

    /// `lf desktop dashboard move <board>/<member> --destination <destination>`:
    /// move to the target's slot, or place the member on its chosen side with `--side before|after`.
    #[serde(rename = "desktop.dashboard.move")]
    DesktopDashboardMove {
        directory: PathBuf,
        board: String,
        member: String,
        destination: String,
        side: Option<loopflow_storage::work::selection::DropSide>,
    } => crate::lf::commands::desktop::DesktopTileRecord;
    {
        board,
        member,
        destination,
        side,
        ..
    } => super::desktop::save_tile(
        None,
        directory,
        board,
        member,
        TileEdit::Move { to: destination, side: *side },
    )?,

    /// `lf config set <key> <value> <destination flags> --json`: declare a
    /// setting at the destination. The value is YAML.
    #[serde(rename = "config.set")]
    ConfigSet {
        destination: loopflow_execution::config::files::Destination,
        key: String,
        value: String,
    } => loopflow_execution::engine::config::Declaration;
    {
        destination,
        key,
        value: declared,
    } => loopflow_execution::engine::config::set(destination, key, declared)?,

    /// `lf config unset <key> <destination flags> --json`: remove that
    /// declaration so other sources choose.
    #[serde(rename = "config.unset")]
    ConfigUnset {
        destination: loopflow_execution::config::files::Destination,
        key: String,
    } => loopflow_execution::engine::config::Declaration;
    { destination, key } => loopflow_execution::engine::config::unset(destination, key)?,

    /// Change a catalog setting if its authored declarations still match.
    #[serde(rename = "config.edit")]
    ConfigEdit {
        destination: loopflow_execution::config::files::Destination,
        key: String,
        expected: Vec<loopflow_execution::config::files::edit::Entry>,
        change: loopflow_execution::config::files::edit::Change,
    } => loopflow_execution::config::files::edit::Applied;
    { destination, key, expected, change } => loopflow_execution::engine::config::checked_edit(destination, key, expected, change)?,

    /// Preview a checked edit against the current configuration file.
    #[serde(rename = "config.preview")]
    ConfigPreview {
        destination: loopflow_execution::config::files::Destination,
        key: String,
        expected: Vec<loopflow_execution::config::files::edit::Entry>,
        change: loopflow_execution::config::files::edit::Change,
    } => String;
    { destination, key, expected, change } => loopflow_execution::engine::config::preview_edit(destination, key, expected, change)?,

    /// Preview, confirm or undo a move to the next broader configuration file.
    #[serde(rename = "config.promote")]
    ConfigPromote {
        destination: loopflow_execution::config::files::Destination,
        key: String,
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        action: loopflow_execution::engine::config::promotion::Action,
    } => loopflow_execution::engine::config::promotion::Outcome;
    { destination, key, work_id, action } => loopflow_execution::engine::config::promotion::run(
        destination,
        key,
        work_id.as_ref().map(WorkId::as_str),
        action,
    )?,

    /// The Machine's `theme:` choice: set to `value`, or read when null.
    /// Desktop owns its Apply/Cancel transaction and the phone reads it; no
    /// CLI spells it.
    #[serde(rename = "config.theme")]
    ConfigTheme {
        #[serde(deserialize_with = "Option::deserialize")]
        value: Option<String>,
    } => loopflow_execution::engine::config::ThemeDeclaration;
    { value: theme } => loopflow_execution::engine::config::theme(theme.as_deref())?,
}

/// The directory a write runs in, borrowed as `$write` is: none for a
/// Machine-wide write.
macro_rules! directory_of {
    ($write:expr) => {
        match $write {
            Write::TaskCreate { directory, .. }
            | Write::MemoryAdd { directory, .. }
            | Write::MemoryEdit { directory, .. }
            | Write::MemoryPromote { directory, .. }
            | Write::MemoryRetire { directory, .. }
            | Write::TaskComplete { directory, .. }
            | Write::TaskReopen { directory, .. }
            | Write::TaskAbandon { directory, .. }
            | Write::TaskUpdate { directory, .. }
            | Write::TaskClaim { directory, .. }
            | Write::TaskUnassign { directory, .. }
            | Write::TaskRun { directory, .. }
            | Write::TaskAutoOn { directory, .. }
            | Write::TaskAutoOff { directory, .. }
            | Write::TaskSync { directory, .. }
            | Write::TaskPause { directory, .. }
            | Write::TaskInterrupt { directory, .. }
            | Write::TaskMove { directory, .. }
            | Write::TaskSave { directory, .. }
            | Write::SessionResume { directory, .. }
            | Write::SessionNew { directory, .. }
            | Write::SessionMove { directory, .. }
            | Write::WaveCreate { directory, .. }
            | Write::WaveRename { directory, .. }
            | Write::WaveRemove { directory, .. }
            | Write::WaveMachine { directory, .. }
            | Write::WaveSync { directory, .. }
            | Write::WavePlanConnect { directory, .. }
            | Write::WavePlanReteam { directory, .. }
            | Write::FlowCustomize { directory, .. }
            | Write::SkillCustomize { directory, .. }
            | Write::CheckoutCreate { directory, .. }
            | Write::FlowRun { directory, .. }
            | Write::SkillRun { directory, .. }
            | Write::DesktopDashboardQuery { directory, .. }
            | Write::DesktopDashboardPin { directory, .. }
            | Write::DesktopDashboardUnpin { directory, .. }
            | Write::DesktopDashboardRename { directory, .. }
            | Write::DesktopDashboardHide { directory, .. }
            | Write::DesktopDashboardShow { directory, .. }
            | Write::DesktopDashboardSlots { directory, .. }
            | Write::DesktopDashboardMove { directory, .. } => Some(directory),
            Write::WorkCreate { .. }
            | Write::WorkAttend { .. }
            | Write::WorkAuto { .. }
            | Write::WorkComplete { .. }
            | Write::WorkReopen { .. }
            | Write::WorkAbandon { .. }
            | Write::WorkUpdate { .. }
            | Write::WorkClaim { .. }
            | Write::WorkUnassign { .. }
            | Write::WorkMove { .. }
            | Write::WorkLinkAdd { .. }
            | Write::WorkspaceCommit { .. }
            | Write::WorkspaceSync { .. }
            | Write::WorkspaceFileSave { .. }
            | Write::WorkLinkRm { .. }
            | Write::WorkLinkSync { .. }
            | Write::RunAdmit(_)
            | Write::RunAnswer { .. }
            | Write::RunPause { .. }
            | Write::RunContinue { .. }
            | Write::SteerSend { .. }
            | Write::SteerRetract { .. }
            | Write::SessionRename { .. }
            | Write::SessionTurnFork { .. }
            | Write::SessionBind { .. }
            | Write::SessionStatus { .. }
            | Write::DesktopPortfolioSet { .. }
            | Write::ConfigSet { .. }
            | Write::ConfigPromote { .. }
            | Write::ConfigPreview { .. }
            | Write::ConfigEdit { .. }
            | Write::ConfigUnset { .. }
            | Write::ConfigTheme { .. } => None,
        }
    };
}

impl Write {
    pub(crate) fn run(&self) -> anyhow::Result<WriteResult> {
        self.run_with(
            SteerDeliveryContext::Offline,
            None,
            |machine, sender, change| {
                use loopflow_execution::machine::client::Connection;
                match sender {
                    Some(sender) => Remote::request(machine, sender, change),
                    None => Connection::open_peer(machine, None)?.request(change),
                }
            },
        )
    }

    pub(crate) fn run_with(
        &self,
        steering: SteerDeliveryContext<'_>,
        key: Option<&str>,
        save: impl FnOnce(&Machine, Option<Sender>, &Write) -> anyhow::Result<Response>,
    ) -> anyhow::Result<WriteResult> {
        match self {
            Self::RunAdmit(request) => {
                return self.run_admission(request, steering, key, save);
            }
            Self::RunAnswer {
                work_id,
                machine: Some(expected),
                ..
            } => {
                use super::work_route::{
                    is_local_machine, pinned_work_route, require_local_machine,
                };
                let Some(work) = work_id else {
                    require_local_machine(expected)?;
                    return self.execute(None, None, steering, key);
                };
                let route = pinned_work_route(work.as_str(), None, expected)?;
                if is_local_machine(expected)? {
                    return self.execute(None, None, steering, key);
                }
                let (peer, sender) = super::read::peer_of(&route)?;
                let response = save(&peer, Some(sender), self)?;
                return Ok(WriteResult::RunAnswer(serde_json::from_value(
                    response.result,
                )?));
            }
            Self::WorkspaceCommit {
                machine: Some(id), ..
            }
            | Self::WorkspaceSync {
                machine: Some(id), ..
            }
            | Self::WorkspaceFileSave {
                machine: Some(id), ..
            }
            | Self::SteerRetract {
                machine: Some(id), ..
            }
            | Self::SessionRename {
                machine: Some(id), ..
            }
            | Self::SessionBind {
                machine: Some(id), ..
            }
            | Self::SessionTurnFork {
                machine: Some(id), ..
            } => {
                let Some(peer) = super::work_route::explicit_peer(id)? else {
                    return self.execute(None, None, steering, key);
                };
                let answer = save(&peer, None, &self.unpinned())?.result;
                return Ok(match self {
                    Self::WorkspaceCommit { .. } => {
                        WriteResult::WorkspaceCommit(serde_json::from_value(answer)?)
                    }
                    Self::WorkspaceSync { .. } => {
                        WriteResult::WorkspaceSync(serde_json::from_value(answer)?)
                    }
                    Self::WorkspaceFileSave { .. } => {
                        WriteResult::WorkspaceFileSave(serde_json::from_value(answer)?)
                    }
                    Self::SessionRename { .. } => {
                        WriteResult::SessionRename(serde_json::from_value(answer)?)
                    }
                    Self::SessionBind { .. } => {
                        WriteResult::SessionBind(serde_json::from_value(answer)?)
                    }
                    Self::SessionTurnFork { .. } => {
                        WriteResult::SessionTurnFork(serde_json::from_value(answer)?)
                    }
                    _ => WriteResult::SteerRetract(serde_json::from_value(answer)?),
                });
            }
            Self::SteerSend {
                target,
                work_id,
                machine: Some(id),
                ..
            } => {
                let Some(peer) = super::work_route::explicit_peer(id)? else {
                    return self.execute(None, None, steering, key);
                };
                let work = match target {
                    SteerTarget::Work { work_id } => Some(work_id.clone()),
                    _ => work_id.clone(),
                };
                let repository = steer_repository(target, work.as_ref())?;
                let remote = Remote::new(peer, repository, self.unpinned(), false, None)?;
                return Ok(WriteResult::SteerSend(remote.call_with(
                    |peer, sender, change| save(peer, Some(sender), change),
                )?));
            }
            _ => {}
        }
        let Some(remote) = self.remote()? else {
            return self.execute(None, None, steering, key);
        };
        let save = |machine: &Machine, sender, change: &Write| save(machine, Some(sender), change);
        Ok(match self {
            Self::TaskSave { .. } => WriteResult::TaskSave(remote.call_with(save)?),
            Self::SteerSend { .. } => WriteResult::SteerSend(remote.call_with(save)?),
            Self::WorkAttend { .. } => WriteResult::WorkAttend(remote.call_with(save)?),
            Self::WorkAuto { .. } => WriteResult::WorkAuto(remote.call_with(save)?),
            Self::RunPause { .. } => WriteResult::RunPause(remote.call_with(save)?),
            Self::RunAnswer { .. } => WriteResult::RunAnswer(remote.call_with(save)?),
            Self::SteerRetract { .. } => WriteResult::SteerRetract(remote.call_with(save)?),
            Self::SessionRename { .. } => WriteResult::SessionRename(remote.call_with(save)?),
            Self::SessionBind { .. } => WriteResult::SessionBind(remote.call_with(save)?),
            Self::SessionTurnFork { .. } => WriteResult::SessionTurnFork(remote.call_with(save)?),
            _ => return self.execute(Some(remote), None, steering, key),
        })
    }

    fn run_admission(
        &self,
        request: &RunAdmitRequest,
        steering: SteerDeliveryContext<'_>,
        key: Option<&str>,
        save: impl FnOnce(&Machine, Option<Sender>, &Write) -> anyhow::Result<Response>,
    ) -> anyhow::Result<WriteResult> {
        use loopflow_execution::engine::creation;
        use loopflow_execution::store;
        use loopflow_storage::sqlite::{creation::CreationDispatch, run_admission::KIND};

        // A gateway matches its submitted payload, not the owner's rewritten
        // checkout and canonical Work ID. Destination is checked separately.
        let identity = creation::identity(
            KIND,
            &request.creation_id,
            &(
                &request.work_id,
                &request.flow,
                &request.from,
                &request.agent,
                request.approve,
            ),
            true,
        )?;
        let lock = creation::dispatch_lock(&request.creation_id)?;
        let registry = store::read_existing_registry()?;
        let saved = if let Some(registry) = &registry {
            if registry
                .sqlite
                .creation_receipt(&request.creation_id)?
                .is_some()
            {
                let here = registry.sqlite.saved_local_machine()?.id;
                check_admission_destination(request, &here)?;
                return self.execute(None, None, steering, key);
            }
            registry.sqlite.creation_dispatch(&request.creation_id)?
        } else {
            None
        };
        let recovering = saved.is_some();
        let dispatch = if let Some(saved) = saved {
            check_admission_destination(request, &saved.destination)?;
            if identity.fingerprint != saved.fingerprint {
                return Err(Error::new(
                    ErrorCode::Conflict,
                    format!(
                        "creation request {} has different content",
                        request.creation_id
                    ),
                )
                .into());
            }
            saved
        } else {
            let route =
                super::work_route::route_to(request.work_id.as_str(), request.machine.as_ref())?;
            let Some(route) = route else {
                return self.execute(None, None, steering, key);
            };
            let dispatch = CreationDispatch {
                fingerprint: identity.fingerprint,
                destination: route.machine_id,
                repository: route.repository_id,
                task: route.task_id,
            };
            let registry = loopflow_execution::runtime::block_on(store::open_store(
                &store::storage_config_from_env()?,
            ))?;
            registry
                .sqlite
                .record_creation_dispatch(&request.creation_id, &dispatch)?;
            dispatch
        };
        drop(lock);

        let send = || {
            let machine = super::work_route::owner_machine(&dispatch.destination)?;
            let mut forwarded = request.clone();
            forwarded.work_id = WorkId::parse(dispatch.task.as_str())?;
            forwarded.machine = Some(dispatch.destination.clone());
            let remote = Remote::new(
                machine,
                dispatch.repository,
                Self::RunAdmit(forwarded),
                true,
                None,
            )?;
            Ok(WriteResult::RunAdmit(remote.call_with(
                |peer, sender, write| save(peer, Some(sender), write),
            )?))
        };
        send().map_err(|error: anyhow::Error| {
            if recovering
                && Error::refused(&error, ErrorCode::Unavailable).code == ErrorCode::Unavailable
            {
                super::work_route::creation_outcome_unknown(&dispatch.destination, &error).into()
            } else {
                error
            }
        })
    }

    pub(crate) fn run_resident(
        self,
        steering: SteerDeliveryContext<'_>,
    ) -> anyhow::Result<WriteResult> {
        match self {
            Self::SteerRetract { .. }
            | Self::WorkspaceCommit { .. }
            | Self::WorkspaceSync { .. }
            | Self::WorkspaceFileSave { .. }
            | Self::SessionRename { .. }
            | Self::SessionBind { .. }
            | Self::SessionTurnFork { .. } => self.execute(None, None, steering, None),
            _ => unreachable!("only resident writes are dispatched here"),
        }
    }

    fn workspace_id(&self) -> Option<&WorkspaceId> {
        match self {
            Self::WorkspaceCommit { workspace_id, .. }
            | Self::WorkspaceSync { workspace_id, .. }
            | Self::WorkspaceFileSave { workspace_id, .. } => Some(workspace_id),
            _ => None,
        }
    }

    /// This write as sent to the Machine it named: nothing left to forward.
    fn unpinned(&self) -> Self {
        let mut write = self.clone();
        if let Self::WorkspaceCommit { machine, .. }
        | Self::WorkspaceSync { machine, .. }
        | Self::WorkspaceFileSave { machine, .. }
        | Self::SteerRetract { machine, .. }
        | Self::SteerSend { machine, .. }
        | Self::SessionRename { machine, .. }
        | Self::SessionBind { machine, .. }
        | Self::SessionTurnFork { machine, .. } = &mut write
        {
            *machine = None;
        }
        write
    }

    /// The Machine a Task or Session write goes to when its Work runs
    /// elsewhere, with the write naming that Work exactly. `None` runs it here.
    /// A Work steer handles its carrier fallback inside `steer_task` instead.
    fn remote(&self) -> anyhow::Result<Option<Remote>> {
        use loopflow_execution::machine::task::{
            remote_ownership_writer, remote_pause, remote_task,
        };
        let (route, launching) = match self {
            Self::SessionResume { .. } | Self::SessionNew { .. } => return self.remote_session(),
            Self::TaskRun { issue, .. } | Self::TaskAutoOn { issue, .. } => {
                (remote_task(issue, None)?, true)
            }
            Self::TaskPause { issue, directory } => (remote_pause(issue, Some(directory))?, false),
            Self::WorkAttend {
                work_id, machine, ..
            }
            | Self::RunPause {
                work_id, machine, ..
            } => (
                super::work_route::route_to(work_id.as_str(), machine.as_ref())?,
                false,
            ),
            Self::RunContinue {
                work_id, machine, ..
            } => (
                super::work_route::route_to(work_id.as_str(), machine.as_ref())?,
                true,
            ),
            Self::WorkAuto {
                work_id,
                auto,
                machine,
                ..
            } => (
                super::work_route::route_to(work_id.as_str(), machine.as_ref())?,
                *auto,
            ),
            Self::RunAnswer {
                work_id: Some(work),
                ..
            } => (remote_task(work.as_str(), None)?, false),
            Self::TaskSave {
                issue, directory, ..
            } => (remote_task(issue, Some(directory))?, false),
            Self::SteerSend {
                target: SteerTarget::Session { .. },
                work_id: Some(work),
                ..
            }
            | Self::SteerRetract {
                work_id: Some(work),
                ..
            }
            | Self::SessionRename {
                work_id: Some(work),
                ..
            }
            | Self::SessionBind {
                work_id: Some(work),
                ..
            }
            | Self::SessionTurnFork {
                work_id: Some(work),
                ..
            } => (remote_task(work.as_str(), None)?, false),
            Self::TaskAutoOff { issue, .. } => (remote_task(issue, None)?, false),
            Self::TaskClaim { issue, .. } | Self::TaskUnassign { issue, .. } => {
                (remote_ownership_writer(issue, None)?, false)
            }
            Self::WorkClaim { work_id } | Self::WorkUnassign { work_id } => {
                (remote_ownership_writer(work_id.as_str(), None)?, false)
            }
            _ => return Ok(None),
        };
        let Some(route) = route else {
            return Ok(None);
        };
        let source = if matches!(
            self,
            Self::TaskAutoOn { .. } | Self::WorkAuto { auto: true, .. }
        ) {
            loopflow_execution::runtime::block_on(
                loopflow_execution::machine::task::resolve_task_source(Some(
                    route.task_id.as_str(),
                )),
            )?
        } else {
            None
        };
        let mut write = self.clone();
        if let Self::TaskRun { issue, .. }
        | Self::TaskSave { issue, .. }
        | Self::TaskAutoOn { issue, .. }
        | Self::TaskPause { issue, .. }
        | Self::TaskAutoOff { issue, .. }
        | Self::TaskClaim { issue, .. }
        | Self::TaskUnassign { issue, .. } = &mut write
        {
            *issue = route.task_id.to_string();
        }
        let machine = find_machine(route.machine_id.as_str())?;
        Remote::new(machine, route.repository_id, write, launching, source).map(Some)
    }

    /// A conversation that lives on another Machine, prepared there. A named
    /// Task decides the Machine, wherever its Session last moved; otherwise
    /// `lf` routes the spelling as it would from a terminal.
    fn remote_session(&self) -> anyhow::Result<Option<Remote>> {
        let (directory, task) = match self {
            Self::SessionResume {
                directory, task, ..
            }
            | Self::SessionNew {
                directory, task, ..
            } => (directory, task),
            _ => return Ok(None),
        };
        let (machine, route, wave, repository) = match task {
            Some(task) => {
                let Some(route) =
                    loopflow_execution::machine::task::remote_task(task, Some(directory))?
                else {
                    return Ok(None);
                };
                (route.machine_id.clone(), Some(route), None, None)
            }
            None => {
                let (cli, args) = self.session_spelling()?;
                let Some(forward) = super::work_route::forward(&cli, &args, directory)? else {
                    return Ok(None);
                };
                (
                    forward.machine,
                    forward.route,
                    forward.wave,
                    forward.repository,
                )
            }
        };
        let machine = match route.as_ref().map(|route| &route.source) {
            Some(loopflow_execution::durable::TaskExecutionSource::Owner) => {
                super::work_route::owner_machine(&machine)?
            }
            _ => find_machine(machine.as_str())?,
        };
        let repository = match repository.or(route.as_ref().map(|route| route.repository_id.clone())) {
            Some(repository) => repository,
            None => loopflow_execution::machine::task::current_repository(directory)?
                .ok_or_else(|| {
                    anyhow!(
                        "this Session runs on Machine {}; run `lf repo` here so it can address the repository",
                        machine.id
                    )
                })?,
        };
        let mut write = self.clone();
        if let (Self::SessionResume { task, .. } | Self::SessionNew { task, .. }, Some(route)) =
            (&mut write, &route)
        {
            *task = Some(route.task_id.to_string());
        }
        if let Self::SessionResume { wave: resumed, .. } = &mut write {
            *resumed = resumed.take().or(wave);
        }
        let mut remote = Remote::new(machine, repository, write, false, None)?;
        remote.route = route;
        Ok(Some(remote))
    }

    /// `session.resume` / `session.new`: the conversation prepared where it
    /// lives, no provider started.
    fn prepare_session(
        &self,
        remote: Option<Remote>,
    ) -> anyhow::Result<loopflow_execution::ops::session::SessionRecord> {
        let Some(remote) = remote else {
            let (cli, _) = self.session_spelling()?;
            return super::session::prepared(&cli, self.directory());
        };
        super::ssh::prepared_remotely(remote.call()?, &remote.machine, remote.route.as_ref())
    }

    /// The Session preparation as `lf` spells it. Its local preparation still
    /// reads Clap's Session arguments; nothing sends this spelling.
    fn session_spelling(&self) -> anyhow::Result<(crate::lf::Cli, Vec<String>)> {
        let mut args = vec![
            "lf".to_owned(),
            "--cwd".to_owned(),
            self.directory().display().to_string(),
        ];
        let words: Vec<&str> = match self {
            Self::SessionResume {
                id,
                task,
                wave,
                agent,
                ..
            } => {
                let mut words = Vec::new();
                if let Some(agent) = agent {
                    words.extend(["--agent", agent]);
                }
                words.extend(["session", "resume"]);
                if id.is_none() && task.is_none() && wave.is_none() {
                    words.push("--repository");
                }
                words.extend(id.as_deref());
                if let Some(task) = task {
                    words.extend(["--work", task]);
                }
                if let Some(wave) = wave {
                    words.extend(["--work", wave]);
                }
                words.extend(["--prepare", "--json"]);
                words
            }
            Self::SessionNew {
                id,
                agent,
                request_id,
                ..
            } => {
                let mut words = Vec::new();
                if let Some(agent) = agent {
                    words.extend(["--agent", agent]);
                }
                words.extend([
                    "session",
                    "restart",
                    id,
                    "--prepare",
                    "--json",
                    "--request-id",
                    request_id,
                ]);
                words
            }
            _ => anyhow::bail!("not a Session preparation"),
        };
        args.extend(words.into_iter().map(str::to_owned));
        let mut cli = <crate::lf::Cli as clap::Parser>::try_parse_from(&args)
            .and_then(crate::lf::Cli::checked)?;
        super::work_route::resolve_navigation(&mut cli, self.directory())?;
        Ok((cli, args))
    }

    /// What the command reads from stdin.
    pub fn input(&self) -> Option<&str> {
        match self {
            Self::TaskSave { content, .. } => Some(content),
            Self::DesktopDashboardSlots { slots, .. } => Some(slots),
            _ => None,
        }
    }

    pub(crate) fn directory(&self) -> &Path {
        directory_of!(self).map_or(Path::new("/"), PathBuf::as_path)
    }

    pub(crate) fn directory_mut(&mut self) -> Option<&mut PathBuf> {
        directory_of!(self)
    }
}

/// Where Work filed under a parent goes: the checkout here, and the Wave or
/// Task it hangs from. A repository's Work as parent files top-level.
struct ParentScope {
    directory: PathBuf,
    wave: Option<String>,
    parent: Option<String>,
}

fn parent_scope(parent: &WorkId) -> anyhow::Result<ParentScope> {
    use loopflow_storage::steer::SteerOwner;
    let missing = || {
        Error::new(
            ErrorCode::NotFound,
            format!("Work {parent} was not found on this Machine"),
        )
    };
    let store = loopflow_execution::machine::task::read_registry()?.ok_or_else(missing)?;
    Ok(match store.steer_owner(parent)?.ok_or_else(missing)? {
        SteerOwner::Repository(path) => ParentScope {
            directory: path.into(),
            wave: None,
            parent: None,
        },
        SteerOwner::Wave(id) => {
            let wave = store.get_wave(&id)?.ok_or_else(missing)?;
            ParentScope {
                directory: wave.repo().to_string().into(),
                wave: Some(wave.slug().to_string()),
                parent: None,
            }
        }
        SteerOwner::Task(_) => ParentScope {
            directory: work_repository(parent)?,
            wave: None,
            parent: Some(parent.to_string()),
        },
    })
}

/// The repository checkout here of the Work an ID names.
fn work_repository(work: &WorkId) -> anyhow::Result<PathBuf> {
    work_checkout(&TaskId::from_raw(work.as_str()))?.ok_or_else(|| {
        Error::new(
            ErrorCode::NotFound,
            format!("Work {work} has no checkout on this Machine"),
        )
        .into()
    })
}

fn complete(
    repository: &Path,
    issue: &str,
    children: Option<loopflow_storage::sqlite::children::ChildPolicy>,
) -> anyhow::Result<super::waves::TaskCompleted> {
    super::waves::task_completed(loopflow_execution::ops::task::task_complete(
        repository, issue, None, children,
    )?)
}

fn update(
    repository: &Path,
    issue: &str,
    notes: &Option<String>,
    rank: Option<u32>,
) -> anyhow::Result<loopflow_execution::ops::task::TaskEdit> {
    Ok(loopflow_execution::ops::task::task_edit(
        repository,
        issue,
        None,
        super::mutation::task_edit_update(&None, notes, rank, &None),
        None,
    )?)
}

fn abandon(repository: &Path, issue: &str) -> anyhow::Result<String> {
    Ok(loopflow_execution::ops::task::task_abandon(
        repository, issue, false, None, None,
    )?)
}

/// The generation this answer lands on, and where the process carrying the
/// answered Run starts: the Task's checkout repository here. With no waiting
/// checkpoint there is nothing to carry, and the answer is read from wherever
/// this process is. A named generation passes through unread, for the carrier
/// to refuse; an unnamed one must be found here.
fn answer_target(
    work: Option<&WorkId>,
    reply: &CheckpointReplyRequest,
) -> anyhow::Result<(u64, PathBuf)> {
    use loopflow_storage::{sqlite::runs::CheckpointReading, StoreError};

    let reading = match loopflow_execution::machine::task::read_registry()? {
        Some(store) => store.checkpoint(&reply.run_step_id, reply.generation, work),
        None => Err(StoreError::NotFound),
    };
    let (generation, task) = match reading {
        Ok(CheckpointReading::Waiting {
            task, generation, ..
        }) => (generation, Some(task)),
        Ok(CheckpointReading::Answered(answer)) => (answer.generation, None),
        Err(error) => match reply.generation {
            Some(generation) => (generation, None),
            None => return Err(Error::written(&error.into()).into()),
        },
    };
    let directory = match task.map(|task| work_checkout(&task)).transpose()? {
        Some(Some(path)) => path,
        _ => std::env::current_dir()?,
    };
    Ok((generation, directory))
}

/// This Machine's checkout of the repository a Task belongs to.
fn work_checkout(task: &TaskId) -> anyhow::Result<Option<PathBuf>> {
    let Some(store) = loopflow_execution::machine::task::read_registry()? else {
        return Ok(None);
    };
    Ok(store
        .work_repository_path(Some(task), None)?
        .map(PathBuf::from))
}

fn carry_checkpoint_reply(
    work: Option<&WorkId>,
    reply: &CheckpointReplyRequest,
    session: Option<&LfSessionId>,
    sender: Option<&Sender>,
) -> anyhow::Result<CheckpointReplyResult> {
    let from = sender
        .map(|sender| {
            MachineId::parse(&sender.selection.profile.origin)
                .map_err(|_| Error::new(ErrorCode::Invalid, "The sender has an invalid Machine ID"))
        })
        .transpose()?;
    let (generation, directory) = answer_target(work, reply)?;
    let args = [
        "run".into(),
        "answer".into(),
        "--json".into(),
        format!("--generation={generation}"),
    ]
    .into_iter()
    .chain(work.map(|work| format!("--work={work}")))
    .chain(session.map(|session| format!("--session={session}")))
    .chain([
        "--".into(),
        reply.run_step_id.to_string(),
        reply.value.clone(),
    ])
    .collect::<Vec<_>>();
    // A continuation uses the owner's settings. Only the answer's attribution
    // comes from the sender, even if the carrier inherits a caller's environment.
    let from = from.map_or_else(String::new, |from| from.to_string());
    Ok(launch::start_with(
        &directory,
        &args,
        &[(super::graph::ANSWERED_FROM_ENV.into(), from)],
    )?)
}

fn check_admission_destination(
    request: &RunAdmitRequest,
    destination: &MachineId,
) -> anyhow::Result<()> {
    if let Some(expected) = &request.machine {
        if expected != destination {
            return Err(admission_destination_conflict(expected, destination).into());
        }
    }
    Ok(())
}

fn admission_destination_conflict(expected: &MachineId, destination: &MachineId) -> Error {
    Error::new(
        ErrorCode::Conflict,
        format!("Run admission names Machine {expected}, but is pinned to {destination}"),
    )
}

/// A Task or Session write for the Machine that runs its Work.
#[derive(Debug)]
pub(super) struct Remote {
    machine: Machine,
    change: Write,
    sender: Sender,
    /// The Task this Machine routed the change for, as it knows it.
    route: Option<loopflow_execution::durable::TaskExecutionRoute>,
}

impl Remote {
    /// `change` for `machine`'s checkout of `repository`, with what this `lf`
    /// runs with and, for a launch, the secrets `forward` names. Its files are
    /// delivered to `machine` now.
    pub(super) fn new(
        machine: Machine,
        repository: loopflow_model::durable::RepositoryId,
        change: Write,
        launching: bool,
        source: Option<loopflow_execution::ops::task::remote::TaskSource>,
    ) -> anyhow::Result<Self> {
        // What this Machine runs with comes from its own checkout of the
        // repository. A client may name the owner's checkout path, which
        // does not exist here.
        let local = super::work_route::repository_path(&repository)
            .unwrap_or_else(|_| change.directory().to_path_buf());
        let selection = Selection::capture(&local, source)?;
        let secrets = match launching {
            true => {
                let mut forwarded = loopflow_execution::machine::forward::read(&local)?;
                let mut secrets = forwarded.take_secrets();
                // Sign-in advice a launch there prints names it as this Machine does.
                secrets.carry_launcher_name(machine.name());
                let mut notices = Vec::new();
                loopflow_execution::machine::forward::deliver(&machine, &forwarded, &mut notices)?;
                for line in String::from_utf8_lossy(&notices).lines() {
                    loopflow_execution::journal::request::diagnostic(format_args!("{line}"));
                }
                secrets
            }
            false => Secrets::default(),
        };
        Ok(Self {
            machine,
            change,
            sender: Sender {
                repository,
                selection,
                secrets,
            },
            route: None,
        })
    }

    /// The answer of the destination's server; nothing runs here instead.
    pub(super) fn call<T: DeserializeOwned>(&self) -> anyhow::Result<T> {
        self.call_with(Self::request)
    }

    fn call_with<T: DeserializeOwned>(
        &self,
        send: impl FnOnce(&Machine, Sender, &Write) -> anyhow::Result<Response>,
    ) -> anyhow::Result<T> {
        let answer = send(&self.machine, self.sender.clone(), &self.change)?;
        Ok(serde_json::from_value(answer.result)?)
    }

    fn request(machine: &Machine, sender: Sender, change: &Write) -> anyhow::Result<Response> {
        loopflow_execution::machine::client::Connection::open_on(machine, sender, None)?
            .request(change)
    }
}

/// Ask the local server for a steer reading, which can see held-terminal drafts.
pub(super) fn steer_delivery(
    store: &loopflow_storage::sqlite::SqliteStore,
    steer: &loopflow_model::id::SteerId,
) -> anyhow::Result<SteerDelivery> {
    use loopflow_model::contract::Steer;

    let saved = match steer_read::<Option<Steer>>(super::read::Read::SteerGet {
        steer_id: steer.clone(),
        work_id: None,
        machine: None,
    })? {
        Some(saved) => saved,
        None => {
            let _snapshot = store.read_snapshot()?;
            SteerDeliveryContext::Offline.steer(store, steer)?
        }
    };
    let saved = saved.with_context(|| format!("Steer {steer} is absent from this Machine"))?;
    Ok(SteerDelivery {
        reached: SteerReached::Owner,
        runs_on: None,
        sentence: saved.sentence,
        sessions: saved.deliveries,
    })
}

pub(super) fn steer_read<T: DeserializeOwned>(
    operation: impl Serialize,
) -> anyhow::Result<Option<T>> {
    use loopflow_execution::machine::client::{service_is_stopped, Connection};

    let mut server = match Connection::open() {
        Ok(server) => server,
        Err(error) if service_is_stopped(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let answer = server.query(operation)?;
    Ok(Some(serde_json::from_value(answer.result)?))
}

/// Resolve the Task for the CLI or a served request. A Machine receiving
/// a forwarded request can save or sync the steer, but never forwards it again.
pub(super) fn steer_task(
    repo: &Path,
    issue: &str,
    wave: Option<&str>,
    message: &str,
    delivery: loopflow_storage::steer::SteerDeliveryMode,
    sender: Option<&Sender>,
    steering: Option<SteerDeliveryContext<'_>>,
) -> anyhow::Result<SteerReceipt> {
    use super::work_route::TaskPeer;
    use crate::server::wire::Operation;
    use loopflow_execution::engine::{Error, ErrorCode};

    loopflow_execution::ops::task::validate_task_comment_input(message)
        .map_err(|error| Error::new(ErrorCode::Invalid, error.to_string()))?;
    let (store, task) = loopflow_execution::runtime::block_on(
        loopflow_execution::ops::task::resolve_saved_task(repo, wave, issue),
    )
    .with_context(|| format!("resolving Task {issue}"))?;
    let participant = match sender {
        Some(sender) => sender.selection.participant.clone(),
        None => loopflow_execution::config::participant_name_in(repo)?,
    };
    let save = |fallback| {
        loopflow_execution::runtime::block_on(task::steer(
            &store,
            &task,
            message,
            delivery,
            participant,
            fallback,
            |store, steer| match steering {
                Some(context) => Ok(context.read(store, steer)?),
                None => steer_delivery(store, steer),
            },
        ))
    };
    let Some(peer) = TaskPeer::resolve(&store.sqlite, &task.id)? else {
        return save(None);
    };
    let name = peer.runs_on.machine.name();
    let until = Some(TaskPeer::deadline());
    let open = match sender {
        None => peer.connect(repo, &task, until),
        Some(_) if peer.registered.is_none() => Err(anyhow!("{name} is not registered here")),
        Some(_) => Err(anyhow!("{name} now runs the Task")),
    };
    let mut connection = match open {
        Ok(connection) => connection,
        Err(error) => {
            return save(Some((peer.runs_on.machine, format!("{error:#}"))));
        }
    };

    // Once transmitted, the owner may have saved it even if the reply is lost.
    let change = Write::SteerSend {
        target: SteerTarget::Work {
            work_id: WorkId::parse(task.id.as_str())?,
        },
        body: message.to_owned(),
        delivery,
        work_id: None,
        machine: None,
    };
    let mut receipt: SteerReceipt = connection
        .request_until(Operation::Write(change), until)
        .and_then(|answer| Ok(serde_json::from_value(answer.result)?))
        .map_err(|error| Error::refused(&error, ErrorCode::OutcomeUnknown))?;
    if receipt.delivery.reached == SteerReached::Owner {
        receipt.delivery.sentence = format!("{name} · {}", receipt.delivery.sentence);
        receipt.delivery.runs_on = Some(peer.runs_on.machine);
    }
    Ok(receipt)
}

/// `steer.send` on this Machine: the target names where it is saved, so a
/// client needs no checkout path.
fn send_steer(
    target: &SteerTarget,
    body: &str,
    delivery: loopflow_storage::steer::SteerDeliveryMode,
    sender: Option<&Sender>,
    steering: SteerDeliveryContext<'_>,
) -> anyhow::Result<SteerReceipt> {
    use loopflow_execution::engine::session::{self, SteerScope};
    use loopflow_storage::steer::SteerOwner;

    let store = loopflow_execution::runtime::block_on(loopflow_execution::store::open_store(
        &loopflow_execution::store::storage_config_from_env()?,
    ))?;
    let store = std::sync::Arc::new(store);
    let participant = sender.and_then(|sender| sender.selection.participant.as_deref());
    let wave_name;
    let (directory, scope) = match target {
        SteerTarget::Session { session_id } => {
            // A missing row is refused by the scope itself.
            let directory = store.sqlite.session(session_id.as_str())?.map_or_else(
                || PathBuf::from("/"),
                |session| session.repo.map_or(session.cwd, PathBuf::from),
            );
            (directory, SteerScope::Session(session_id.as_str()))
        }
        SteerTarget::Work { work_id } => match store.sqlite.steer_owner(work_id)? {
            Some(SteerOwner::Task(task)) => {
                let task = store
                    .sqlite
                    .task(&task)?
                    .ok_or_else(|| steer_target_missing(work_id))?;
                let repo = loopflow_execution::ops::task::repository_for_task(&store, &task)?;
                return steer_task(
                    &repo,
                    task.id.as_str(),
                    None,
                    body,
                    delivery,
                    sender,
                    Some(steering),
                );
            }
            Some(SteerOwner::Wave(wave)) => {
                let wave = store
                    .sqlite
                    .get_wave(&wave)?
                    .ok_or_else(|| steer_target_missing(work_id))?;
                wave_name = wave.name().to_string();
                (PathBuf::from(wave.repo()), SteerScope::Wave(&wave_name))
            }
            Some(SteerOwner::Repository(repo)) => (PathBuf::from(repo), SteerScope::Repository),
            None => return Err(steer_target_missing(work_id).into()),
        },
        _ => return Err(Error::new(ErrorCode::Invalid, "Unsupported steer target").into()),
    };
    Ok(loopflow_execution::runtime::block_on(session::steer(
        &store,
        &directory,
        scope,
        body,
        delivery,
        participant,
        |store, steer| Ok(steering.read(store, steer)?),
    ))?)
}

fn steer_target_missing(work: &WorkId) -> Error {
    Error::new(ErrorCode::NotFound, format!("Work {work} was not found"))
}

/// The repository a steer for another Machine addresses, from this Machine's
/// plan of the Work or its record of the Session.
fn steer_repository(
    target: &SteerTarget,
    work: Option<&WorkId>,
) -> anyhow::Result<loopflow_model::durable::RepositoryId> {
    use loopflow_storage::steer::SteerOwner;
    let store =
        loopflow_execution::machine::task::read_registry()?.context("Work registry is absent")?;
    let path = match work {
        Some(work) => match store.steer_owner(work)? {
            Some(SteerOwner::Task(task)) => {
                let task = store
                    .task(&task)?
                    .ok_or_else(|| steer_target_missing(work))?;
                return Ok(task.repository_id);
            }
            Some(SteerOwner::Wave(wave)) => {
                store.get_wave(&wave)?.map(|wave| wave.repo().to_string())
            }
            Some(SteerOwner::Repository(repo)) => Some(repo),
            None => return Err(steer_target_missing(work).into()),
        },
        None => match target {
            SteerTarget::Session { session_id } => store
                .session(session_id.as_str())?
                .and_then(|session| session.repo),
            _ => None,
        },
    };
    let path = path.ok_or_else(|| {
        Error::new(
            ErrorCode::Invalid,
            "A Session on another Machine requires work_id",
        )
    })?;
    Ok(store
        .repository_identity(&path)?
        .with_context(|| format!("repository {path} has no identity on this Machine"))?
        .id)
}

/// `run.continue` for Work that just arrived on another Machine.
pub(super) fn continue_work(work: &str, from: Option<&str>) -> anyhow::Result<task::TaskRun> {
    let write = Write::RunContinue {
        work_id: WorkId::parse(work)?,
        flow: None,
        from: from.map(str::to_owned),
        agent: None,
        machine: None,
    };
    let WriteResult::RunContinue(run) = write.run()? else {
        unreachable!("run.continue answers with a run")
    };
    Ok(*run)
}

pub(crate) fn find_machine(selector: &str) -> anyhow::Result<Machine> {
    loopflow_execution::runtime::block_on(
        loopflow_execution::machine::connection::find_registered_machine(selector),
    )
}

#[cfg(test)]
mod tests {
    use super::Write;

    #[test]
    fn protocol_p1_recovers_admission_from_its_frozen_origin_after_a_move() {
        use super::{Error, ErrorCode, RunAdmitRequest, SteerDeliveryContext, WriteResult};
        use crate::lf::commands::read::Read;
        use loopflow_execution::machine::{client::Response, task::remote_task};
        use loopflow_execution::store::{machines, opening};
        use loopflow_model::{
            durable::{MachineId, TaskId},
            id::TraceId,
        };
        use loopflow_storage::work::task::NewTask;
        use loopflow_test_support::TestRepo;
        use serde_json::{json, Value};

        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let repo = TestRepo::new();
        let store = opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
        let origin = MachineId::new();
        let next_owner = MachineId::new();
        machines::add_machine(&store, &origin, "origin-ssh", "origin").unwrap();
        machines::add_machine(&store, &next_owner, "next-ssh", "next").unwrap();
        let directory = repo.path().canonicalize().unwrap();
        let path = directory.to_str().unwrap();
        let project =
            loopflow_execution::test_support::seed_wave_project(&store, path, "inbox").unwrap();
        let repository = store.repository_id(path).unwrap().unwrap();
        let work = TaskId::new();
        store
            .create_task(&NewTask {
                id: work.clone(),
                title: "Pinned Run".into(),
                description: String::new(),
                repository_id: repository.clone(),
                project_id: Some(project.id),
                parent_task_id: None,
                due_date: None,
            })
            .unwrap();
        let place = |machine: &str| {
            loopflow_execution::config::files::update(
                &home.path().join("config.yaml"),
                |document| {
                    loopflow_execution::config::settings::insert(
                        document,
                        &["machine", "tasks"],
                        machine.into(),
                    );
                    Ok(())
                },
            )
            .unwrap();
        };

        let request = RunAdmitRequest {
            creation_id: "req-1".into(),
            work_id: loopflow_model::id::WorkId::parse(work.as_str()).unwrap(),
            machine: None,
            flow: None,
            from: None,
            agent: None,
            approve: false,
        };
        let recover = |machine| Read::CreationGet {
            creation_id: request.creation_id.clone(),
            work_id: Some(work.to_string()),
            machine,
        };
        let announce = Write::RunAdmit(request.clone());
        let run = |change: &Write, result: anyhow::Result<Response>| {
            change.run_with(
                SteerDeliveryContext::Offline,
                None,
                |peer, sender, write| {
                    let Write::RunAdmit(forwarded) = write else {
                        panic!("expected admission")
                    };
                    assert_eq!(peer.id, origin);
                    assert_eq!(forwarded.machine.as_ref(), Some(&origin));
                    assert_eq!(forwarded.work_id.as_str(), work.as_str());
                    assert_eq!(sender.unwrap().repository, repository);
                    let frozen = store
                        .creation_dispatch(&request.creation_id)
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        frozen.destination, origin,
                        "freeze before the carrier sends"
                    );
                    result
                },
            )
        };
        let refused = |error: anyhow::Error| error.downcast::<Error>().unwrap().code;

        place("origin");
        let lost = Error::new(ErrorCode::OutcomeUnknown, "reply dropped");
        assert_eq!(
            refused(run(&announce, Err(lost.into())).unwrap_err()),
            ErrorCode::OutcomeUnknown
        );
        assert!(store
            .creation_receipt(&request.creation_id)
            .unwrap()
            .is_none());

        place("next");
        assert_eq!(
            remote_task(work.as_str(), Some(&directory))
                .unwrap()
                .unwrap()
                .machine_id,
            next_owner
        );
        let checkpoint = super::CheckpointReplyRequest {
            run_step_id: loopflow_model::id::RunStepId::new(),
            generation: Some(1),
            value: "continue".into(),
        };
        let pinned_reply = Write::RunAnswer {
            work_id: Some(loopflow_model::id::WorkId::parse(work.as_str()).unwrap()),
            machine: Some(origin.clone()),
            reply: checkpoint.clone(),
            session_id: None,
        };
        let Err(error) = pinned_reply.run_with(SteerDeliveryContext::Offline, None, |_, _, _| {
            panic!("a moved checkpoint must not be sent to either Machine")
        }) else {
            panic!("a pinned reply must refuse after a Work move");
        };
        let error = error.downcast::<Error>().unwrap();
        assert_eq!(error.code, ErrorCode::Conflict);
        assert_eq!(error.data.unwrap()["reason"], "moved");
        let response = |result| Response {
            trace_id: TraceId::new(),
            result,
            revisions: None,
        };
        let readback = Read::CheckpointGet {
            run_step_id: checkpoint.run_step_id,
            generation: checkpoint.generation.unwrap(),
            work_id: Some(loopflow_model::id::WorkId::parse(work.as_str()).unwrap()),
            machine: Some(origin.clone()),
        };
        let waiting = json!({"kind": "waiting"});
        assert_eq!(
            readback
                .read_with(None, &|| false, |peer, sender, _| {
                    assert_eq!(peer.id, origin, "readback stays on the reporting Machine");
                    assert!(sender.is_none(), "historical reads use the resident store");
                    Ok(response(waiting.clone()))
                })
                .unwrap(),
            waiting
        );
        let receipt = json!({"kind": "run.admit", "creation_id": request.creation_id, "milestone": "complete"});
        assert_eq!(
            recover(None)
                .read_with(None, &|| false, |peer, sender, _| {
                    assert_eq!(peer.id, origin);
                    assert!(
                        sender.is_none(),
                        "recovery must not require live Work on the origin"
                    );
                    Ok(response(receipt.clone()))
                })
                .unwrap(),
            receipt
        );

        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/contract_run_admit.json"
        ))
        .unwrap();
        let expected = fixture["result"].clone();
        let WriteResult::RunAdmit(replayed) =
            run(&announce, Ok(response(expected.clone()))).unwrap()
        else {
            panic!("expected the origin's Run");
        };
        assert_eq!(serde_json::to_value(replayed).unwrap(), expected);

        for changed in [
            RunAdmitRequest {
                machine: Some(next_owner.clone()),
                ..request.clone()
            },
            RunAdmitRequest {
                approve: true,
                ..request.clone()
            },
        ] {
            let error = Write::RunAdmit(changed)
                .run_with(SteerDeliveryContext::Offline, None, |_, _, _| {
                    panic!("conflicting requests must not reach a peer");
                })
                .unwrap_err();
            assert_eq!(refused(error), ErrorCode::Conflict);
        }
        assert_eq!(
            recover(Some(next_owner.clone()))
                .read_with(None, &|| false, |peer, sender, _| {
                    assert_eq!(
                        peer.id, next_owner,
                        "an explicitly pinned read bypasses the dispatch"
                    );
                    assert!(sender.is_none());
                    Ok(response(Value::Null))
                })
                .unwrap(),
            Value::Null
        );

        machines::remove_machine(&store, "origin").unwrap();
        loopflow_execution::config::files::update(&home.path().join("config.yaml"), |document| {
            assert!(loopflow_execution::config::files::remove(
                document,
                &["connections", origin.as_str()]
            ));
            Ok(())
        })
        .unwrap();
        let error = recover(None)
            .read_with(None, &|| false, |_, _, _| {
                panic!("an absent origin must not redirect this lookup");
            })
            .unwrap_err();
        assert_eq!(refused(error), ErrorCode::OutcomeUnknown);
        let error = announce
            .run_with(SteerDeliveryContext::Offline, None, |_, _, _| {
                panic!("an absent origin must not redirect this admission");
            })
            .unwrap_err();
        assert_eq!(refused(error), ErrorCode::OutcomeUnknown);
    }

    #[test]
    fn typed_answers_keep_the_wire_shape() {
        use super::WriteResult;
        use loopflow_execution::engine::task::TaskRun;
        use serde_json::json;

        let running: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../loopflow-execution/tests/fixtures/dto/server/task_auto_on_answer.json"
        ))
        .unwrap();
        // `task.auto.on` answers as `task.run` does.
        for expected in [
            running["result"].clone(),
            json!({"state": "ended", "issue": "LOO-1"}),
        ] {
            let result: TaskRun = serde_json::from_value(expected.clone()).unwrap();
            let actual = serde_json::to_value(WriteResult::TaskAutoOn(Box::new(result))).unwrap();
            assert_eq!(actual, expected);
            assert_result_schema("task.auto.on", &actual);
        }
        for (kind, answer, expected) in [
            (
                "wave.plan.connect",
                WriteResult::WavePlanConnect(Box::default()),
                json!([]),
            ),
            (
                "task.abandon",
                WriteResult::TaskAbandon(Box::new("LOO-1".to_owned())),
                json!("LOO-1"),
            ),
        ] {
            let actual = serde_json::to_value(answer).unwrap();
            assert_eq!(actual, expected);
            assert_result_schema(kind, &actual);
        }
    }

    #[test]
    fn a_write_returns_its_declared_type() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let path = home.path().join("config.yaml");
        let result = Write::ConfigTheme {
            value: Some("dark".into()),
        }
        .run()
        .unwrap();
        let super::WriteResult::ConfigTheme(declaration) = &result else {
            panic!("theme writes return their declaration");
        };
        assert_eq!(declaration.declaration.path, path);
        let actual = serde_json::to_value(result).unwrap();
        let mut expected: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/dto/theme_declaration.json"
        ))
        .unwrap();
        expected["path"] = serde_json::json!(path);
        assert_eq!(actual, expected);
        assert_result_schema("config.theme", &actual);
        assert!(std::fs::read_to_string(path).unwrap().contains("dark"));
    }

    fn assert_result_schema(kind: &str, actual: &serde_json::Value) {
        let schema = crate::server::schema::describe();
        let operation = schema["$defs"]["Write"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|operation| operation["properties"]["kind"]["const"] == kind)
            .unwrap();
        let mut result = operation["x-result"].clone();
        result["$defs"] = schema["$defs"].clone();
        let validator = jsonschema::draft202012::new(&result).unwrap();
        assert!(validator.is_valid(actual), "{kind}: {actual}");
    }

    /// The JSON `RegistryQueryTests.servedWriteEncodings` encodes in Swift.
    #[test]
    fn desktop_encodings_name_their_writes() {
        for json in [
            r#"{"kind":"task.move","directory":"/r","issue":"FIX-1","wave":null,"machine":null}"#,
            r#"{"kind":"desktop.dashboard.unpin","directory":"/r","id":"picked","revision":3}"#,
            r#"{"kind":"desktop.dashboard.query","directory":"/r","id":"picked","expression":"-state:done","revision":null}"#,
            r#"{"kind":"task.auto.off","directory":"/r","issue":"FIX-1","reason":null}"#,
            r#"{"kind":"desktop.portfolio.set","change":{"action":"remove","path":"/r"}}"#,
            r#"{"kind":"session.resume","directory":"/r","id":null,"task":null,"wave":null,"agent":null}"#,
            r#"{"kind":"session.new","directory":"/r","request_id":"new-thread","id":"session_1","task":"FIX-1","agent":"codex"}"#,
            r#"{"kind":"task.save","directory":"/","issue":"FIX-1","path":"a.txt","revision":"r","content":"text"}"#,
            r#"{"kind":"task.run","directory":"/r","issue":"FIX-1","graph":null,"from":"implement","agent":"claude","approve":false,"at_arrival":null,"decision":null,"reason":null}"#,
            r#"{"kind":"task.auto.on","directory":"/r","issue":"FIX-1"}"#,
            r#"{"kind":"task.interrupt","directory":"/r","issue":"FIX-1"}"#,
            r#"{"kind":"steer.send","target":{"kind":"work","work_id":"task_00000000000040008000000000000001"},"body":"ship by Friday","delivery":"after_turn","work_id":null,"machine":null}"#,
            r#"{"kind":"steer.retract","machine":null,"steer_id":"9d2b7c3e-5a41-4f0e-8c6d-1b2a3c4d5e6f"}"#,
            r#"{"kind":"run.answer","work_id":null,"machine":null,"run_step_id":"step_00000000000000000000000000000001","generation":1,"value":"continue","session_id":null}"#,
            r#"{"kind":"work.attend","work_id":"task_00000000000040008000000000000001","attended":true,"machine":null}"#,
            r#"{"kind":"wave.plan.connect","directory":"/r","wave":null,"project":null,"all":true,"team_key":null,"team_name":null}"#,
            r#"{"kind":"wave.plan.reteam","directory":"/r","apply":false}"#,
            r#"{"kind":"checkout.create","directory":"/r","name":"spike","preview":false,"persistent":false,"stack":false}"#,
            r#"{"kind":"flow.run","directory":"/r","name":"code","message":null,"agent":null}"#,
            r#"{"kind":"skill.run","directory":"/r","name":"debug","message":"the failing test","agent":"claude"}"#,
        ] {
            let write: Write = serde_json::from_str(json).unwrap();
            assert_eq!(
                serde_json::to_value(&write).unwrap(),
                serde_json::from_str::<serde_json::Value>(json).unwrap()
            );
        }
    }
}
