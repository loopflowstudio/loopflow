use crate::StoreResult;
use loopflow_model::durable::TaskId;

use super::SqliteStore;

impl SqliteStore {
    /// Whether work on the Task began: an owner, a started event, a Session or
    /// Graph step in its checkout, or a Graph past `start`.
    pub fn task_begun(&self, task: &TaskId) -> StoreResult<bool> {
        let mut connection = self.conn.lock().expect("store mutex poisoned");
        let conn = connection.savepoint()?;
        task_begun_in(&conn, task)
    }
}

pub(super) fn task_begun_in(conn: &rusqlite::Connection, task: &TaskId) -> StoreResult<bool> {
    let begun: bool = conn.query_row(
        // A recorded conversation counts even when the Task has no owner.
        &format!(
            "SELECT EXISTS(SELECT 1 FROM task_ownership WHERE task_id=?1)
                 OR EXISTS(SELECT 1 FROM task_events WHERE task_id=?1
                    AND json_extract(kind_json,'$.kind')='started')
                 OR EXISTS(SELECT 1 FROM agent_sessions s WHERE {})
                 OR EXISTS(SELECT 1 FROM run_attempts g JOIN run_steps gs
                    ON gs.graph_lf_process_id=g.lf_process_id WHERE g.task_id=?1)",
            super::task_work::session_in_task("s", "?1"),
        ),
        [task.as_str()],
        |row| row.get(0),
    )?;
    if begun {
        return Ok(true);
    }
    conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM primary_runs tg WHERE tg.task_id=t.id AND NOT (tg.step='start' AND tg.lf_process_id IS NULL)) FROM tasks t WHERE t.id=?1",
            [task.as_str()],
            |row| row.get(0),
        )
        .map_err(Into::into)
}
