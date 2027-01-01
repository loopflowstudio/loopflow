//! A pause belongs to the Task on the Machine running it. The Graph stop and
//! the identities needed to finish a cut-short stop commit together.
use loopflow_model::id::WorkId;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::{children, durable, work_local, SqliteStore};
use crate::execution::TaskState;
use crate::process::Starter;
use crate::rows::now_unix;
use crate::work::task::TaskEventKind;
use crate::{StoreError, StoreResult};

/// Unsettled cleanup may still have a recorded worker OS session.
#[derive(Debug, Clone, Copy)]
pub struct PauseCleanup {
    pub worker_session: Option<u32>,
}

/// Members observed together in a worker's private OS session, before its
/// leader was asked to exit. A surviving member pins the session on retry.
#[derive(Debug, Serialize, Deserialize)]
pub struct StoppingSession {
    pub session: u32,
    pub members: Vec<(u32, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPause {
    pub at: i64,
    pub by: Starter,
}

pub(super) fn require_settled_in(conn: &Connection, task: &WorkId) -> StoreResult<()> {
    let pending: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_local WHERE work_id=?1 AND stopping_sessions IS NOT NULL)",
        [task.as_str()], |row| row.get(0))?;
    if pending {
        let issue = children::short_task_id(conn, task)?.unwrap_or_else(|| task.to_string());
        return Err(StoreError::InvalidData(format!(
            "Task is still stopping; repeat `lf task pause {issue}` to finish cleanup"
        )));
    }
    Ok(())
}

pub(super) fn clear_in(conn: &Connection, task: &WorkId) -> StoreResult<bool> {
    require_settled_in(conn, task)?;
    work_local::clear_pause_in(conn, task)
}

pub fn paused_sentence(issue: &str) -> String {
    format!("Task is paused. `lf run {issue}` continues it.")
}

pub(super) fn is_paused_in(conn: &Connection, task: &WorkId) -> StoreResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_local WHERE work_id=?1 AND paused_at IS NOT NULL)",
        [task.as_str()],
        |row| row.get(0),
    )?)
}

pub(super) fn require_unpaused_in(conn: &Connection, task: &WorkId) -> StoreResult<()> {
    if is_paused_in(conn, task)? {
        let issue = children::short_task_id(conn, task)?.unwrap_or_else(|| task.to_string());
        return Err(StoreError::InvalidData(paused_sentence(&issue)));
    }
    Ok(())
}

fn stopping_sessions_in(
    conn: &Connection,
    task: &WorkId,
) -> StoreResult<Option<Vec<StoppingSession>>> {
    let sessions: Option<String> = conn.query_row(
        "SELECT stopping_sessions FROM work_local WHERE work_id=?1 AND stopping_sessions IS NOT NULL",
        [task.as_str()], |r| r.get(0)).optional()?;
    Ok(sessions
        .map(|json| serde_json::from_str(&json))
        .transpose()?)
}

pub(super) fn place_moved_pause_in(
    tx: &rusqlite::Transaction<'_>,
    task: &WorkId,
    pause: Option<&TaskPause>,
) -> StoreResult<()> {
    clear_in(tx, task)?;
    if let Some(pause) = pause {
        work_local::set_pause_in(tx, task, pause.at, &serde_json::to_string(&pause.by)?, None)?;
    }
    Ok(())
}

impl SqliteStore {
    pub fn require_task_unpaused(&self, task: &WorkId) -> StoreResult<()> {
        require_unpaused_in(&self.conn.lock().expect("store mutex poisoned"), task)
    }

    pub fn is_task_held(&self, task: &WorkId) -> StoreResult<bool> {
        is_paused_in(&self.conn.lock().expect("store mutex poisoned"), task)
    }

    pub fn stopping_sessions(&self, task: &WorkId) -> StoreResult<Option<Vec<StoppingSession>>> {
        stopping_sessions_in(&self.conn.lock().expect("store mutex poisoned"), task)
    }

    /// The portable part of a pause. Process identities belong to the source Machine.
    pub fn task_pause(&self, task: &WorkId) -> StoreResult<Option<TaskPause>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let row = conn
            .query_row(
                "SELECT paused_at,paused_by FROM work_local WHERE work_id=?1 AND paused_at IS NOT NULL",
                [task.as_str()],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        row.map(|(at, by)| {
            Ok(TaskPause {
                at,
                by: serde_json::from_str(&by)?,
            })
        })
        .transpose()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn place_moved_task_pause(
        &self,
        task: &WorkId,
        pause: Option<&TaskPause>,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        place_moved_pause_in(&tx, task, pause)?;
        tx.commit()?;
        Ok(())
    }

    pub fn begin_task_pause(
        &self,
        task: &WorkId,
        by: &Starter,
        sessions: Vec<StoppingSession>,
    ) -> StoreResult<Vec<StoppingSession>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match durable::task_state_in(&tx, task)? {
            TaskState::Unstarted => {
                return Err(StoreError::InvalidData(
                    "Task has not started; nothing to pause".into(),
                ))
            }
            TaskState::Done | TaskState::Abandoned => {
                return Err(StoreError::InvalidData(
                    "Task is closed; nothing to pause".into(),
                ))
            }
            _ => {}
        }
        if is_paused_in(&tx, task)? {
            return Ok(stopping_sessions_in(&tx, task)?.unwrap_or_default());
        }
        work_local::set_pause_in(
            &tx,
            task,
            now_unix(),
            &serde_json::to_string(by)?,
            Some(&serde_json::to_string(&sessions)?),
        )?;
        children::insert_task_event_in(&tx, task, &TaskEventKind::Paused)?;
        tx.commit()?;
        Ok(sessions)
    }

    pub fn settle_task_pause(&self, task: &WorkId, draining: bool) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !draining {
            tx.execute(
                "UPDATE run_attempts SET ended_at=coalesce(ended_at,?2),exit_code=130,pid=NULL,os_started_at=NULL
                 WHERE (run_id,lf_process_id)=(SELECT run_id,lf_process_id FROM primary_runs WHERE task_id=?1)
                   AND exit_code IS NULL AND error IS NULL",
                params![task.as_str(), now_unix()],
            )?;
        }
        tx.execute("UPDATE agent_limit_recoveries SET retry_at=NULL,updated_at=?2
                    WHERE retry_at IS NOT NULL AND lf_process_id IN (
                      SELECT gs.lf_process_id FROM run_attempts g JOIN run_steps gs ON gs.graph_lf_process_id=g.lf_process_id WHERE g.task_id=?1)",
                    params![task.as_str(), now_unix()])?;
        work_local::settle_pause_in(&tx, task)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::paused_sentence;
    use crate::sqlite::durable::task_state_sql;

    #[test]
    fn completing_reopening_and_abandoning_a_task_clear_its_hold() {
        use crate::execution::TaskState;
        use crate::process::Starter;
        use loopflow_model::durable::WorkRef;

        let (_home, store, fixture, _) = crate::test_fixture::task();
        let id = fixture.id;
        let task = store
            .create_task(&crate::work::task::NewTask {
                id: id.clone(),
                repository_id: fixture.repository_id,
                parent_task_id: None,
                project_id: None,
                title: "Paused work".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        store
            .take_up_task_graph(&id, r#"{"name":"code","steps":[]}"#)
            .unwrap();
        store
            .begin_task_pause(&id, &Starter::Person { name: None }, vec![])
            .unwrap();
        let state = store.task_state(&id).unwrap();
        for error in [
            store.complete_task_now(&task, None, None).unwrap_err(),
            store
                .abandon(&WorkRef::Task(id.clone()), "superseded")
                .unwrap_err(),
        ] {
            assert!(error.to_string().contains("still stopping"), "{error}");
        }
        assert_eq!(store.task_state(&id).unwrap(), state);
        assert!(store.stopping_sessions(&id).unwrap().is_some());
        store.settle_task_pause(&id, false).unwrap();

        let pause = || {
            store
                .begin_task_pause(&id, &Starter::Person { name: None }, vec![])
                .unwrap();
            store.settle_task_pause(&id, false).unwrap();
        };
        // The refusal names the Task the way people type it, not its stored key.
        let refusal = store.require_task_unpaused(&id).unwrap_err().to_string();
        assert!(
            refusal.ends_with(&paused_sentence(&task.identifier)),
            "{refusal}"
        );
        store.reopen_task(&id, None).unwrap();
        assert!(store.task_pause(&id).unwrap().is_none());

        pause();
        let request = store.request_task_completion(&id, None).unwrap().unwrap();
        store.complete_task(&task, request).unwrap();
        assert_eq!(store.task_state(&id).unwrap(), TaskState::Done);
        assert!(store.task_pause(&id).unwrap().is_none());

        store.reopen_task(&id, None).unwrap();
        pause();
        store
            .abandon(&WorkRef::Task(id.clone()), "superseded")
            .unwrap();
        assert_eq!(store.task_state(&id).unwrap(), TaskState::Abandoned);
        assert!(store.task_pause(&id).unwrap().is_none());
    }

    #[test]
    fn pause_settles_a_crash_as_interrupted_without_overwriting_a_known_exit() {
        use crate::graph_process::{ExecutionResult, RunOwner};
        use crate::sqlite::task_work::TaskGraphClaim;
        use loopflow_model::id::LfProcessId;
        let (_home, store, task) = crate::test_fixture::store_with_task();
        let graph = r#"{"name":"code","steps":[]}"#;
        for exit in [None, Some(1)] {
            store.take_up_task_graph(&task, graph).unwrap();
            let id = LfProcessId::new();
            let mut launch = crate::test_fixture::graph_launch(&id, "code");
            launch.started.pid = Some(std::process::id());
            launch.started.os_started_at = Some(1);
            assert!(store
                .start_task_graph_run(
                    &task,
                    TaskGraphClaim {
                        graph,
                        step: "start",
                        stopped: None,
                        arrival: None,
                    },
                    "{}",
                    &launch
                )
                .unwrap());
            let attempt = || {
                store
                    .task_graph_row(&task)
                    .unwrap()
                    .unwrap()
                    .latest_attempt
                    .unwrap()
            };
            assert_eq!(attempt().pid, launch.started.pid);
            store
                .begin_task_pause(
                    &task,
                    &crate::process::Starter::Person { name: None },
                    vec![],
                )
                .unwrap();
            store.settle_task_pause(&task, true).unwrap();
            assert_eq!(attempt().result(), ExecutionResult::Running);
            store
                .finish_run(RunOwner::GraphRun, &id, 42, exit, None)
                .unwrap();
            store.settle_task_pause(&task, false).unwrap();
            assert_eq!(attempt().ended_at, Some(42));
            assert_eq!(attempt().exit_code, exit.or(Some(130)));
            assert!(!store.count_task_run_restart(&task, &id, 0).unwrap());
        }
    }

    #[test]
    fn arriving_at_end_while_paused_keeps_the_hold_without_requesting_completion() {
        use crate::execution::TaskState;
        use crate::process::Starter;
        use crate::sqlite::task_work::{TaskGraphClaim, END};
        use loopflow_model::id::LfProcessId;

        let (_home, store, fixture, _) = crate::test_fixture::task();
        let id = fixture.id;
        store
            .create_task(&crate::work::task::NewTask {
                id: id.clone(),
                repository_id: fixture.repository_id,
                parent_task_id: None,
                project_id: None,
                title: "Draining final step".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let graph = r#"{"name":"landing","steps":[]}"#;
        store.take_up_task_graph(&id, graph).unwrap();
        let attempt = LfProcessId::new();
        assert!(store
            .start_task_graph_run(
                &id,
                TaskGraphClaim {
                    graph,
                    step: "start",
                    stopped: None,
                    arrival: None,
                },
                r#"{"index":0}"#,
                &crate::test_fixture::graph_launch(&attempt, "landing"),
            )
            .unwrap());
        store
            .begin_task_pause(&id, &Starter::Person { name: None }, vec![])
            .unwrap();

        store.arrive_task_graph(&id, &attempt, END, None).unwrap();
        assert_eq!(store.task_state(&id).unwrap(), TaskState::Idle);
        assert!(store.task_pause(&id).unwrap().is_some());
        assert!(store.task_completion_pending(&id).unwrap().is_none());
        let row = store.task_graph_row(&id).unwrap().unwrap();
        assert_eq!(row.step, END);
        assert!(row.run.is_none());

        store.settle_task_pause(&id, false).unwrap();
        // An explicit run at the end clears the hold and requests completion.
        assert!(store.end_task_graph(&id, None, None).unwrap());
        assert!(store.task_pause(&id).unwrap().is_none());
        assert!(store.task_completion_pending(&id).unwrap().is_some());
    }

    #[test]
    fn board_looks_up_each_hold_by_task_on_a_ten_thousand_task_machine() {
        let (_home, store, seed) = crate::test_fixture::store_with_task();
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<9999)
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
             SELECT printf('task_%032x',i),t.repository_id,printf('OPS-%d',i),1
             FROM n JOIN tasks t ON t.id=?1",
            [seed.as_str()],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO workspaces(work_id,repo_id,path,branch) SELECT id,repository_id,'/work/'||id,id FROM tasks WHERE rowid%10=0 AND issue_identifier LIKE 'OPS-%';
             INSERT INTO work_local(work_id,paused_at,paused_by)
             SELECT work_id,1,'{\"kind\":\"person\",\"name\":\"test\"}' FROM workspaces WHERE path LIKE '/work/%';
             ANALYZE main;").unwrap();
        let query = format!(
            "SELECT count(*) FROM tasks t WHERE t.issue_identifier LIKE 'OPS-%' AND ({})='idle'",
            task_state_sql("t")
        );
        let plan = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|row| row.contains("SEARCH p USING PRIMARY KEY (work_id=?)")),
            "{plan:?}"
        );
        let now = std::time::Instant::now();
        let count = conn.query_row(&query, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count, 1000);
        eprintln!("{count} idle among 10,000 Tasks in {:?}", now.elapsed());
    }
}
