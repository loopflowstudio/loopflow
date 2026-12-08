//! What the Machine knows about delivery when it answers a steer.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ops::recovery::start_failure_reason;
use crate::steer::{self, Reach};
use crate::transport::registry::{CycleReadiness, Registry};
use loopflow_model::durable::MachineRef;
use loopflow_model::id::{LfSessionId, SteerId};
pub use loopflow_model::session::SessionDelivery;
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
#[serde(deny_unknown_fields)]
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

/// The wake facilities of the Machine answering the write.
#[derive(Debug, Clone, Copy)]
pub enum SteerDeliveryContext<'a> {
    Offline,
    Server(Option<&'a Registry>),
}

impl SteerDelivery {
    pub fn saved(steer: &SteerId, delivery: anyhow::Result<Self>) -> Self {
        // Saving succeeded. A failed reading cannot turn it into a refused write.
        match delivery {
            Ok(delivery) => delivery,
            Err(error) => {
                tracing::warn!(%steer, %error, "saved steer delivery unread");
                Self::owner(steer, "delivery status is unavailable", Vec::new())
            }
        }
    }

    fn owner(steer: &SteerId, next: &str, sessions: Vec<SessionDelivery>) -> Self {
        Self {
            reached: SteerReached::Owner,
            runs_on: None,
            sentence: format!("Saved {steer} · {next}"),
            sessions,
        }
    }
}

/// Who would read a steer that has not been saved yet.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SteerReaders {
    pub sessions: Vec<SessionDelivery>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub summary: Option<String>,
}

/// Every Machine derives one steer's rows from the same source (a Task
/// comment travels as `comment:<id>`; a moved steer keeps its source), so
/// the source names the steer across Machines.
fn origin_id(source: &str) -> loopflow_model::id::SteerOriginId {
    let origin = uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("loopflow/steer/{source}").as_bytes(),
    );
    loopflow_model::id::SteerOriginId::from_raw(format!("origin_{}", origin.simple()))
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
    ) -> loopflow_storage::StoreResult<SteerDelivery> {
        let (summary, sessions) = self.readers(store, store.steer_recipients(steer)?)?;
        Ok(SteerDelivery::owner(steer, &summary, sessions))
    }

    /// Who would read a steer sent now to `target`, by the same resolver and
    /// sentences as [`Self::read`]. `None` when the target is not here.
    pub fn preview(
        self,
        store: &SqliteStore,
        target: &loopflow_model::contract::SteerTarget,
    ) -> loopflow_storage::StoreResult<Option<SteerReaders>> {
        store
            .preview_steer_recipients(target)?
            .map(|recipients| {
                let (summary, sessions) = self.readers(store, recipients)?;
                Ok(SteerReaders {
                    sessions,
                    summary: Some(summary),
                })
            })
            .transpose()
    }

    fn readers(
        self,
        store: &SqliteStore,
        SteerRecipients { readers, task }: SteerRecipients,
    ) -> loopflow_storage::StoreResult<(String, Vec<SessionDelivery>)> {
        let mut read = Vec::with_capacity(readers.len());
        for reader in &readers {
            let process = ReaderProcess::observe(reader);
            let role = process.role(reader);
            let state = self.state(store, reader, process)?;
            read.push((role, state, reader));
        }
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
        Ok((clauses.join(" · "), sessions))
    }

    /// The saved steer with each Session's receipt from the same resolver
    /// as [`Self::read`]. `None` when it was never saved here.
    pub fn steer(
        self,
        store: &SqliteStore,
        steer: &SteerId,
    ) -> anyhow::Result<Option<loopflow_model::contract::Steer>> {
        use loopflow_model::contract::{Steer, SteerTarget, UnixSeconds};
        let Some(saved) = store.saved_steer(steer)? else {
            return Ok(None);
        };
        let target = match (saved.session, saved.work) {
            (Some(session), _) => Some(SteerTarget::Session {
                session_id: session.into(),
            }),
            (None, Some(work)) => Some(SteerTarget::Work {
                work_id: loopflow_model::id::WorkId::parse(&work)?,
            }),
            // A steer can name a Git repository that has no Work in this store.
            (None, None) => None,
        };
        let SteerDelivery {
            sentence, sessions, ..
        } = self.read(store, steer)?;
        let sentence = match saved.retracted_at {
            Some(_) => format!("Retracted {steer}."),
            None => sentence,
        };
        Ok(Some(Steer {
            id: saved.steer.id,
            origin_id: origin_id(&saved.steer.source),
            target,
            body: saved.steer.text,
            retracted_at: saved.retracted_at.map(UnixSeconds),
            retractable: saved.retracted_at.is_none() && !saved.claimed,
            sentence,
            deliveries: sessions,
        }))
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

        if process == ReaderProcess::Running {
            if !reader.interactive || !reader.idle {
                return Ok(Delivery::NextToolOrTurn);
            }
            if reader.chat && (!reader.can_wake || !reader.named()) {
                return Ok(Delivery::NextChatTurn);
            }
            if !reader.can_wake {
                return Ok(Delivery::NextToolOrTurn);
            }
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
            return Ok(reader
                .start_failure
                .as_deref()
                .map_or(Delivery::NeedsReopen, Delivery::StartFailed));
        }

        Ok(if reader.can_start {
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
        let Self::Server(terminals) = self else {
            return Delivery::ServerOffline;
        };
        if let Reach::Terminal(terminal) = &idle.reach {
            let readiness =
                terminals.and_then(|registry| registry.cycle_readiness(terminal, idle.pid).ok());
            return match readiness {
                Some(CycleReadiness::Ready) => Delivery::Wake,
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

    /// A store holding Task T-1 on Graph `code` with conversation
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
                 VALUES('repo_00000000000040008000000000000001','task_00000000000040008000000000000001','T-1',1);
                 INSERT INTO workspaces(work_id,path,repo_id) VALUES('task_00000000000040008000000000000001','/task',(SELECT repository_id FROM tasks WHERE id='task_00000000000040008000000000000001'));
                 INSERT INTO work_local(work_id,open_at) VALUES('task_00000000000040008000000000000001',1);
                 INSERT INTO task_primary_sessions(task_id,session_id) VALUES('task_00000000000040008000000000000001','primary');
                 INSERT INTO runs(task_id,graph,step,updated_at)
                 VALUES('task_00000000000040008000000000000001','{\"name\":\"code\",\"steps\":[]}','start',1);
                 UPDATE agent_sessions SET cwd='/task',task_id='task_00000000000040008000000000000001',title='T-1 memory store'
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
                "UPDATE agent_sessions SET cwd='/task',task_id='task_00000000000040008000000000000001',agent_os_started_at=?2
                 WHERE id=?1",
                rusqlite::params![session, if live { started } else { 1 }],
            )
            .unwrap();
    }

    fn summary(store: &SqliteStore) -> (Vec<String>, String) {
        let task = WorkRef::Task(TaskId::from_raw("task_00000000000040008000000000000001"));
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
            readers
                .sentence
                .strip_prefix(&format!("Saved {} · ", steer.id))
                .unwrap()
                .to_owned(),
        )
    }

    #[test]
    fn a_saved_steer_reads_as_its_owner_with_a_source_origin_until_retracted() {
        use loopflow_model::contract::SteerTarget;
        use loopflow_model::id::WorkId;
        use loopflow_storage::steer::SteerDeliveryMode;

        let (_home, store) = task();
        let named = store
            .save_session_steer(
                "primary",
                "Author",
                "Keep it small",
                SteerDeliveryMode::Immediate,
            )
            .unwrap();
        let read = SteerDeliveryContext::Offline
            .steer(&store, &named.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            read.target,
            Some(SteerTarget::Session {
                session_id: "primary".into()
            })
        );
        assert_eq!(read.body, "Keep it small");
        assert_eq!(
            read.sentence,
            SteerDeliveryContext::Offline
                .read(&store, &named.id)
                .unwrap()
                .sentence
        );
        assert!(read.retractable && read.retracted_at.is_none());
        assert_eq!(
            read.deliveries
                .iter()
                .map(|delivery| delivery.session.to_string())
                .collect::<Vec<_>>(),
            ["primary"]
        );
        store.retract_steer(&named.id).unwrap();
        let retracted = SteerDeliveryContext::Offline
            .steer(&store, &named.id)
            .unwrap()
            .unwrap();
        assert!(!retracted.retractable && retracted.retracted_at.is_some());
        assert_eq!(retracted.sentence, format!("Retracted {}.", named.id));
        assert_eq!(retracted.origin_id, read.origin_id);

        // A Task comment's steer is the same steer on every Machine that
        // derives it, and a repository steer belongs to the repository's Work.
        let author = serde_json::to_string(&Author::Named("Author".into())).unwrap();
        let mut origins = Vec::new();
        for (id, source) in [
            ("11111111-1111-4111-8111-111111111111", "comment:42"),
            ("22222222-2222-4222-8222-222222222222", "comment:42"),
        ] {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO steers(id,repo,source,revision,author,text,created_at,delivery_mode)
                     VALUES(?1,'/repo',?2,?1,?3,'Hold merges',1,'immediate')",
                    rusqlite::params![id, source, author],
                )
                .unwrap();
            let read = SteerDeliveryContext::Offline
                .steer(&store, &id.parse().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(
                read.target,
                Some(SteerTarget::Work {
                    work_id: WorkId::parse("repo_00000000000040008000000000000001").unwrap()
                })
            );
            origins.push(read.origin_id);
        }
        assert_eq!(origins[0], origins[1]);
        assert_ne!(origins[0], read.origin_id);
        assert!(SteerDeliveryContext::Offline
            .steer(
                &store,
                &"33333333-3333-4333-8333-333333333333".parse().unwrap()
            )
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_preview_names_the_readers_delivery_would_and_saves_nothing() {
        use loopflow_model::contract::SteerTarget;
        use loopflow_model::id::WorkId;

        let (_home, store) = task();
        member(&store, "worker", true);
        test_fixture::capture_as_graph_step(&store.conn.lock().unwrap(), "worker");
        let steers = |store: &SqliteStore| -> i64 {
            store
                .conn
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM steers", [], |row| row.get(0))
                .unwrap()
        };
        let preview = SteerDeliveryContext::Offline
            .preview(
                &store,
                &SteerTarget::Work {
                    work_id: WorkId::parse("task_00000000000040008000000000000001").unwrap(),
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(steers(&store), 0);
        let previewed = (
            preview
                .sessions
                .iter()
                .map(|reader| reader.session.to_string())
                .collect::<Vec<_>>(),
            preview.summary.unwrap(),
        );
        assert_eq!(previewed.0, ["worker", "primary"]);
        assert_eq!(previewed, summary(&store));

        let session = SteerDeliveryContext::Offline
            .preview(
                &store,
                &SteerTarget::Session {
                    session_id: "primary".into(),
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            session
                .sessions
                .iter()
                .map(|reader| reader.session.to_string())
                .collect::<Vec<_>>(),
            ["primary"]
        );
        assert_eq!(steers(&store), 1);
        assert!(SteerDeliveryContext::Offline
            .preview(
                &store,
                &SteerTarget::Work {
                    work_id: WorkId::parse("task_00000000000040008000000000000009").unwrap(),
                },
            )
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_dormant_closed_or_auto_conversation_reports_the_next_run_not_a_reopen() {
        use loopflow_model::contract::SteerTarget;
        use loopflow_model::id::WorkId;

        let (_home, store) = task();
        let id = "task_00000000000040008000000000000001";
        let work = WorkRef::Task(TaskId::from_raw(id));
        let target = SteerTarget::Work {
            work_id: WorkId::parse(id).unwrap(),
        };
        member(&store, "primary", false);
        let exec = |sql| store.conn.lock().unwrap().execute_batch(sql).unwrap();
        exec(
            "UPDATE agent_sessions SET agent_ended_at=2,start_failure='stale failure' WHERE id='primary';
             UPDATE work_local SET open_at=NULL;",
        );
        for auto in [false, true] {
            if auto {
                exec(
                    "UPDATE work_local SET open_at=1;
                     INSERT INTO task_auto(task_id,state,set_at,set_by)
                     SELECT work_id,'on',2,'{\"kind\":\"person\"}' FROM work_local;",
                );
            }
            let steer = store
                .save_steer(
                    &work,
                    &Author::Named("Author".into()),
                    "For the next worker",
                )
                .unwrap();
            let expected =
                "Task conversation \"T-1 memory store\" will read it the next time it runs";
            for delivery in [
                SteerDeliveryContext::Offline,
                SteerDeliveryContext::Server(None),
            ] {
                assert_eq!(
                    delivery.preview(&store, &target).unwrap().unwrap().sessions[0].sentence,
                    expected
                );
                assert_eq!(
                    delivery.read(&store, &steer.id).unwrap().sessions[0].sentence,
                    expected
                );
                assert_eq!(
                    delivery
                        .page(&store, &"primary".into(), 0, 8)
                        .unwrap()
                        .waiting
                        .as_deref(),
                    Some("will read it the next time it runs")
                );
            }
        }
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
             · Task conversation \"T-1 memory store\" will read it the next time it runs"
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
                 UPDATE run_attempts SET ended_at=2;",
            )
            .unwrap();
        let reopens =
            "Task conversation \"T-1 memory store\" will wake when the Machine server runs";
        let waits = "Task conversation \"T-1 memory store\" will read it the next time it runs";
        let next = |state: &str| {
            store.conn.lock().unwrap().execute_batch(state).unwrap();
            summary(&store).1
        };
        assert_eq!(
            next("UPDATE runs SET run_pid=1,run_os_started_at=1"),
            format!("the code Graph's next step reads it when it starts · {waits}")
        );
        // A stopped Graph: nothing runs until someone runs the Task.
        assert_eq!(
            next(
                "UPDATE runs SET run_pid=NULL,run_os_started_at=NULL,run_start=1,
                   lf_process_id=(SELECT lf_process_id FROM run_attempts)"
            ),
            format!("the code Graph's next step reads it when T-1 runs · {reopens}")
        );
        assert_eq!(
            next(
                "UPDATE work_local SET paused_at=1,paused_by='{\"kind\":\"person\",\"name\":\"Author\"}'"
            ),
            format!("the code Graph's next step reads it when T-1 runs · {reopens}")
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
                "UPDATE agent_sessions SET cwd='/task',task_id='task_00000000000040008000000000000001',interactive=0,
                   skill='implement',title='T-1 implement' WHERE id='worker';
                 UPDATE runs SET run_pid=1,run_os_started_at=1;",
            )
            .unwrap();
            test_fixture::capture_as_graph_step(&conn, "worker");
            conn.execute(
                "UPDATE run_steps SET pid=?1,os_started_at=?2",
                rusqlite::params![pid, started],
            )
            .unwrap();
        }
        let conversation =
            "Task conversation \"T-1 memory store\" will read it the next time it runs";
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
                "INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at)
                 SELECT run_id,lf_process_id,?1,1,'[]',2 FROM run_attempts",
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
                 UPDATE runs SET run_pid=1,run_os_started_at=1;",
            )
            .unwrap();
        let (sessions, text) = summary(&store);
        assert_eq!(sessions, ["debugger", "primary"]);
        assert_eq!(
            text,
            "running debug step \"T-1 debug\" will read it after a tool call or on its next turn \
             · the code Graph's next step reads it when it starts \
             · Task conversation \"T-1 memory store\" will read it the next time it runs"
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
            .save_session_steer(
                "worker",
                "Author",
                "Check the title",
                loopflow_storage::steer::SteerDeliveryMode::Immediate,
            )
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
        assert_eq!(readers.sentence, format!("Saved {} · {expected}", steer.id));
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
                 UPDATE runs SET run_pid=1,run_os_started_at=1;",
            )
            .unwrap();
        let (sessions, text) = summary(&store);
        assert_eq!(sessions, ["batch", "primary"]);
        assert_eq!(
            text,
            "running implement batch \"T-1 implement\" will read it after a tool call or on its next turn \
             · Task conversation \"T-1 memory store\" will read it the next time it runs"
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
                 DELETE FROM runs;"
            ),
            "nothing reads it until T-1 runs"
        );
        assert_eq!(
            next("UPDATE tasks SET planning_state='completed'"),
            "T-1 is finished"
        );
    }
}
