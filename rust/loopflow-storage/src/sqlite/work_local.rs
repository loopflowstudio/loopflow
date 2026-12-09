//! Open, pause and completion are independent, Machine-local facts about Work.
use loopflow_model::{durable::TaskId, id::WorkId};
use rusqlite::{params, Connection, OptionalExtension};

use super::SqliteStore;
use crate::StoreResult;

pub(super) fn work_watched_sql(work: &str) -> String {
    format!("EXISTS(SELECT 1 FROM work_local l WHERE l.work_id={work} AND l.open_at IS NOT NULL)")
}

/// Work may start or wake its Task conversation on its own only while watched
/// on this Machine and not on auto. Explicit Session messages need no watch.
pub(super) fn work_attended_sql(work: &str) -> String {
    format!(
        "({watched} AND NOT EXISTS(
            SELECT 1 FROM task_auto auto_mark WHERE auto_mark.task_id={work} AND auto_mark.state='on'))",
        watched = work_watched_sql(work),
    )
}

impl SqliteStore {
    pub fn set_work_open(&self, work: &WorkId, open: bool) -> StoreResult<Option<i64>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        if !open {
            conn.execute(
                "UPDATE work_local SET open_at=NULL WHERE work_id=?1 AND open_at IS NOT NULL",
                [work],
            )?;
            return Ok(None);
        }
        let change = conn.savepoint()?;
        change.execute(
            "INSERT INTO work_local(work_id,open_at) VALUES(?1,unixepoch())
             ON CONFLICT(work_id) DO UPDATE SET open_at=excluded.open_at WHERE open_at IS NULL",
            [work],
        )?;
        let opened_at = change.query_row(
            "SELECT open_at FROM work_local WHERE work_id=?1",
            [work],
            |row| row.get(0),
        )?;
        change.commit()?;
        Ok(Some(opened_at))
    }

    /// When the Task was opened to a person here; `None` while it is closed.
    pub fn task_open_at(&self, task: &TaskId) -> StoreResult<Option<i64>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT open_at FROM work_local WHERE work_id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Take in the open state a move carried, replacing this Machine's.
    pub fn place_moved_task_open(&self, task: &TaskId, open_at: Option<i64>) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO work_local(work_id,open_at) VALUES(?1,?2)
             ON CONFLICT(work_id) DO UPDATE SET open_at=excluded.open_at
             WHERE open_at IS NOT excluded.open_at",
            params![task.as_str(), open_at],
        )?;
        Ok(())
    }
}

/// A named Work absorbing a duplicate inherits its open state, but not its
/// pending execution. Preserve the winning Work's timestamp if already open.
pub(super) fn transfer_open_in(conn: &Connection, previous: &str, winner: &str) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO work_local(work_id,open_at)
         SELECT ?2,open_at FROM work_local WHERE work_id=?1 AND open_at IS NOT NULL AND ?1<>?2
         ON CONFLICT(work_id) DO UPDATE SET open_at=excluded.open_at WHERE open_at IS NULL",
        params![previous, winner],
    )?;
    conn.execute(
        "UPDATE work_local SET open_at=NULL WHERE work_id=?1 AND open_at IS NOT NULL AND ?1<>?2",
        params![previous, winner],
    )?;
    Ok(())
}

pub(super) fn set_pause_in(
    conn: &Connection,
    task: &TaskId,
    at: i64,
    by: &str,
    stopping: Option<&str>,
) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO work_local(work_id,paused_at,paused_by,stopping_sessions)
         VALUES(?1,?2,?3,?4)
         ON CONFLICT(work_id) DO UPDATE SET paused_at=excluded.paused_at,
             paused_by=excluded.paused_by,stopping_sessions=excluded.stopping_sessions",
        params![task.as_str(), at, by, stopping],
    )?;
    Ok(())
}

pub(super) fn clear_pause_in(conn: &Connection, task: &TaskId) -> StoreResult<bool> {
    Ok(conn.execute(
        "UPDATE work_local SET paused_at=NULL,paused_by=NULL,stopping_sessions=NULL
         WHERE work_id=?1 AND paused_at IS NOT NULL",
        [task.as_str()],
    )? != 0)
}

pub(super) fn settle_pause_in(conn: &Connection, task: &TaskId) -> StoreResult<()> {
    conn.execute(
        "UPDATE work_local SET stopping_sessions=NULL WHERE work_id=?1 AND stopping_sessions IS NOT NULL",
        [task.as_str()],
    )?;
    Ok(())
}

pub(super) fn request_completion_in(
    conn: &Connection,
    task: &TaskId,
    request: i64,
) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO work_local(work_id,completion_request) VALUES(?1,?2)
         ON CONFLICT(work_id) DO UPDATE SET completion_request=excluded.completion_request",
        params![task.as_str(), request],
    )?;
    Ok(())
}

pub(super) fn fail_completion_in(
    conn: &Connection,
    task: &TaskId,
    request: i64,
    error: &str,
) -> StoreResult<()> {
    conn.execute(
        "UPDATE work_local SET completion_error=?3
         WHERE work_id=?1 AND completion_request=?2 AND completion_error IS NOT ?3",
        params![task.as_str(), request, error],
    )?;
    Ok(())
}

pub(super) fn clear_completion_in(conn: &Connection, task: &TaskId) -> StoreResult<()> {
    conn.execute(
        "UPDATE work_local SET completion_request=NULL,completion_error=NULL
         WHERE work_id=?1 AND completion_request IS NOT NULL",
        [task.as_str()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use loopflow_model::id::WorkId;

    use crate::process::Starter;
    use crate::query_plans::{assert_no_empty_writes, growing_scans, statements};
    use crate::test_fixture::store_with_task;

    #[test]
    fn opening_work_changes_only_planning_and_keeps_its_hold_and_completion() {
        let (_home, store, task) = store_with_task();
        let work = WorkId::parse(task.as_str()).unwrap();
        store
            .begin_task_pause(&task, &Starter::Person { name: None }, vec![])
            .unwrap();
        store.settle_task_pause(&task, false).unwrap();
        let request = store.request_task_completion(&task, None).unwrap().unwrap();
        store
            .fail_task_completion(&task, request, "Merge required")
            .unwrap();

        for open in [true, false] {
            let mut expected = store.revision_map().unwrap();
            *expected.0.get_mut("planning").unwrap() += 1;
            let opened_at = store.set_work_open(&work, open).unwrap();
            assert_eq!(opened_at.is_some(), open);
            assert_eq!(store.revision_map().unwrap(), expected);
            assert_eq!(store.set_work_open(&work, open).unwrap(), opened_at);
            assert_eq!(store.revision_map().unwrap(), expected);

            let reads = statements(&store, || {
                assert_no_empty_writes(&store, || {
                    assert_eq!(store.work_by_id(&work).unwrap().unwrap().pinned, open);
                    assert!(store.is_task_held(&task).unwrap());
                    assert_eq!(
                        store.task_completion_pending(&task).unwrap(),
                        Some((request, "Merge required".into()))
                    );
                });
            });
            assert_eq!(growing_scans(&store, &reads), Vec::<String>::new());
        }
    }
}
