//! Started primary conversations of recoverable Tasks checked out here, for the server's
//! recovery pass to start again, and the counters it keeps on them.

use loopflow_model::durable::TaskId;
use loopflow_model::id::{AgentProcessId, LfSessionId, TerminalId};
use rusqlite::{params, OptionalExtension};

use super::SqliteStore;
use crate::StoreResult;

/// Starts after which the pass stops trying and the Task says which command
/// continues.
pub const CONVERSATION_STARTS: u32 = 5;

/// The primary conversation of a recoverable Task checked out on this Machine, with
/// what decides whether the server starts it. Recovery launches it in the
/// Session's own directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskConversation {
    pub session: LfSessionId,
    pub task: TaskId,
    /// A recovery request names this agent generation, so one death never
    /// starts two providers.
    pub agent: AgentProcessId,
    pub start_failure: Option<String>,
    /// When the agent's end was recorded; `None` while its row is unfinished.
    pub ended_at: Option<i64>,
    pub idle_stopped_at: Option<i64>,
    /// The provider's exit, as its launcher saw it. `None` when nobody saw
    /// the end: the holder died, or the Machine restarted. It is written
    /// just before the end, so it is read on its own.
    pub exit_code: Option<i32>,
    /// The agent's recorded OS identity.
    pub identity: Option<(u32, i64)>,
    pub starts_since_turn: u32,
    pub last_started_at: Option<i64>,
}

/// A live primary Session and the facts its retirement watcher tracks. The
/// attached PID is the holder's foreground child, which can be a client of
/// a separate provider process.
#[derive(Debug)]
pub struct HeldTaskConversation {
    pub session: LfSessionId,
    pub task: TaskId,
    pub terminal: TerminalId,
    pub agent: AgentProcessId,
    pub child: (u32, i64),
    pub started_at: i64,
    pub open: bool,
    pub auto_on_at: Option<i64>,
    pub idle: bool,
}

const HELD_TASK_JOINS: &str = "
    JOIN task_primary_sessions tp ON tp.session_id=s.id
    LEFT JOIN session_activity act ON act.session_id=s.id
        AND act.agent_process_id=s.agent_process_id
        AND act.attachment_token=s.attachment_token";
const HELD_TASK: &str = "s.agent_process_id IS NOT NULL AND s.agent_ended_at IS NULL
    AND s.interactive=1 AND s.completed_at IS NULL AND s.moved_to_machine_id IS NULL
    AND s.held_terminal_id IS NOT NULL AND s.attached_pid IS NOT NULL
    AND s.attached_os_started_at IS NOT NULL AND s.agent_started_at IS NOT NULL";
const YIELDED: &str = "act.yielded=1 AND act.open_tools=0";

pub(super) fn task_checked_out_here_sql(work: &str) -> String {
    format!("EXISTS(SELECT 1 FROM workspaces pc WHERE pc.work_id={work} AND pc.ended_at IS NULL)")
}

/// SQL: Session row `s` is the local primary conversation of an unfinished,
/// watched manual Task `t`. Recovery also requires the Task's checkout here.
pub(super) fn attended_task_conversation_sql(s: &str, t: &str) -> String {
    format!(
        "({open} AND {attended}
          AND EXISTS(SELECT 1 FROM task_primary_sessions tp WHERE tp.session_id={s}.id AND tp.task_id={t}.id)
          AND {s}.completed_at IS NULL AND {s}.interactive=1
          AND {s}.moved_to_machine_id IS NULL)",
        open = super::durable::task_open_sql(t),
        attended = super::work_local::work_wakes_itself_sql(&format!("{t}.id")),
    )
}

impl SqliteStore {
    /// Track only running agents, not all primary Sessions or local Work.
    pub fn held_task_conversations(&self) -> StoreResult<Vec<HeldTaskConversation>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "SELECT s.id,tp.task_id,s.held_terminal_id,s.agent_process_id,
                s.attached_pid,s.attached_os_started_at,s.agent_started_at,
                l.open_at IS NOT NULL,auto_mark.set_at,COALESCE({YIELDED},0)
             FROM agent_sessions s INDEXED BY agent_sessions_unended_agent
             {HELD_TASK_JOINS}
             LEFT JOIN work_local l ON l.work_id=tp.task_id
             LEFT JOIN task_auto auto_mark ON auto_mark.task_id=tp.task_id AND auto_mark.state='on'
             WHERE {HELD_TASK}"
        ))?;
        let rows = query.query_map([], |row| {
            Ok(HeldTaskConversation {
                session: row.get(0)?,
                task: TaskId::from_raw(row.get::<_, String>(1)?),
                terminal: row.get(2)?,
                agent: row.get(3)?,
                child: (row.get(4)?, row.get(5)?),
                started_at: row.get(6)?,
                open: row.get(7)?,
                auto_on_at: row.get(8)?,
                idle: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Recheck the observed generation, its activity and wake steers in one
    /// reading, with the Session launch lock held by the caller.
    pub fn can_retire_held_task(&self, held: &HeldTaskConversation) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM agent_sessions s {HELD_TASK_JOINS}
                    WHERE s.id=?1 AND s.agent_process_id=?2 AND s.held_terminal_id=?3
                    AND s.attached_pid=?4 AND s.attached_os_started_at=?5 AND tp.task_id=?6
                    AND {HELD_TASK} AND {YIELDED}
                    AND NOT {attended}
                    AND NOT EXISTS({waking}))",
                attended = super::work_local::work_wakes_itself_sql("tp.task_id"),
                waking = super::steers::waking(false)
            ),
            params![
                held.session,
                held.agent,
                held.terminal,
                held.child.0,
                held.child.1,
                held.task.as_str(),
            ],
            |row| row.get(0),
        )?)
    }

    /// Started primary conversations of recoverable Tasks checked out on this
    /// Machine, most recently active Task first.
    pub fn task_conversations_here(&self) -> StoreResult<Vec<TaskConversation>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut statement = conn.prepare_cached(&format!(
            "SELECT s.id,t.id,s.agent_process_id,s.agent_ended_at,s.agent_exit_code,
                s.agent_pid,s.agent_os_started_at,s.starts_since_turn,s.last_started_at,s.start_failure,s.idle_stopped_at
             FROM task_primary_sessions tp
             JOIN tasks t ON t.id=tp.task_id
             JOIN agent_sessions s ON s.id=tp.session_id
             WHERE {here} AND {attended} AND s.agent_process_id IS NOT NULL
             ORDER BY t.updated_at DESC,t.id",
            here = task_checked_out_here_sql("t.id"),
            attended = attended_task_conversation_sql("s", "t"),
        ))?;
        let rows = statement.query_map([], |row| {
            Ok(TaskConversation {
                session: row.get(0)?,
                task: TaskId::from_raw(row.get::<_, String>(1)?),
                agent: row.get(2)?,
                ended_at: row.get(3)?,
                exit_code: row.get(4)?,
                identity: row.get::<_, Option<u32>>(5)?.zip(row.get(6)?),
                starts_since_turn: row.get(7)?,
                last_started_at: row.get(8)?,
                start_failure: row.get(9)?,
                idle_stopped_at: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Count a restart of `session` for its ended `agent`, and return its
    /// number. If another agent has started since, return `None`.
    pub fn record_conversation_start(
        &self,
        session: &LfSessionId,
        agent: &AgentProcessId,
        at: i64,
    ) -> StoreResult<Option<u32>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "UPDATE agent_sessions SET starts_since_turn=starts_since_turn+1,last_started_at=?3
                 WHERE id=?1 AND agent_process_id=?2 RETURNING starts_since_turn",
                params![session.as_str(), agent, at],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// A person started `session` at `at`: it is start zero. The pass's count
    /// begins again, and its next start waits the first backoff from this one,
    /// so it never races the person's own.
    pub fn record_persons_start(&self, session: &LfSessionId, at: i64) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE agent_sessions SET starts_since_turn=0,start_failure=NULL,last_started_at=?2
             WHERE id=?1",
            params![session.as_str(), at],
        )?;
        Ok(())
    }

    /// Why the last start of `session` failed, or `None` once one succeeded.
    pub fn record_start_failure(
        &self,
        session: &LfSessionId,
        failure: Option<&str>,
    ) -> StoreResult<()> {
        self.conn.lock().expect("store mutex poisoned").execute(
            "UPDATE agent_sessions SET start_failure=?2 WHERE id=?1 AND start_failure IS NOT ?2",
            params![session.as_str(), failure],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use loopflow_model::id::AgentProcessId;
    use rusqlite::params;

    use crate::query_plans::{growing_scans, statements};

    #[test]
    fn idle_retirement_rechecks_activity_and_wake_for_the_held_generation() {
        let (_home, store, task) = crate::test_fixture::store_with_task();
        let session = store
            .test_session("held-task", &crate::session_record::new_artifact_key())
            .id;
        let agent = AgentProcessId::new();
        let terminal = loopflow_model::id::TerminalId::new();
        store.create_terminal(&terminal, "test").unwrap();
        let exec = |sql: &str| store.conn.lock().unwrap().execute_batch(sql).unwrap();
        exec(&format!(
            "UPDATE agent_sessions SET interactive=1,task_id='{task}',held_terminal_id='{terminal}',
                agent_process_id='{agent}',agent_started_at=12,attached_pid=42,
                attached_os_started_at=10,attachment_token='current' WHERE id='{session}';
             INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{task}','{session}');
             INSERT INTO session_activity(session_id,attachment_token,observed_at,open_tools,
                pending_input,yielded,agent_process_id) VALUES('{session}','current',12,0,0,1,'{agent}');
             INSERT INTO work_local(work_id,open_at) VALUES('{task}',1);"
        ));
        let observed = store.held_task_conversations().unwrap().pop().unwrap();
        let can_retire = || store.can_retire_held_task(&observed).unwrap();
        assert!(observed.open && observed.idle);
        assert!(!can_retire(), "an open manual Work keeps its conversation");
        exec(&format!(
            "UPDATE work_local SET open_at=NULL;
             INSERT INTO steers(id,task_id,source,revision,author,text,created_at,delivery_mode)
             VALUES('work-direction','{task}','work-direction','1','{{\"kind\":\"person\"}}',
                    'Next Run only',13,'immediate');"
        ));
        let traced = statements(&store, || {
            assert_eq!(store.held_task_conversations().unwrap().len(), 1);
            assert!(can_retire(), "a Work steer cannot keep a closed Task awake");
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));

        exec("UPDATE session_activity SET yielded=0;");
        assert!(!can_retire(), "a running turn keeps its conversation");
        exec("UPDATE session_activity SET yielded=1,open_tools=1;");
        assert!(!can_retire(), "an open tool keeps its conversation");
        exec("UPDATE session_activity SET open_tools=0,attachment_token='old';");
        assert!(!can_retire(), "an old attachment cannot vouch for idleness");
        exec("UPDATE session_activity SET attachment_token='current';");
        let steer = store
            .save_session_steer(
                &session,
                "Fixture",
                "Open a turn",
                crate::steer::SteerDeliveryMode::Immediate,
            )
            .unwrap();
        assert!(!can_retire(), "an explicit message gets the next turn");
        store.deliver_session_steers(&session, &[steer.id]).unwrap();
        assert!(can_retire());
        exec("UPDATE agent_sessions SET attached_pid=43;");
        assert!(
            !can_retire(),
            "a changed child is not the observed generation"
        );
    }

    #[test]
    fn task_conversations_here_follows_task_checkout_not_session_cwd() {
        let (_home, store, task) = crate::test_fixture::store_with_task();
        let wave_id = store.task(&task).unwrap().unwrap().wave_id;
        let agent = loopflow_model::id::AgentProcessId::new();
        let session = store
            .test_session(
                "session_split_checkout",
                &crate::session_record::new_artifact_key(),
            )
            .id;
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "UPDATE workspaces SET path='/repo.task' WHERE work_id=?1",
                [task.as_str()],
            )
            .unwrap();
            conn.execute(
                "UPDATE agent_sessions SET task_id=?2,wave_id=?3,interactive=1,cwd='/repo.research',
                     agent_process_id=?4
                 WHERE id=?1",
                params![
                    session.as_str(),
                    task.as_str(),
                    wave_id.as_ref().map(|w| w.as_str()),
                    agent,
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO task_primary_sessions(task_id,session_id) VALUES(?1,?2)",
                params![task.as_str(), session.as_str()],
            )
            .unwrap();
        }

        let unbound = store
            .test_session(
                "session_unbound",
                &crate::session_record::new_artifact_key(),
            )
            .id;
        let summary = |id: &str| {
            let now = 1_800_000_000;
            let inputs = store.session_projection_inputs(now, Some(id)).unwrap();
            let projection = super::super::sessions::SessionProjection {
                now,
                live_agents: "[]".into(),
                evidence: Default::default(),
                holders: Default::default(),
                graph_results: Default::default(),
            };
            store
                .projected_session_summary(id, &inputs, &projection)
                .unwrap()
                .unwrap()
                .unwrap()
        };
        let is_recoverable = |expected| {
            let listed = store.task_conversations_here().unwrap();
            assert_eq!(listed.len(), usize::from(expected));
            if let Some(conversation) = listed.first() {
                assert_eq!(conversation.session, session);
                assert_eq!(conversation.task, task);
                assert_eq!(conversation.agent, agent);
            }
            let summary = summary(session.as_str());
            assert!(summary.task_checked_out_here);
            assert_eq!(summary.attended_task_conversation, expected);
        };
        is_recoverable(false);
        assert!(!summary(unbound.as_str()).task_checked_out_here);

        // Single-Session summary query plans by index on growing tables.
        let traced = statements(&store, || {
            assert!(summary(session.as_str()).task_checked_out_here);
        });
        let scans = growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{}", scans.join("\n"));

        let parent = store
            .test_session("parent-session", &crate::session_record::new_artifact_key())
            .id;
        let exec = |sql: &str| store.conn.lock().unwrap().execute_batch(sql).unwrap();
        exec(&format!(
            "INSERT INTO tasks(id,issue_identifier,created_at) VALUES('parent','T-2',1);
             UPDATE tasks SET parent_task_id='parent' WHERE id='{task}';
             UPDATE agent_sessions SET interactive=1 WHERE id='{parent}';
             INSERT INTO task_primary_sessions(task_id,session_id) VALUES('parent','{parent}');
             INSERT INTO work_local(work_id,open_at) VALUES('parent',1);"
        ));
        is_recoverable(false);
        exec(&format!(
            "INSERT INTO work_local(work_id,open_at) VALUES('{task}',1);"
        ));
        is_recoverable(true);
        exec(&format!(
            "INSERT INTO task_auto(task_id,state,set_at,set_by)
             VALUES('{task}','on',2,'{{\"kind\":\"person\"}}');"
        ));
        is_recoverable(false);
        exec("UPDATE task_auto SET state='off';");
        is_recoverable(true);

        // Ending the local checkout excludes the Task on both paths.
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE workspaces SET ended_at=unixepoch() WHERE work_id=?1",
                [task.as_str()],
            )
            .unwrap();
        assert!(store.task_conversations_here().unwrap().is_empty());
        assert!(!summary(session.as_str()).task_checked_out_here);
    }
}
