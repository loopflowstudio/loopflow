//! What the Machine knows about delivery when it answers a steer.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ops::recovery::start_failure_reason;
use crate::steer::{self, Inbox, Reach};
use crate::transport::registry::{CycleReadiness, Registry};
use loopflow_model::durable::MachineRef;
use loopflow_model::id::{LfSessionId, SteerId};
use loopflow_storage::execution::TaskState;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::steer::{SessionSteerPage, SteerRecipient, SteerRecipients, SteerTask};

/// Where the steer has been saved so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SteerReached {
    Owner,
    Shared,
    Here,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerDelivery {
    pub reached: SteerReached,
    #[serde(deserialize_with = "Option::deserialize")]
    pub runs_on: Option<MachineRef>,
    pub sentence: String,
    pub sessions: Vec<SessionDelivery>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerReceipt {
    /// The Task's identifier, when a steer was sent to a Task.
    #[serde(deserialize_with = "Option::deserialize")]
    pub identifier: Option<String>,
    pub steer_id: SteerId,
    pub delivery: SteerDelivery,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionDelivery {
    pub session: LfSessionId,
    pub sentence: String,
}

/// What the machine answering the steer can see about its readers.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerReaders {
    pub sessions: Vec<SessionDelivery>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub summary: Option<String>,
}

/// The wake facilities of the Machine answering the write.
#[derive(Debug, Clone, Copy)]
pub enum SteerDeliveryContext<'a> {
    Offline,
    Server(Option<&'a Registry>),
}

impl SteerDelivery {
    pub fn saved(steer: &SteerId, readers: anyhow::Result<SteerReaders>) -> Self {
        // Saving succeeded. A failed reading cannot turn it into a refused write.
        let (sessions, summary) = match readers {
            Ok(readers) => (readers.sessions, readers.summary),
            Err(error) => {
                tracing::warn!(%steer, %error, "saved steer delivery unread");
                (Vec::new(), None)
            }
        };
        // Older servers can return the Sessions without a summary.
        let next = summary
            .as_deref()
            .unwrap_or("delivery status is unavailable");
        Self {
            reached: SteerReached::Owner,
            runs_on: None,
            sentence: format!("Saved {steer} · {next}"),
            sessions,
        }
    }
}

/// The next reader when no current worker takes the steer.
fn next_reader(task: Option<&SteerTask>, no_readers: bool) -> Option<String> {
    let Some(task) = task else {
        return no_readers
            .then(|| "the next matching Session will read it when it runs".to_owned());
    };
    let issue = task.identifier.escape_debug();
    if task.state.is_terminal() {
        return no_readers.then(|| format!("{issue} is finished"));
    }
    let Some(graph) = &task.next_graph else {
        return no_readers.then(|| format!("nothing reads it until {issue} runs"));
    };
    let when = match task.state {
        TaskState::Moving => "when it starts".to_owned(),
        TaskState::Paused => format!("when {issue} is unpaused and runs"),
        _ => format!("when {issue} runs"),
    };
    Some(format!(
        "the {} Graph's next step reads it {when}",
        graph.escape_debug()
    ))
}

impl SteerDeliveryContext<'_> {
    /// The run first, followed by the forecast for a future worker, the Task
    /// conversation, and the other readers. A forecast has no Session row.
    pub fn read(
        self,
        store: &SqliteStore,
        steer: &SteerId,
    ) -> loopflow_storage::StoreResult<SteerReaders> {
        let SteerRecipients { readers, task } = store.steer_recipients(steer)?;
        let mut read = crate::observe::reading(|| {
            readers
                .iter()
                .map(|reader| {
                    let process = ReaderProcess::observe(reader);
                    let role = process.role(reader);
                    let state = self.state(store, reader, process)?;
                    Ok((role, state, reader))
                })
                .collect::<loopflow_storage::StoreResult<Vec<_>>>()
        })?;
        // Stable: within a rank, the store's Session order stands.
        read.sort_by_key(|(role, ..)| role.rank());
        let total = read.len();
        let others = read
            .iter()
            .filter(|(role, ..)| matches!(role, Role::Other))
            .count();
        let count_others = total > 2 && others > 1;
        // An interactive reader, even a running step, leaves the next step
        // its own copy.
        let runs = read.partition_point(|(role, ..)| role.is_run());
        let worker_named = read[..runs]
            .iter()
            .any(|(_, _, reader)| !reader.interactive);
        let mut clauses = Vec::new();
        let mut counts = BTreeMap::new();
        let mut sessions = Vec::with_capacity(total);
        for (role, state, reader) in read {
            let sentence = format!("{} {}", role.label(reader), state.sentence());
            if count_others && matches!(role, Role::Other) {
                *counts.entry(state.summary()).or_insert(0) += 1;
            } else {
                clauses.push(sentence.clone());
            }
            sessions.push(SessionDelivery {
                sentence,
                session: reader.session.clone(),
            });
        }
        if !worker_named {
            if let Some(next) = next_reader(task.as_ref(), total == 0) {
                clauses.insert(runs, next);
            }
        }
        if count_others {
            let counted = counts
                .into_iter()
                .map(|(state, count)| format!("{count} {state}"))
                .collect::<Vec<_>>()
                .join(", ");
            clauses.push(if others == total {
                format!("{total} Sessions: {counted}")
            } else {
                format!("{others} other Sessions: {counted}")
            });
        }
        Ok(SteerReaders {
            sessions,
            summary: Some(clauses.join(" · ")),
        })
    }

    /// Read a page and explain the pending input even when it is off this page.
    pub fn page(
        self,
        store: &SqliteStore,
        session: &LfSessionId,
        after: i64,
        limit: usize,
    ) -> loopflow_storage::StoreResult<SessionSteerPage> {
        let mut page = store.session_steers(session.as_str(), after, limit)?;
        if page.pending > 0 {
            let reader = store.session_steer_waiter(session.as_str())?;
            page.waiting = Some(
                self.state(store, &reader, ReaderProcess::observe(&reader))?
                    .sentence()
                    .into_owned(),
            );
        }
        Ok(page)
    }

    fn state<'a>(
        self,
        store: &SqliteStore,
        reader: &'a SteerRecipient,
        process: ReaderProcess,
    ) -> loopflow_storage::StoreResult<Delivery<'a>> {
        if reader.delivered {
            return Ok(Delivery::Delivered);
        }
        if reader.claimed {
            return Ok(Delivery::Claimed);
        }
        if process == ReaderProcess::Starting {
            return Ok(Delivery::Starting);
        }

        if reader.interactive && reader.idle {
            if let Some(idle) = steer::idle_conversations(store, Some(reader.session.as_str()))?
                .into_iter()
                .next()
            {
                let delivery = self.idle_delivery(&idle, reader.named());
                return Ok(match delivery {
                    Delivery::Wake | Delivery::ChatWake | Delivery::NeedsReopen => reader
                        .start_failure
                        .as_deref()
                        .map_or(delivery, Delivery::StartFailed),
                    _ => delivery,
                });
            }
        }

        Ok(if process == ReaderProcess::Running {
            if reader.interactive && reader.idle {
                if reader.chat && !reader.named() {
                    Delivery::NextChatTurn
                } else {
                    reader
                        .start_failure
                        .as_deref()
                        .map_or(Delivery::NeedsReopen, Delivery::StartFailed)
                }
            } else {
                Delivery::NextToolOrTurn
            }
        } else if reader.interactive && reader.named() {
            match (self, reader.start_failure.as_deref()) {
                (Self::Server(Some(_)), _) if reader.queued_start => Delivery::Start,
                (_, Some(failure)) => Delivery::StartFailed(failure),
                (Self::Server(Some(_)), None) => Delivery::Start,
                (Self::Server(None), None) => Delivery::NextOpen,
                (Self::Offline, None) => Delivery::ServerOffline,
            }
        } else if reader.finished_batch {
            Delivery::FinishedBatch
        } else {
            Delivery::NextOpen
        })
    }

    fn idle_delivery(self, idle: &steer::IdleConversation, named: bool) -> Delivery<'static> {
        if idle.chat && !named {
            return Delivery::NextChatTurn;
        }
        if let (Reach::Inbox(Inbox::Claude(key)), Some(thread)) = (&idle.reach, &idle.thread) {
            if crate::harness::claude::inbox_org_mismatch(key, &idle.cwd, thread) {
                return Delivery::AccountMismatch;
            }
        }
        let Self::Server(terminals) = self else {
            return Delivery::ServerOffline;
        };
        if let Reach::Terminal(terminal) = &idle.reach {
            let readiness =
                terminals.and_then(|registry| registry.cycle_readiness(terminal, idle.pid).ok());
            return match readiness {
                Some(CycleReadiness::Ready) => Delivery::Wake,
                Some(CycleReadiness::Cycling) => Delivery::Claimed,
                Some(CycleReadiness::Draft) => Delivery::Draft,
                Some(CycleReadiness::Unavailable) | None => Delivery::NeedsReopen,
            };
        }
        if idle.chat {
            Delivery::ChatWake
        } else {
            Delivery::Wake
        }
    }
}

/// Both the label and delivery timing use the same process observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReaderProcess {
    Running,
    Starting,
    Inactive,
}

impl ReaderProcess {
    fn observe(reader: &SteerRecipient) -> Self {
        if steer::is_live(reader.identity) {
            Self::Running
        } else if steer::is_live(reader.starting_step) {
            Self::Starting
        } else {
            Self::Inactive
        }
    }

    fn role(self, reader: &SteerRecipient) -> Role {
        match self {
            Self::Running if reader.graph_step => Role::RunningStep,
            Self::Running if !reader.interactive => Role::RunningBatch,
            Self::Starting => Role::StartingStep,
            _ if reader.graph_step => Role::Step,
            _ if reader.task_conversation => Role::TaskConversation,
            _ => Role::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    RunningStep,
    RunningBatch,
    StartingStep,
    Step,
    TaskConversation,
    Other,
}

impl Role {
    fn is_run(self) -> bool {
        matches!(
            self,
            Self::RunningStep | Self::RunningBatch | Self::StartingStep
        )
    }

    fn rank(self) -> u8 {
        if self.is_run() {
            0
        } else if self == Self::TaskConversation {
            1
        } else {
            2
        }
    }

    /// The reader's role and its title, or its ID when the title is empty.
    fn label(self, reader: &SteerRecipient) -> String {
        let name = if reader.title.is_empty() {
            reader.session.as_str().escape_debug().to_string()
        } else {
            // String debug formatting quotes the title and escapes controls
            // and embedded line breaks for both text and JSON receipts.
            format!("{:?}", reader.title)
        };
        if reader.addressed {
            return name;
        }
        let (status, kind) = match self {
            Self::RunningStep => ("running ", "step"),
            Self::RunningBatch => ("running ", "batch"),
            Self::StartingStep => ("starting ", "step"),
            Self::Step => ("", "step"),
            Self::TaskConversation => return format!("Task conversation {name}"),
            Self::Other => return name,
        };
        match &reader.skill {
            Some(skill) => format!("{status}{} {kind} {name}", skill.escape_debug()),
            None => format!("{status}{kind} {name}"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Delivery<'a> {
    Delivered,
    Claimed,
    NextToolOrTurn,
    Starting,
    Wake,
    ChatWake,
    AccountMismatch,
    Draft,
    NextChatTurn,
    Start,
    StartFailed(&'a str),
    ServerOffline,
    NeedsReopen,
    FinishedBatch,
    NextOpen,
}

impl Delivery<'_> {
    fn sentence(self) -> Cow<'static, str> {
        match self {
            Self::Delivered => "already received it",
            Self::Claimed => "is picking it up",
            Self::NextToolOrTurn => "will read it after a tool call or on its next turn",
            Self::Starting => "will read it when it starts",
            Self::Wake => "is set to wake",
            Self::ChatWake => "is set to wake in its terminal",
            Self::AccountMismatch => {
                "is on another Claude account and reads this when you send it a message"
            }
            Self::Draft => "will read it when you submit your draft",
            Self::NextChatTurn => "will read it when you start its next turn",
            Self::Start => "is set to reopen",
            Self::StartFailed(reason) => {
                return format!(
                    "could not start for the steer ({})",
                    start_failure_reason(reason)
                )
                .into();
            }
            Self::ServerOffline => "will wake when the Machine server runs",
            Self::NeedsReopen => "is idle and needs to be reopened to wake on its own",
            Self::FinishedBatch => "is a finished batch with no reader for this steer",
            Self::NextOpen => "will read it the next time it runs",
        }
        .into()
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Delivered => "received it",
            Self::Claimed => "picking it up",
            Self::NextToolOrTurn => "will read it after a tool call or on their next turn",
            Self::Starting => "will read it when they start",
            Self::Wake => "set to wake",
            Self::ChatWake => "set to wake in their terminals",
            Self::AccountMismatch => "on another Claude account",
            Self::Draft => "waiting for you to submit a draft",
            Self::NextChatTurn => "waiting for you to start their next turn",
            Self::Start => "set to reopen",
            Self::StartFailed(_) => "could not start",
            Self::ServerOffline => "waiting for the Machine server",
            Self::NeedsReopen => "need to be reopened to wake on their own",
            Self::FinishedBatch => "finished batches with no reader",
            Self::NextOpen => "will read it the next time they run",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SteerDeliveryContext;
    use loopflow_model::durable::{Author, TaskId, WorkRef};
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::test_fixture;

    /// A store holding Task `task` (T-1) on Graph `code` with conversation
    /// `primary`.
    fn task() -> (tempfile::TempDir, SqliteStore) {
        let home = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&home.path().join("lf.db")).unwrap();
        store.test_session(
            "primary",
            &loopflow_storage::session_record::new_artifact_key(),
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
                 INSERT INTO tasks(repository_id,id,issue_identifier,created_at)
                 VALUES('repo_00000000000040008000000000000001','task','T-1',1);
                 INSERT INTO task_checkouts(task_id,worktree) VALUES('task','/task');
                 INSERT INTO task_primary_sessions(task_id,session_id) VALUES('task','primary');
                 INSERT INTO task_graphs(task_id,graph,step,updated_at)
                 VALUES('task','{\"name\":\"code\",\"steps\":[]}','start',1);
                 UPDATE agent_sessions SET cwd='/task',task_id='task',title='T-1 memory store'
                 WHERE id='primary';",
            )
            .unwrap();
        (home, store)
    }

    /// A Session with a recorded agent in the Task; live when it is this
    /// test process.
    fn member(store: &SqliteStore, session: &str, live: bool) {
        test_fixture::start_steer_session(store, session);
        let started = crate::process::os_process::process_started_at(std::process::id())
            .unwrap()
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET cwd='/task',task_id='task',agent_os_started_at=?2
                 WHERE id=?1",
                rusqlite::params![session, if live { started } else { 1 }],
            )
            .unwrap();
    }

    fn summary(store: &SqliteStore) -> (Vec<String>, String) {
        let task = WorkRef::Task(TaskId::from_raw("task"));
        let steer = store
            .save_steer(&task, &Author::Named("Author".into()), "Keep the API small")
            .unwrap();
        let readers = SteerDeliveryContext::Offline
            .read(store, &steer.id)
            .unwrap();
        (
            readers
                .sessions
                .iter()
                .map(|reader| reader.session.to_string())
                .collect(),
            readers.summary.unwrap(),
        )
    }

    #[test]
    fn a_task_steer_receipt_names_the_running_step_first_then_the_task_conversation() {
        let (_home, store) = task();
        member(&store, "worker", true);
        test_fixture::capture_as_graph_step(&store.conn.lock().unwrap(), "worker");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET interactive=0,skill='implement',title='T-1 implement'
                 WHERE id='worker'",
                [],
            )
            .unwrap();
        let (sessions, run_and_conversation) = summary(&store);
        assert_eq!(sessions, ["worker", "primary"]);
        assert_eq!(
            run_and_conversation,
            "running implement step \"T-1 implement\" will read it after a tool call or on its next turn \
             · Task conversation \"T-1 memory store\" will wake when the Machine server runs"
        );

        for chat in ["chat-a", "chat-b"] {
            member(&store, chat, false);
        }
        let (sessions, text) = summary(&store);
        assert_eq!(sessions[..2], ["worker", "primary"]);
        assert_eq!(
            text,
            format!(
                "{run_and_conversation} · 2 other Sessions: 2 will read it the next time they run"
            )
        );

        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE agent_sessions SET agent_ended_at=2 WHERE id IN ('worker','chat-a','chat-b');
                 UPDATE graph_processes SET ended_at=2;",
            )
            .unwrap();
        let conversation =
            "Task conversation \"T-1 memory store\" will wake when the Machine server runs";
        let next = |state: &str| {
            store.conn.lock().unwrap().execute_batch(state).unwrap();
            summary(&store).1
        };
        assert_eq!(
            next("UPDATE task_graphs SET run_pid=1,run_os_started_at=1"),
            format!("the code Graph's next step reads it when it starts · {conversation}")
        );
        // A stopped Graph: nothing runs until someone runs the Task.
        assert_eq!(
            next(
                "UPDATE task_graphs SET run_pid=NULL,run_os_started_at=NULL,run_start=1,
                   lf_process_id=(SELECT lf_process_id FROM graph_processes)"
            ),
            format!("the code Graph's next step reads it when T-1 runs · {conversation}")
        );
        assert_eq!(
            next(
                "INSERT INTO task_pauses(task_id,paused_at,paused_by)
                 VALUES('task',1,'{\"kind\":\"person\",\"name\":\"Author\"}')"
            ),
            format!(
                "the code Graph's next step reads it when T-1 is unpaused and runs · {conversation}"
            )
        );
    }

    #[test]
    fn a_starting_step_has_its_own_receipt_before_the_provider_attaches() {
        let (_home, store) = task();
        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        store.test_session(
            "worker",
            &loopflow_storage::session_record::new_artifact_key(),
        );
        {
            let conn = store.conn.lock().unwrap();
            conn.execute_batch(
                "UPDATE agent_sessions SET cwd='/task',task_id='task',interactive=0,
                   skill='implement',title='T-1 implement' WHERE id='worker';
                 UPDATE task_graphs SET run_pid=1,run_os_started_at=1;",
            )
            .unwrap();
            test_fixture::capture_as_graph_step(&conn, "worker");
            conn.execute(
                "UPDATE graph_process_steps SET pid=?1,os_started_at=?2",
                rusqlite::params![pid, started],
            )
            .unwrap();
        }
        let conversation =
            "Task conversation \"T-1 memory store\" will wake when the Machine server runs";
        let (sessions, text) = summary(&store);
        assert_eq!(sessions, ["worker", "primary"]);
        assert_eq!(
            text,
            format!("starting implement step \"T-1 implement\" will read it when it starts · {conversation}")
        );

        // A newer step exists, but it has no Session yet. The previous capture
        // must not hide the forecast even if its launcher has not been reaped.
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO graph_process_steps(graph_lf_process_id,lf_process_id,node,iterations,started_at)
                 SELECT lf_process_id,?1,1,'[]',2 FROM graph_processes",
                [loopflow_model::id::LfProcessId::new()],
            )
            .unwrap();
        }
        let (sessions, text) = summary(&store);
        assert_eq!(sessions, ["primary"]);
        assert_eq!(
            text,
            format!("the code Graph's next step reads it when it starts · {conversation}")
        );
    }

    #[test]
    fn an_interactive_running_step_still_names_the_graphs_next_step() {
        let (_home, store) = task();
        member(&store, "debugger", true);
        test_fixture::capture_as_graph_step(&store.conn.lock().unwrap(), "debugger");
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE agent_sessions SET interactive=1,skill='debug',title='T-1 debug'
                 WHERE id='debugger';
                 UPDATE task_graphs SET run_pid=1,run_os_started_at=1;",
            )
            .unwrap();
        let (sessions, text) = summary(&store);
        assert_eq!(sessions, ["debugger", "primary"]);
        assert_eq!(
            text,
            "running debug step \"T-1 debug\" will read it after a tool call or on its next turn \
             · the code Graph's next step reads it when it starts \
             · Task conversation \"T-1 memory store\" will wake when the Machine server runs"
        );
    }

    #[test]
    fn a_direct_session_receipt_quotes_the_title_on_one_line() {
        let (_home, store) = task();
        member(&store, "worker", true);
        let title = "Review\nwith \x1b[2Kcontrols\u{9b} and \"quotes\"\u{2028}on one line";
        {
            let conn = store.conn.lock().unwrap();
            test_fixture::capture_as_graph_step(&conn, "worker");
            conn.execute(
                "UPDATE agent_sessions SET title=?1 WHERE id='worker'",
                [title],
            )
            .unwrap();
        }
        let steer = store
            .save_session_steer("worker", "Author", "Check the title")
            .unwrap();
        let readers = SteerDeliveryContext::Offline
            .read(&store, &steer.id)
            .unwrap();
        let expected = concat!(
            r#""Review\nwith \u{1b}[2Kcontrols\u{9b} and \"quotes\"\u{2028}on one line""#,
            " will read it after a tool call or on its next turn"
        );
        assert_eq!(readers.sessions[0].session.as_str(), "worker");
        assert_eq!(readers.sessions[0].sentence, expected);
        assert_eq!(readers.summary.as_deref(), Some(expected));
    }

    #[test]
    fn a_live_batch_outside_the_graph_takes_the_next_steps_copy() {
        let (_home, store) = task();
        member(&store, "batch", true);
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE agent_sessions SET interactive=0,skill='implement',title='T-1 implement'
                 WHERE id='batch';
                 UPDATE task_graphs SET run_pid=1,run_os_started_at=1;",
            )
            .unwrap();
        let (sessions, text) = summary(&store);
        assert_eq!(sessions, ["batch", "primary"]);
        assert_eq!(
            text,
            "running implement batch \"T-1 implement\" will read it after a tool call or on its next turn \
             · Task conversation \"T-1 memory store\" will wake when the Machine server runs"
        );
    }

    /// On a busy Task the batch is the run: named first, never counted.
    #[test]
    fn a_live_batch_beside_other_chats_is_named_not_counted() {
        let (_home, store) = task();
        for chat in ["chat-a", "chat-b"] {
            member(&store, chat, false);
        }
        member(&store, "batch", true);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET interactive=0,skill=NULL,title='T-1 batch'
                 WHERE id='batch'",
                [],
            )
            .unwrap();
        let (sessions, text) = summary(&store);
        assert_eq!(sessions[..2], ["batch", "primary"]);
        assert_eq!(
            text,
            "running batch \"T-1 batch\" will read it after a tool call or on its next turn \
             · Task conversation \"T-1 memory store\" will wake when the Machine server runs \
             · 2 other Sessions: 2 will read it the next time they run"
        );
    }

    #[test]
    fn a_task_steer_nobody_reads_says_when_someone_will() {
        let (_home, store) = task();
        let next = |state: &str| {
            store.conn.lock().unwrap().execute_batch(state).unwrap();
            summary(&store).1
        };
        assert_eq!(
            next(
                "DELETE FROM task_primary_sessions;
                 DELETE FROM task_graphs;"
            ),
            "nothing reads it until T-1 runs"
        );
        assert_eq!(
            next("UPDATE tasks SET planning_state='completed'"),
            "T-1 is finished"
        );
    }
}
