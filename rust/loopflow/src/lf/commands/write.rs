//! Writes submitted by native clients to the Loopflow server. [`Write::run`]
//! calls the shared functions the CLI handlers call and returns the value the
//! CLI prints with `--json`; the carrier owns its trace. A write for a Task or
//! Session another Machine runs goes to that Machine's server as this same
//! value, over SSH, with the [`Sender`] it runs with there.

use crate::server::catalog::{self, PeerContext, Runs};
use std::path::{Path, PathBuf};

use super::memory::{self, MemorySaved};
use anyhow::{anyhow, Context};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use loopflow_execution::engine::steer::{
    SteerDelivery, SteerDeliveryContext, SteerReached, SteerReceipt,
};
use loopflow_execution::engine::task;
use loopflow_execution::engine::{launch, Error, ErrorCode};
use loopflow_execution::machine::client::{Connection, PeerScope, RequestError, Response};
use loopflow_execution::machine::task::task_source;
use loopflow_execution::machine::wire::{Secrets, Selection, Sender};
use loopflow_execution::ops::{work, workspace::files};
use loopflow_execution::repository::location;
use loopflow_model::contract::{
    CheckpointReplyRequest, CheckpointReplyResult, RunAdmitRequest, RunAdmitResult, SteerTarget,
    WorkAttendance,
};
use loopflow_model::durable::{Machine, MachineId, RepositoryId};
use loopflow_model::id::{LfSessionId, WorkId, WorkspaceId};
use loopflow_model::revisions::Revisions;
use loopflow_storage::sqlite::steer_receipts::{SteerDispatch, SteerRequest, TaskDispatch};
use loopflow_storage::sqlite::work_memories::MemoryLookup;
use loopflow_storage::sqlite::work_tree::WorkLink;
use loopflow_storage::steer::SteerMessage;

#[derive(Debug, Default)]
pub(crate) struct WriteContext<'a> {
    pub key: Option<&'a str>,
    pub request: Option<&'a SteerRequest>,
    pub store: Option<loopflow_storage::sqlite::SqliteStore>,
    pub dispatch: Option<SteerDispatch>,
    pub owner: Option<Revisions>,
}

impl WriteContext<'_> {
    fn received(&mut self, response: Response) -> serde_json::Value {
        self.owner = response.revisions;
        response.result
    }

    fn steer_receipt(&mut self, response: Response) -> anyhow::Result<SteerReceipt> {
        let mut receipt: SteerReceipt = serde_json::from_value(self.received(response))
            .map_err(|_| Error::unconfirmed("Cannot decode the owner's steer receipt"))?;
        if let Some(SteerDispatch {
            destination,
            task: Some(task),
            ..
        }) = &self.dispatch
        {
            if receipt.delivery.reached == SteerReached::Owner {
                let machine = loopflow_model::durable::MachineRef {
                    id: Some(destination.clone()),
                    label: task.label.clone(),
                };
                receipt.delivery.sentence =
                    format!("{} · {}", machine.name(), receipt.delivery.sentence);
                receipt.delivery.runs_on = Some(machine);
            }
        }
        Ok(receipt)
    }

    fn send_task(
        &self,
        mut connection: Connection,
        until: std::time::Instant,
        sender: Sender,
        message: SteerMessage<'_>,
    ) -> anyhow::Result<Response> {
        let Some(SteerDispatch {
            destination,
            task: Some(task),
            ..
        }) = &self.dispatch
        else {
            unreachable!("a Task connection sends its reserved address")
        };
        connection
            .request_as(
                Write::SteerSend {
                    target: SteerTarget::Work {
                        work_id: task.work.clone(),
                    },
                    body: message.text.to_owned(),
                    delivery: message.delivery,
                    sender_session_id: message.sender_session.cloned(),
                    work_id: None,
                    machine: Some(destination.clone()),
                },
                PeerScope::write(Some(sender)),
                self.key.map(str::to_owned),
                ErrorCode::OutcomeUnknown,
                Some(until),
            )
            .map_err(|error| match error {
                RequestError::Refused(error) => error.into(),
                _ => Error::unconfirmed("Cannot confirm the owner's steer receipt").into(),
            })
    }

    fn reserve(&mut self, dispatch: SteerDispatch) -> anyhow::Result<()> {
        if let Some(request) = self.request {
            self.store
                .as_ref()
                .context("cannot reserve the steer without its answer store")?
                .reserve_steer(request, &dispatch)?;
        }
        self.dispatch = Some(dispatch);
        Ok(())
    }
}

/// The `work_id` and `machine` a write is routed by, borrowed as `$write` is.
/// `run.admit` routes by its own receipt, and a Work steer finds its readers
/// where `steer_task` saves it.
macro_rules! address_of {
    ($write:expr) => {
        match $write {
            Write::WorkAttend {
                work_id, machine, ..
            }
            | Write::WorkAuto {
                work_id, machine, ..
            }
            | Write::RunPause {
                work_id, machine, ..
            }
            | Write::RunContinue {
                work_id, machine, ..
            } => (Some::<&WorkId>(work_id), Some(machine)),
            Write::RunAnswer {
                work_id, machine, ..
            }
            | Write::SteerRetract {
                work_id, machine, ..
            }
            | Write::SessionRename {
                work_id, machine, ..
            }
            | Write::SessionBind {
                work_id, machine, ..
            }
            | Write::SessionTurnFork {
                work_id, machine, ..
            } => (work_id.as_ref(), Some(machine)),
            Write::SteerSend {
                target,
                work_id,
                machine,
                ..
            } => (
                work_id
                    .as_ref()
                    .filter(|_| matches!(target, SteerTarget::Session { .. })),
                Some(machine),
            ),
            Write::RepositoriesSet { machine, .. }
            | Write::WorkspaceCommit { machine, .. }
            | Write::WorkspaceSync { machine, .. }
            | Write::WorkspaceFileSave { machine, .. } => (None, Some(machine)),
            Write::WorkClaim { work_id } | Write::WorkUnassign { work_id } => {
                (Some::<&WorkId>(work_id), None)
            }
            _ => (None, None),
        }
    };
}

// Each result type supplies both its response variant and its schema. Dispatch
// constructs that variant before the server serializes it, so returning a
// different Rust type is a compile error.
macro_rules! writes {
    (run($this:ident, $directory:ident, $environment:ident, $origin:ident, $steering:ident, $context:ident); $(
        $(#[$meta:meta])*
        $name:ident $fields:tt
        => $output:ty;
        $binding:tt => $run:expr
    ),* $(,)?) => {
        /// A typed mutation with the same defaults and effects as its CLI spelling.
        /// On the wire each write is a resource-named `kind` (`task.complete`);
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
            pub(crate) fn run_here(mut self, sender: &Sender, steering: SteerDeliveryContext<'_>, context: &mut WriteContext<'_>) -> anyhow::Result<WriteResult> {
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
                    Self::WorkAuto { work_id: work, .. }
                    | Self::WorkComplete { work_id: work, .. }
                    | Self::WorkReopen { work_id: work }
                    | Self::WorkAbandon { work_id: work, .. }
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
                        super::work_route::require_peer_task(&sender.repository, work)?;
                    }
                    Self::WorkCreate { parent_id: work, .. }
                    | Self::WorkLinkAdd { work_id: work, .. }
                    | Self::WorkLinkRm { work_id: work, .. }
                    | Self::WorkLinkSync { work_id: work } => {
                        super::work_route::require_peer_work(&sender.repository, work)?;
                    }
                    _ => {}
                }
                if self.memory_repository().is_some_and(|id| id != &sender.repository) {
                    return Err(Error::new(ErrorCode::Invalid, "Memory change belongs to a different repository").into());
                }
                if let Some(workspace) = self.workspace_id() {
                    super::work_route::require_peer_workspace(&sender.repository, workspace)?;
                }
                let runs = catalog::of(&self).runs;
                let (work, machine) = address_of!(&self);
                if let Some(expected) = machine.and_then(Option::as_ref) {
                    super::work_route::require_local_machine(expected)?;
                    if let (Runs::OnPinnedWork, Some(work)) = (runs, work) {
                        super::work_route::pinned_work_route(work, expected)?;
                    }
                }
                if let Some(directory) = self.directory_mut() {
                    *directory = super::work_route::repository_path(&sender.repository)?;
                }
                if let Self::RunAdmit(request) = &self {
                    super::work_route::require_peer_task(&sender.repository, &request.work_id)?;
                }
                self.execute(Some(sender), steering, context)
            }

            /// What the Machine this write was sent to answered.
            fn answered(&self, answer: serde_json::Value) -> anyhow::Result<WriteResult> {
                Ok(match self {
                    $(Self::$name { .. } => WriteResult::$name(serde_json::from_value(answer)?),)*
                })
            }

            fn execute(&$this, $origin: Option<&Sender>, $steering: SteerDeliveryContext<'_>, $context: &mut WriteContext<'_>) -> anyhow::Result<WriteResult> {
                let environment = $origin.map(|sender| sender.selection.environment(&sender.secrets)).transpose()?.unwrap_or_default();
                let $environment = environment.as_slice();
                let $directory = $this.directory();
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
    run(self, directory, environment, origin, steering, context);
    /// `lf work create`: file Work under `parent_id`, a repository's Work for
    /// top-level, with a durable creation identity; `run` also starts it.
    #[serde(rename = "work.create")]
    WorkCreate {
        #[serde(deserialize_with = "Option::deserialize")]
        follows: Option<loopflow_model::contract::WorkFollows>,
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
    { creation_id, parent_id, title, request, flow, session_id, run, follows } => {
        let ParentScope { directory, wave, parent } = parent_scope(parent_id)?;
        let created = loopflow_execution::engine::creation::create(
            creation_id,
            loopflow_execution::engine::creation::TaskCreation {
                follows: follows.clone(),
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
            crate::lf::navigation::command_merges,
        )?;
        super::task_create::answer(creation_id, created)?
    },

    /// `lf memory add`: save a note on this Work for its descendants.
    #[serde(rename = "memory.add")]
    MemoryAdd {
        repository: RepositoryId,
        work_id: WorkId,
        body: String,
    } => MemorySaved;
    { work_id, body, repository } => memory::write_repository(repository, |store, repo| {
        work::add_repository_memory(store, repo, work_id, body, "server")
    })?,

    /// `lf memory edit`: replace a note's text.
    #[serde(rename = "memory.edit")]
    MemoryEdit {
        repository: RepositoryId,
        id: String,
        body: String,
    } => MemorySaved;
    { id, body, repository } => memory::write_repository(repository, |store, repo| {
        work::edit_memory(store, MemoryLookup::Prefix(repo, id), body)
    })?,

    /// `lf memory promote`: move a note to the selected ancestor; null moves it one step up.
    #[serde(rename = "memory.promote")]
    MemoryPromote {
        repository: RepositoryId,
        id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        target: Option<WorkId>,
    } => MemorySaved;
    { id, target, repository } => memory::write_repository(repository, |store, repo| {
        work::promote_memory(store, MemoryLookup::Prefix(repo, id), target.as_ref())
    })?,

    /// `lf memory retire`: stop including a note in default reads and launches.
    #[serde(rename = "memory.retire")]
    MemoryRetire { repository: RepositoryId, id: String } => MemorySaved;
    { id, repository } => memory::write_repository(repository, |store, repo| {
        work::retire_memory(store, MemoryLookup::Prefix(repo, id))
    })?,

    /// Reserve a Workspace and start a new Run, or recover this request's Run.
    #[serde(rename = "run.admit")]
    RunAdmit(RunAdmitRequest) => RunAdmitResult;
    (request) => {
        task::admit(request, environment)?
    },

    /// Answer a waiting checkpoint once, by its step and optional generation:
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
        children: Option<loopflow_storage::sqlite::children::ChildChoice>,
    } => super::waves::TaskCompleted;
    { work_id, children } => complete(&work_repository(work_id)?, work_id.as_str(), children.as_ref())?,

    /// `lf work reopen`.
    #[serde(rename = "work.reopen")]
    WorkReopen { work_id: WorkId } => loopflow_storage::work::task::Task;
    { work_id } => loopflow_execution::ops::task::task_reopen(work_id.as_str(), None)?,

    /// `lf work abandon`: cancels the Work and attempts checkout and PR cleanup.
    #[serde(rename = "work.abandon")]
    WorkAbandon {
        work_id: WorkId,
        #[serde(deserialize_with = "Option::deserialize")]
        children: Option<loopflow_storage::sqlite::children::ChildChoice>,
    } => loopflow_execution::ops::task::AbandonOutcome;
    { work_id, children } => loopflow_execution::ops::task::task_abandon(
        &work_repository(work_id)?, work_id.as_str(), false, children.as_ref(), None,
    )?,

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
    { work_id } => task::ownership(
        &work_repository(work_id)?,
        work_id.as_str(),
        loopflow_execution::ops::task_ownership::OwnershipChange::Claim,
    )?,

    /// `lf work unassign`, on the Machine that writes the Work's ownership.
    #[serde(rename = "work.unassign")]
    WorkUnassign { work_id: WorkId } => loopflow_model::durable::TaskOwnership;
    { work_id } => task::ownership(
        &work_repository(work_id)?,
        work_id.as_str(),
        loopflow_execution::ops::task_ownership::OwnershipChange::Unassign,
    )?,

    /// `lf work move --machine`: continue the Work on another Machine.
    #[serde(rename = "work.move")]
    WorkMove {
        work_id: WorkId,
        machine: MachineId,
    } => loopflow_model::durable::TaskOwnership;
    { work_id, machine } => loopflow_execution::ops::work_move::move_task(work_id, machine.as_str(), None, continue_work)?,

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
        loopflow_execution::ops::work::set_attended(&store.sqlite, work_id, *attended, context.key)
    })?,

    /// Turn the Task's auto setting on or off on the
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
    { work_id, flow, from, agent, .. } => super::work::continue_run(work_id, task::TaskRunRequest {
        graph: flow.clone(),
        from: from.clone(),
        agent: agent.clone(),
        approve: false,
        at_arrival: None,
        decision: None,
        reason: None,
    }, environment)?,

    /// `lf steer`: save `body` for a Work or a Session, wherever it runs, and
    /// return its delivery receipt.
    #[serde(rename = "steer.send")]
    SteerSend {
        target: SteerTarget,
        body: String,
        /// `after_turn` holds the steer until its reader's turn ends.
        delivery: loopflow_storage::steer::SteerDeliveryMode,
        /// The Session sending a Task steer, excluded from its readers.
        #[serde(deserialize_with = "Option::deserialize")]
        sender_session_id: Option<LfSessionId>,
        /// A Session target's Work: the server finds where the Session runs.
        #[serde(deserialize_with = "Option::deserialize")]
        work_id: Option<WorkId>,
        /// Save on this Machine and no other.
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => SteerReceipt;
    { target, body, delivery, sender_session_id, machine, .. } => {
        if sender_session_id.as_ref().is_some_and(|id| id.trim().is_empty()) {
            return Err(Error::new(ErrorCode::Invalid, "sender_session_id cannot be blank").into());
        }
        let source = match origin {
            Some(sender) => SteerSource::Peer(sender),
            None if machine.is_some() => SteerSource::Pinned,
            None => SteerSource::Local,
        };
        let message = SteerMessage {
            sender_session: sender_session_id.as_ref(),
            text: body,
            delivery: *delivery,
            request: context.request,
        };
        send_steer(target, message, source, steering, context)?
    },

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
    } => files::WorkspaceFileSave;
    {
        workspace_id,
        path,
        revision,
        content,
        ..
    } => {
        let workspace = loopflow_execution::ops::workspace::live(workspace_id)?;
        files::save(&workspace.path, path, revision, content)?
    },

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

    /// Change Machine-local repository membership and register explicit checkouts.
    #[serde(rename = "repositories.set", alias = "portfolio.set")]
    RepositoriesSet {
        change: loopflow_execution::repository::selection::RepositoryChange,
        #[serde(deserialize_with = "Option::deserialize")]
        machine: Option<MachineId>,
    } => loopflow_execution::repository::selection::Repositories;
    { change, .. } => loopflow_execution::repository::selection::change(change, directory)?,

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

    /// Save a Skill preference and remove its pin at this destination. Null clears both.
    #[serde(rename = "config.prefer")]
    ConfigPrefer {
        destination: loopflow_execution::config::files::Destination,
        skill: String,
        #[serde(deserialize_with = "Option::deserialize")]
        agent: Option<String>,
    } => loopflow_execution::engine::config::Declaration;
    { destination, skill, agent } => loopflow_execution::engine::config::prefer(destination, skill, agent.as_deref())?,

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

    /// Preview, confirm or undo a move from personal Wave to personal repository settings.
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

/// The checkout path supplied by a write, borrowed as `$write` is.
macro_rules! directory_of {
    ($write:expr) => {
        match $write {
            Write::FlowCustomize { directory, .. }
            | Write::SkillCustomize { directory, .. }
            | Write::FlowRun { directory, .. }
            | Write::SkillRun { directory, .. } => Some(directory),
            Write::MemoryAdd { .. }
            | Write::MemoryEdit { .. }
            | Write::MemoryPromote { .. }
            | Write::MemoryRetire { .. }
            | Write::WorkCreate { .. }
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
            | Write::RepositoriesSet { .. }
            | Write::ConfigSet { .. }
            | Write::ConfigPrefer { .. }
            | Write::ConfigPromote { .. }
            | Write::ConfigPreview { .. }
            | Write::ConfigEdit { .. }
            | Write::ConfigUnset { .. }
            | Write::ConfigTheme { .. } => None,
        }
    };
}

impl Write {
    pub(crate) fn memory_repository(&self) -> Option<&RepositoryId> {
        match self {
            Self::MemoryAdd { repository, .. }
            | Self::MemoryEdit { repository, .. }
            | Self::MemoryPromote { repository, .. }
            | Self::MemoryRetire { repository, .. } => Some(repository),
            _ => None,
        }
    }

    /// Check the sender's scope before even a warm steer receipt can be read.
    pub(crate) fn check_peer_steer(&self, sender: &Sender) -> anyhow::Result<()> {
        let Self::SteerSend {
            target,
            work_id,
            machine,
            ..
        } = self
        else {
            return Ok(());
        };
        if let Some(expected) = machine {
            super::work_route::require_local_machine(expected)?;
        }
        let work = match target {
            SteerTarget::Work { work_id } => Some(work_id),
            _ => work_id.as_ref(),
        };
        if let Some(work) = work {
            super::work_route::require_peer_work(&sender.repository, work)?;
        } else if steer_repository(target, None)? != sender.repository {
            return Err(Error::new(
                ErrorCode::Invalid,
                "Session belongs to a different repository",
            )
            .into());
        }
        Ok(())
    }

    pub(crate) fn run(&self) -> anyhow::Result<WriteResult> {
        self.run_with(
            SteerDeliveryContext::Offline,
            &mut WriteContext::default(),
            |machine, sender, change| match sender {
                Some(sender) => Remote::request(machine, sender, change),
                None => Connection::open_peer(machine, None)?.request(change),
            },
        )
    }

    pub(crate) fn run_with(
        &self,
        steering: SteerDeliveryContext<'_>,
        context: &mut WriteContext<'_>,
        save: impl FnOnce(&Machine, Option<Sender>, &Write) -> anyhow::Result<Response>,
    ) -> anyhow::Result<WriteResult> {
        if let Some(dispatch) = &context.dispatch {
            // A lost reply may hide a successful save. Never resolve today's
            // owner, fall back locally or turn an unreachable pin into a refusal.
            let recover = || {
                let machine = super::work_route::owner_machine(&dispatch.destination)?;
                let remote = Remote::new(
                    machine,
                    dispatch.repository.clone(),
                    self.clone(),
                    false,
                    None,
                )?;
                if dispatch.task.is_none() {
                    return remote.send_pinned(save);
                }
                let Self::SteerSend {
                    body,
                    delivery,
                    sender_session_id,
                    ..
                } = self
                else {
                    unreachable!("only a steer can recover a dispatch")
                };
                let until = super::work_route::TaskPeer::deadline();
                let connection = Connection::open_peer(&remote.machine, Some(until))?;
                context.send_task(
                    connection,
                    until,
                    remote.sender,
                    SteerMessage {
                        text: body,
                        delivery: *delivery,
                        sender_session: sender_session_id.as_ref(),
                        request: context.request,
                    },
                )
            };
            let response = recover().map_err(|error| Error::outcome_unknown(&error))?;
            return Ok(WriteResult::SteerSend(Box::new(
                context.steer_receipt(response)?,
            )));
        }
        if let Self::RunAdmit(request) = self {
            return self.run_admission(request, steering, context, save);
        }
        let spec = catalog::of(self);
        let (work, machine) = address_of!(self);
        match (spec.runs, machine.and_then(Option::as_ref)) {
            (Runs::OnPinnedWork, pin) => {
                use super::work_route::{
                    is_local_machine, pinned_work_route, require_local_machine,
                };
                let Some(work) = work else {
                    if let Some(expected) = pin {
                        require_local_machine(expected)?;
                    }
                    return self.execute(None, steering, context);
                };
                let route = match pin {
                    Some(expected) => {
                        let route = pinned_work_route(work, expected)?;
                        (!is_local_machine(expected)?).then_some(route)
                    }
                    None => super::work_route::route_to(work, None)?,
                };
                let Some(route) = route else {
                    return self.execute(None, steering, context);
                };
                let peer = super::work_route::owner_machine(&route.machine_id)?;
                let sender = origin_sender(route.repository_id)?;
                return self.answered(context.received(save(&peer, Some(sender), self)?));
            }
            (Runs::OnMachine | Runs::OnMachineOrWork | Runs::OnSteerTarget, Some(id)) => {
                let Some(peer) = super::work_route::explicit_peer(id)? else {
                    return self.execute(None, steering, context);
                };
                if let Self::WorkAttend { work_id, .. } = self {
                    if let Some(repository) = attend_peer_repository(work_id)? {
                        let sender = origin_sender(repository)?;
                        return self.answered(context.received(save(&peer, Some(sender), self)?));
                    }
                }
                if spec.peer_context == PeerContext::Resident {
                    return self.answered(context.received(save(&peer, None, &self.unpinned())?));
                }
                let Self::SteerSend {
                    target, work_id, ..
                } = self
                else {
                    unreachable!("only a steer is sent with its sender's settings")
                };
                let work = match target {
                    SteerTarget::Work { work_id } => Some(work_id),
                    _ => work_id.as_ref(),
                };
                let repository = steer_repository(target, work)?;
                let remote = Remote::new(peer, repository, self.clone(), false, None)?;
                return remote.forward(context, save);
            }
            (Runs::Here | Runs::AllMachines | Runs::OnHub | Runs::OnWork | Runs::OnSession, _)
            | (Runs::OnMachine | Runs::OnMachineOrWork | Runs::OnSteerTarget, None) => {}
        }
        let Some(remote) = self.remote()? else {
            return self.execute(None, steering, context);
        };
        remote.forward(context, save)
    }

    fn run_admission(
        &self,
        request: &RunAdmitRequest,
        steering: SteerDeliveryContext<'_>,
        context: &mut WriteContext<'_>,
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
                return self.execute(None, steering, context);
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
            let route = super::work_route::route_to(&request.work_id, request.machine.as_ref())?;
            let Some(route) = route else {
                return self.execute(None, steering, context);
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
            forwarded.work_id = dispatch.task;
            forwarded.machine = Some(dispatch.destination.clone());
            let remote = Remote::new(
                machine,
                dispatch.repository,
                Self::RunAdmit(forwarded),
                true,
                None,
            )?;
            remote.forward(context, save)
        };
        send().map_err(|error: anyhow::Error| {
            let refusal = Error::refused(&error, ErrorCode::Unavailable);
            if recovering && refusal.code == ErrorCode::Unavailable && !refusal.is_agent_selection()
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
        context: &mut WriteContext<'_>,
    ) -> anyhow::Result<WriteResult> {
        self.execute(None, steering, context)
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
        if let (_, Some(machine)) = address_of!(&mut write) {
            *machine = None;
        }
        write
    }

    /// The Machine a Task or Session write goes to when its Work runs
    /// elsewhere, with the write naming that Work exactly. `None` runs it here.
    fn remote(&self) -> anyhow::Result<Option<Remote>> {
        use loopflow_execution::machine::task::remote_ownership_writer;
        let (work, machine) = address_of!(self);
        let Some(work) = work else {
            return Ok(None);
        };
        let route = match catalog::of(self).runs {
            Runs::OnWork => super::work_route::route_to(work, machine.and_then(Option::as_ref))?,
            Runs::OnMachineOrWork | Runs::OnSteerTarget => super::work_route::route_to(work, None)?,
            Runs::OnHub => remote_ownership_writer(work)?,
            Runs::Here
            | Runs::AllMachines
            | Runs::OnMachine
            | Runs::OnSession
            | Runs::OnPinnedWork => None,
        };
        let Some(route) = route else {
            return Ok(None);
        };
        // A launch there takes this Machine's secrets, and auto its Task source.
        let auto = matches!(self, Self::WorkAuto { auto: true, .. });
        let launching = auto || matches!(self, Self::RunContinue { .. });
        let source = if auto {
            loopflow_execution::runtime::block_on(task_source(work))?
        } else {
            None
        };
        let machine = find_machine(route.machine_id.as_str())?;
        Remote::new(
            machine,
            route.repository_id,
            self.clone(),
            launching,
            source,
        )
        .map(Some)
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
    let checkout = |path: &str| -> anyhow::Result<PathBuf> {
        let id = store.repository_id(path)?.ok_or_else(missing)?;
        Ok(location::require_checkout(&store, &id)?
            .as_path()
            .to_owned())
    };
    Ok(match store.steer_owner(parent)?.ok_or_else(missing)? {
        SteerOwner::Repository(path) => ParentScope {
            directory: checkout(&path)?,
            wave: None,
            parent: None,
        },
        SteerOwner::Wave(id) => {
            let wave = store.get_wave(&id)?.ok_or_else(missing)?;
            ParentScope {
                directory: checkout(wave.repo())?,
                wave: Some(wave.slug().to_string()),
                parent: None,
            }
        }
        SteerOwner::Task(id) => ParentScope {
            directory: location::task_checkout(&store, &id)?.as_path().to_owned(),
            wave: None,
            parent: Some(parent.to_string()),
        },
    })
}

fn work_repository(work: &WorkId) -> anyhow::Result<PathBuf> {
    let missing = || {
        Error::new(
            ErrorCode::NotFound,
            format!("Work {work} was not found on this Machine"),
        )
    };
    let store = loopflow_execution::machine::task::read_registry()?.ok_or_else(missing)?;
    Ok(store
        .work_repository_path(Some(work), None)?
        .ok_or_else(missing)?
        .into())
}

fn complete(
    repository: &Path,
    issue: &str,
    children: Option<&loopflow_storage::sqlite::children::ChildChoice>,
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

/// Resolve a waiting checkpoint in its Task checkout. An explicit generation
/// passes through for the Run process to verify even if the lookup fails.
fn answer_target(
    work: Option<&WorkId>,
    reply: &CheckpointReplyRequest,
) -> anyhow::Result<(u64, PathBuf)> {
    use loopflow_storage::{sqlite::runs::CheckpointReading, StoreError};

    let registry = loopflow_execution::machine::task::read_registry()?;
    let reading = match &registry {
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
    let directory = match (task, registry) {
        (Some(task), Some(store)) => location::task_checkout(&store, &task)?.as_path().to_owned(),
        _ => std::env::current_dir()?,
    };
    Ok((generation, directory))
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
    loopflow_execution::ops::run::checkpoint::validate_reason(reply.reason.as_deref())?;
    let (generation, directory) = answer_target(work, reply)?;
    let decision = loopflow_execution::ops::run::checkpoint::decision(&reply.value)?;
    let args = [
        "run".into(),
        "--json".into(),
        format!("--generation={generation}"),
    ]
    .into_iter()
    .chain(work.map(|work| format!("--work={work}")))
    .chain(session.map(|session| format!("--session={session}")))
    .chain(decision.map(|decision| format!("--decision={}", decision.as_str())))
    .chain(["--".into(), reply.run_step_id.to_string()])
    .collect::<Vec<_>>();
    // A continuation uses the owner's settings. Only the answer's attribution
    // comes from the sender, even if the Run inherits a caller's environment.
    let from = from.map_or_else(String::new, |from| from.to_string());
    Ok(launch::start_with(
        &directory,
        &args,
        &[
            (super::graph::ANSWERED_FROM_ENV.into(), from),
            (
                super::graph::ANSWERED_REASON_ENV.into(),
                reply.reason.clone().unwrap_or_default(),
            ),
        ],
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
}

impl Remote {
    /// `change` for `machine`'s checkout of `repository`, with what this `lf`
    /// runs with and, for a launch, the secrets `forward` names. Its files are
    /// delivered to `machine` now.
    pub(super) fn new(
        machine: Machine,
        repository: RepositoryId,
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
        })
    }

    fn forward(
        self,
        context: &mut WriteContext<'_>,
        save: impl FnOnce(&Machine, Option<Sender>, &Write) -> anyhow::Result<Response>,
    ) -> anyhow::Result<WriteResult> {
        if matches!(self.change, Write::SteerSend { .. }) {
            context.reserve(SteerDispatch {
                destination: self.machine.id.clone(),
                repository: self.sender.repository.clone(),
                task: None,
            })?;
            let response = self.send_pinned(save)?;
            return Ok(WriteResult::SteerSend(Box::new(
                context.steer_receipt(response)?,
            )));
        }
        let response = save(&self.machine, Some(self.sender), &self.change)?;
        self.change.answered(context.received(response))
    }

    fn send_pinned(
        mut self,
        save: impl FnOnce(&Machine, Option<Sender>, &Write) -> anyhow::Result<Response>,
    ) -> anyhow::Result<Response> {
        if let Write::SteerSend { machine, .. } = &mut self.change {
            *machine = Some(self.machine.id.clone());
        }
        save(&self.machine, Some(self.sender), &self.change)
            .map_err(|error| Error::refused(&error, ErrorCode::OutcomeUnknown).into())
    }

    /// The answer of the destination's server; nothing runs here instead.
    pub(super) fn call<T: DeserializeOwned>(&self) -> anyhow::Result<T> {
        let answer = Self::request(&self.machine, self.sender.clone(), &self.change)?;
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

/// Only a local, unpinned Task can still choose another destination.
#[derive(Debug, Clone, Copy)]
pub(super) enum SteerSource<'a> {
    Local,
    Pinned,
    Peer(&'a Sender),
}

/// Resolve the Task for the CLI or a served request. A Machine receiving
/// a forwarded request can save or sync the steer, but never forwards it again.
pub(super) fn steer_task(
    repo: &Path,
    issue: &str,
    wave: Option<&str>,
    message: SteerMessage<'_>,
    source: SteerSource<'_>,
    steering: Option<SteerDeliveryContext<'_>>,
    context: &mut WriteContext<'_>,
) -> anyhow::Result<SteerReceipt> {
    use super::work_route::TaskPeer;
    use loopflow_execution::engine::{Error, ErrorCode};

    loopflow_execution::ops::task::validate_task_comment_input(message.text)
        .map_err(|error| Error::machine(ErrorCode::Invalid, error.to_string()))?;
    let (store, task) = loopflow_execution::runtime::block_on(
        loopflow_execution::ops::task::resolve_saved_task(repo, wave, issue),
    )
    .with_context(|| format!("resolving Task {issue}"))?;
    let participant = match source {
        SteerSource::Peer(sender) => sender.selection.participant.clone(),
        SteerSource::Local | SteerSource::Pinned => {
            loopflow_execution::config::participant_name_in(repo)?
        }
    };
    let save = |fallback| {
        loopflow_execution::runtime::block_on(task::steer(
            &store,
            &task,
            message,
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
    let until = TaskPeer::deadline();
    let open = || {
        if !matches!(source, SteerSource::Local) {
            return Err(if peer.registered.is_none() {
                anyhow!("{name} is not registered here")
            } else {
                anyhow!("{name} now runs the Task")
            });
        }
        let machine = peer.machine()?;
        let sender = Sender {
            repository: task.repository_id.clone(),
            selection: Selection::capture(repo, None)?,
            secrets: Secrets::default(),
        };
        let connection = Connection::open_peer(&machine, Some(until))?;
        Ok((machine, sender, connection))
    };
    let (machine, sender, connection) = match open() {
        Ok(opened) => opened,
        Err(error) => return save(Some((peer.runs_on.machine, format!("{error:#}")))),
    };

    // Only a failed initial connection can fall back to a local save.
    context.reserve(SteerDispatch {
        destination: machine.id,
        repository: sender.repository.clone(),
        task: Some(TaskDispatch {
            work: task.id.clone(),
            label: peer.runs_on.machine.label,
        }),
    })?;
    let response = context.send_task(connection, until, sender, message)?;
    context.steer_receipt(response)
}

/// `steer.send` on this Machine: the target names where it is saved, so a
/// client needs no checkout path.
fn send_steer(
    target: &SteerTarget,
    message: SteerMessage<'_>,
    source: SteerSource<'_>,
    steering: SteerDeliveryContext<'_>,
    context: &mut WriteContext<'_>,
) -> anyhow::Result<SteerReceipt> {
    use loopflow_execution::engine::session::{self, SteerScope};
    use loopflow_storage::steer::SteerOwner;

    let store = loopflow_execution::runtime::block_on(loopflow_execution::store::open_store(
        &loopflow_execution::store::storage_config_from_env()?,
    ))?;
    let store = std::sync::Arc::new(store);
    let participant = match source {
        SteerSource::Peer(sender) => sender.selection.participant.as_deref(),
        SteerSource::Local | SteerSource::Pinned => None,
    };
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
                    message,
                    source,
                    Some(steering),
                    context,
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
        message,
        participant,
        |store, steer| Ok(steering.read(store, steer)?),
    ))?)
}

fn steer_target_missing(work: &WorkId) -> Error {
    Error::new(ErrorCode::NotFound, format!("Work {work} was not found"))
}

/// The repository a steer for another Machine addresses, from this Machine's
/// plan of the Work or its record of the Session.
fn steer_repository(target: &SteerTarget, work: Option<&WorkId>) -> anyhow::Result<RepositoryId> {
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
pub(super) fn continue_work(work: &WorkId, from: Option<&str>) -> anyhow::Result<task::TaskRun> {
    let write = Write::RunContinue {
        work_id: work.clone(),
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

fn origin_sender(repository: RepositoryId) -> anyhow::Result<Sender> {
    Ok(Sender {
        repository,
        selection: Selection::origin_only()?,
        secrets: Secrets::default(),
    })
}

// Revision 77 requires a sender and checks its repository against the Work.
// Repository rows carry their own identity even when only the peer knows them.
const _: () = assert!(
    loopflow_execution::machine::wire::MIN_REVISION < 78,
    "delete attend_peer_repository and forward every pinned attend as resident"
);
fn attend_peer_repository(work: &WorkId) -> anyhow::Result<Option<RepositoryId>> {
    if let Some(repository) = work.to_repository_id() {
        return Ok(Some(repository));
    }
    let Some(store) = loopflow_execution::machine::task::read_registry()? else {
        return Ok(None);
    };
    Ok(store.work_repository_id(work)?)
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
    fn pinned_attend_supplies_only_the_origin_when_revision_77_can_accept_it() {
        use super::{RepositoryId, SteerDeliveryContext, WorkId, WriteContext};
        use loopflow_execution::store::{machines, opening};
        use loopflow_model::{durable::MachineId, plan::PlanField};
        use loopflow_storage::work::task::NewTask;

        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let store = opening::open_ephemeral(&home.path().join("loopflow.db")).unwrap();
        let here = machines::local_machine(&store).unwrap().id;
        let peer = MachineId::new();
        machines::add_machine(&store, &peer, "mini", "mini").unwrap();
        let repository = RepositoryId::new();
        let root = WorkId::from(&repository);
        let forward = |work: &WorkId, expected: Option<&RepositoryId>| {
            let change = Write::WorkAttend {
                work_id: work.clone(),
                attended: true,
                machine: Some(peer.clone()),
            };
            let error = change
                .run_with(
                    SteerDeliveryContext::Offline,
                    &mut WriteContext::default(),
                    |destination, sender, forwarded| {
                        assert_eq!(destination.id, peer);
                        let Write::WorkAttend { machine, .. } = forwarded else {
                            panic!()
                        };
                        assert_eq!(machine.as_ref(), expected.map(|_| &peer));
                        assert_eq!(sender.as_ref().map(|s| &s.repository), expected);
                        if let Some(sender) = sender {
                            assert!(sender.secrets.0.is_empty());
                            assert_eq!(sender.selection.profile.origin, here.as_str());
                            assert!(sender.selection.settings.is_none());
                        }
                        anyhow::bail!("captured forward")
                    },
                )
                .unwrap_err();
            assert_eq!(error.to_string(), "captured forward");
        };

        forward(&root, Some(&repository));
        forward(&WorkId::new(), None);
        let personal = WorkId::personal_root();
        let area = WorkId::new();
        store
            .save_work(
                &area,
                &[
                    PlanField::Parent(Some(personal.clone())),
                    PlanField::ShortName(Some("studio".into())),
                    PlanField::Title(Some("Studio".into())),
                ],
                None,
            )
            .unwrap();
        forward(&area, None);
        forward(&personal, None);

        // Register only after forwarding, then exercise the revision 77 receiver's check.
        let path = home.path().to_str().unwrap();
        store
            .register_repository(
                path,
                &store.repository_registration(path).unwrap(),
                &repository,
                true,
                None,
            )
            .unwrap();
        crate::lf::commands::work_route::require_peer_task(&repository, &root).unwrap();
        let task = WorkId::new();
        store
            .create_task(&NewTask {
                id: task.clone(),
                title: "Known".into(),
                description: String::new(),
                repository_id: repository.clone(),
                project_id: None,
                parent_task_id: None,
                due_date: None,
            })
            .unwrap();
        forward(&task, Some(&repository));

        for work_id in [root, personal] {
            for machine in [None, Some(here.clone())] {
                Write::WorkAttend {
                    work_id: work_id.clone(),
                    attended: machine.is_some(),
                    machine,
                }
                .run_with(
                    SteerDeliveryContext::Offline,
                    &mut WriteContext::default(),
                    |_, _, _| panic!("local attend forwarded"),
                )
                .unwrap();
            }
            assert!(store.task_open_at(&work_id).unwrap().is_some());
        }
    }

    #[test]
    fn protocol_p1_recovers_admission_from_its_frozen_origin_after_a_move() {
        use super::{
            Error, ErrorCode, RunAdmitRequest, SteerDeliveryContext, WriteContext, WriteResult,
        };
        use crate::lf::commands::read::Read;
        use loopflow_execution::machine::{client::Response, task::remote_task};
        use loopflow_execution::store::{machines, opening};
        use loopflow_model::id::WorkId;
        use loopflow_model::{durable::MachineId, id::TraceId};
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
        let work = WorkId::new();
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
            work_id: work.clone(),
            machine: None,
            flow: None,
            from: None,
            agent: None,
            approve: false,
        };
        let recover = |machine| Read::CreationGet {
            creation_id: request.creation_id.clone(),
            work_id: Some(request.work_id.clone()),
            machine,
        };
        let announce = Write::RunAdmit(request.clone());
        let run = |change: &Write, result: anyhow::Result<Response>| {
            change.run_with(
                SteerDeliveryContext::Offline,
                &mut WriteContext::default(),
                |peer, sender, write| {
                    let Write::RunAdmit(forwarded) = write else {
                        panic!("expected admission")
                    };
                    assert_eq!(peer.id, origin);
                    assert_eq!(forwarded.machine.as_ref(), Some(&origin));
                    assert_eq!(forwarded.work_id, work);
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
        let lost = Error::unconfirmed("reply dropped");
        assert_eq!(
            refused(run(&announce, Err(lost.into())).unwrap_err()),
            ErrorCode::OutcomeUnknown
        );
        assert!(store
            .creation_receipt(&request.creation_id)
            .unwrap()
            .is_none());

        place("next");
        assert_eq!(remote_task(&work).unwrap().unwrap().machine_id, next_owner);
        let checkpoint = super::CheckpointReplyRequest {
            run_step_id: loopflow_model::id::RunStepId::new(),
            generation: Some(1),
            reason: None,
            value: "continue".into(),
        };
        let pinned_reply = Write::RunAnswer {
            work_id: Some(work.clone()),
            machine: Some(origin.clone()),
            reply: checkpoint.clone(),
            session_id: None,
        };
        let Err(error) = pinned_reply.run_with(
            SteerDeliveryContext::Offline,
            &mut WriteContext::default(),
            |_, _, _| panic!("a moved checkpoint must not be sent to either Machine"),
        ) else {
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
            work_id: Some(work.clone()),
            machine: Some(origin.clone()),
        };
        let waiting = json!({"kind": "waiting"});
        assert_eq!(
            readback
                .read_with(None, &|| false, |peer, scope, _| {
                    assert_eq!(peer.id, origin, "readback stays on the reporting Machine");
                    assert!(scope.is_none(), "historical reads use the resident store");
                    Ok(response(waiting.clone()))
                })
                .unwrap(),
            waiting
        );
        let receipt = json!({"kind": "run.admit", "creation_id": request.creation_id, "milestone": "complete"});
        assert_eq!(
            recover(None)
                .read_with(None, &|| false, |peer, scope, _| {
                    assert_eq!(peer.id, origin);
                    assert!(
                        scope.is_none(),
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
                .run_with(
                    SteerDeliveryContext::Offline,
                    &mut WriteContext::default(),
                    |_, _, _| {
                        panic!("conflicting requests must not reach a peer");
                    },
                )
                .unwrap_err();
            assert_eq!(refused(error), ErrorCode::Conflict);
        }
        assert_eq!(
            recover(Some(next_owner.clone()))
                .read_with(None, &|| false, |peer, scope, _| {
                    assert_eq!(
                        peer.id, next_owner,
                        "an explicitly pinned read bypasses the dispatch"
                    );
                    assert!(scope.is_none());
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
            .run_with(
                SteerDeliveryContext::Offline,
                &mut WriteContext::default(),
                |_, _, _| {
                    panic!("an absent origin must not redirect this admission");
                },
            )
            .unwrap_err();
        assert_eq!(refused(error), ErrorCode::OutcomeUnknown);
    }

    #[test]
    fn typed_answers_keep_the_wire_shape() {
        use super::WriteResult;
        use loopflow_execution::engine::task::TaskRun;
        use serde_json::json;

        let running: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../loopflow-execution/tests/fixtures/dto/server/task_running.json"
        ))
        .unwrap();
        for expected in [
            running["result"].clone(),
            json!({"state": "ended", "issue": "LOO-1"}),
        ] {
            let result: TaskRun = serde_json::from_value(expected.clone()).unwrap();
            let actual = serde_json::to_value(WriteResult::RunContinue(Box::new(result))).unwrap();
            assert_eq!(actual, expected);
            assert_result_schema("run.continue", &actual);
        }
    }

    #[test]
    fn a_write_returns_its_declared_type() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _restore = crate::test_ambient::EnvGuard::clear(&["LF_HOME", "XDG_CONFIG_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        std::env::set_var("XDG_CONFIG_HOME", home.path().join(".config"));
        std::fs::create_dir(home.path().join("themes")).unwrap();
        std::fs::write(
            home.path().join("themes/dark"),
            "background = #171924\nforeground = #CAD2EF\n",
        )
        .unwrap();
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
        let decoded: loopflow_execution::engine::config::ThemeDeclaration =
            serde_json::from_value(expected).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), actual);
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
}
