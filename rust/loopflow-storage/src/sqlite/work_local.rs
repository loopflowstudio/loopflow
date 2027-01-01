//! Open, pause and completion are independent, Machine-local facts about Work.
use std::collections::HashMap;

use loopflow_model::delivery::QueuedCompletion;
use loopflow_model::id::WorkId;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::SqliteStore;
use crate::StoreResult;

pub(super) fn work_attended_sql(work: &str) -> String {
    format!("EXISTS(SELECT 1 FROM work_local l WHERE l.work_id={work} AND l.open_at IS NOT NULL)")
}

/// Work may start or wake its Task conversation on its own only while attended
/// on this Machine and not on auto. Explicit Session messages need no attend.
pub(super) fn work_wakes_itself_sql(work: &str) -> String {
    format!(
        "({attended} AND NOT EXISTS(
            SELECT 1 FROM task_auto auto_mark WHERE auto_mark.task_id={work} AND auto_mark.state='on'))",
        attended = work_attended_sql(work),
    )
}

/// How long a retried attend still finds its receipt.
const RECEIPT_SECONDS: i64 = 7 * 24 * 60 * 60;

impl SqliteStore {
    pub fn queued_completion(&self, work: &WorkId) -> StoreResult<Option<QueuedCompletion>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let ids = super::children::ids_json([work.as_str()]);
        Ok(queued_completions_in(&snapshot, &ids)?.remove(work))
    }

    /// Set whether a person here attends `work`. Under a `key` already bound to
    /// this change nothing is written, so a late retry leaves a newer attend
    /// standing. `false` means the key names a different change.
    pub fn set_work_attended(
        &self,
        work: &WorkId,
        attended: bool,
        key: Option<&str>,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let change = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(key) = key {
            let bound = change
                .query_row(
                    "SELECT work_id,attended FROM work_attend_receipts WHERE idempotency_key=?1",
                    [key],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()?;
            if let Some((bound_work, bound_attended)) = bound {
                return Ok(bound_work == work.as_str() && bound_attended == attended);
            }
        }
        if attended {
            change.execute(
                "INSERT INTO work_local(work_id,open_at) VALUES(?1,unixepoch())
                 ON CONFLICT(work_id) DO UPDATE SET open_at=excluded.open_at WHERE open_at IS NULL",
                [work],
            )?;
        } else {
            change.execute(
                "UPDATE work_local SET open_at=NULL WHERE work_id=?1 AND open_at IS NOT NULL",
                [work],
            )?;
        }
        if let Some(key) = key {
            change.execute(
                "DELETE FROM work_attend_receipts WHERE recorded_at < unixepoch() - ?1",
                [RECEIPT_SECONDS],
            )?;
            change.execute(
                "INSERT INTO work_attend_receipts(idempotency_key,work_id,attended,recorded_at)
                 VALUES(?1,?2,?3,unixepoch())",
                params![key, work, attended],
            )?;
        }
        change.commit()?;
        Ok(true)
    }

    /// When the Task was opened to a person here; `None` while it is closed.
    pub fn task_open_at(&self, task: &WorkId) -> StoreResult<Option<i64>> {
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
}

/// Take in the open state a move carried, replacing this Machine's.
pub(super) fn place_moved_open_in(
    conn: &Connection,
    task: &WorkId,
    open_at: Option<i64>,
) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO work_local(work_id,open_at) VALUES(?1,?2)
         ON CONFLICT(work_id) DO UPDATE SET open_at=excluded.open_at
         WHERE open_at IS NOT excluded.open_at",
        params![task.as_str(), open_at],
    )?;
    Ok(())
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
    task: &WorkId,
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

pub(super) fn clear_pause_in(conn: &Connection, task: &WorkId) -> StoreResult<bool> {
    Ok(conn.execute(
        "UPDATE work_local SET paused_at=NULL,paused_by=NULL,stopping_sessions=NULL
         WHERE work_id=?1 AND paused_at IS NOT NULL",
        [task.as_str()],
    )? != 0)
}

pub(super) fn settle_pause_in(conn: &Connection, task: &WorkId) -> StoreResult<()> {
    conn.execute(
        "UPDATE work_local SET stopping_sessions=NULL WHERE work_id=?1 AND stopping_sessions IS NOT NULL",
        [task.as_str()],
    )?;
    Ok(())
}

/// Project only requests that still belong to open Work in this snapshot.
pub(super) fn queued_completions_in(
    conn: &Connection,
    ids: &str,
) -> StoreResult<HashMap<WorkId, QueuedCompletion>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT w.id,{},local.completion_error FROM work_local local
         CROSS JOIN tasks w ON w.id=local.work_id
         WHERE local.work_id IN (SELECT value FROM json_each(?1))
           AND local.completion_request IS NOT NULL AND {} AND w.planning_deleted_at IS NULL",
        super::work_tree::label_sql(),
        super::durable::task_open_sql("w"),
    ))?;
    let queued = query
        .query_map([ids], |row| {
            Ok((
                row.get::<_, WorkId>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if queued.is_empty() {
        return Ok(HashMap::new());
    }
    let ids = super::children::ids_json(queued.iter().map(|(id, ..)| id.as_str()));
    let prs = super::task_details::active_prs_in(conn, &ids)?;
    let mut prefixes = super::children::short_task_prefixes(
        conn,
        queued
            .iter()
            .filter(|(_, label, _)| label.is_none())
            .map(|(id, ..)| id),
    )?;
    Ok(queued
        .into_iter()
        .map(|(id, label, error)| {
            let label = label.or_else(|| prefixes.remove(&id));
            let hold = prs.get(&id).and_then(|pr| pr.completion_hold());
            let completion = QueuedCompletion::of(
                label.as_deref().unwrap_or(id.as_str()),
                hold,
                error.as_deref(),
            );
            (id, completion)
        })
        .collect())
}

pub(super) fn request_completion_in(
    conn: &Connection,
    task: &WorkId,
    request: i64,
) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO work_local(work_id,completion_request) VALUES(?1,?2)
         ON CONFLICT(work_id) DO UPDATE SET completion_request=excluded.completion_request",
        params![task.as_str(), request],
    )?;
    Ok(())
}

pub(super) fn set_completion_error_in(
    conn: &Connection,
    task: &WorkId,
    request: i64,
    error: Option<&str>,
) -> StoreResult<()> {
    conn.execute(
        "UPDATE work_local SET completion_error=?3
         WHERE work_id=?1 AND completion_request=?2 AND completion_error IS NOT ?3",
        params![task.as_str(), request, error],
    )?;
    Ok(())
}

pub(super) fn clear_completion_in(conn: &Connection, task: &WorkId) -> StoreResult<()> {
    conn.execute(
        "UPDATE work_local SET completion_request=NULL,completion_error=NULL
         WHERE work_id=?1 AND completion_request IS NOT NULL",
        [task.as_str()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {

    use crate::process::Starter;
    use crate::query_plans::{assert_no_empty_writes, growing_scans, statements};
    use crate::test_fixture::store_with_task;

    #[test]
    fn queued_completion_uses_the_work_path_and_newest_current_pr_while_open() {
        let (_home, store, task) = crate::test_fixture::unowned_task();
        let workspace = loopflow_model::id::WorkspaceId::new();
        store.conn.lock().unwrap().execute_batch(&format!(
            "UPDATE tasks SET short_name='sync',issue_identifier='LOO-12' WHERE id='{task}';
             INSERT INTO workspaces(id,work_id,repo_id,path,branch,base_commit)
             SELECT '{workspace}',id,repository_id,'/work','topic','abc' FROM tasks WHERE id='{task}';
             INSERT INTO pull_requests(id,task_id,workspace_id,sequence,slug,branch,base_commit,
                 github_number,github_url,publication_requested_at,created_at,updated_at)
             VALUES ('pr_00000000000000000000000000000001','{task}',NULL,1,'old','old','abc',1,'https://example.com/pull/1',1,1,1),
                    ('pr_00000000000000000000000000000002','{task}','{workspace}',2,'topic','topic','abc',2,'https://example.com/pull/2',1,1,1);"
        )).unwrap();
        let read = || store.work_execution_facts(task.clone()).unwrap().completion;
        assert_eq!(read(), None);
        store.request_task_completion(&task, None).unwrap().unwrap();
        assert_eq!(store.work_label(&task).unwrap(), "sync");
        assert_eq!(
            read().unwrap().sentence,
            "sync will complete when PR #2 merges"
        );
        store.abandon_task_now(&task, "superseded", None).unwrap();
        assert_eq!(read(), None);
    }

    #[test]
    fn queued_completion_changes_advance_planning() {
        let (_home, store, task) = crate::test_fixture::unowned_task();
        let planning = || store.revision_map().unwrap().0["planning"];
        let before = planning();
        let request = store.request_task_completion(&task, None).unwrap().unwrap();
        let queued = planning();
        assert!(queued > before);
        store
            .set_completion_error(&task, request, Some("blocked"))
            .unwrap();
        let failed = planning();
        assert!(failed > queued);
        store.reopen_task(&task, None).unwrap();
        assert!(planning() > failed);
        assert!(store
            .work_execution_facts(task.clone())
            .unwrap()
            .completion
            .is_none());

        let request = store.request_task_completion(&task, None).unwrap().unwrap();
        let queued = planning();
        store
            .complete_task(&store.task(&task).unwrap().unwrap(), request)
            .unwrap();
        assert!(planning() > queued);
        assert!(store
            .work_execution_facts(task)
            .unwrap()
            .completion
            .is_none());
    }

    #[test]
    fn requeueing_clears_only_the_current_error_and_keeps_the_request() {
        let (_home, store, task) = store_with_task();
        let queue = || store.request_task_completion(&task, None).unwrap().unwrap();
        let request = queue();
        store
            .set_completion_error(&task, request, Some("old refusal"))
            .unwrap();
        assert_eq!(queue(), request);
        assert_eq!(
            store.task_completion_pending(&task).unwrap(),
            Some((request, None))
        );

        let before = store.revision_map().unwrap();
        assert_eq!(queue(), request);
        store.set_completion_error(&task, request, None).unwrap();
        assert_eq!(store.revision_map().unwrap(), before);
    }

    #[test]
    fn opening_work_changes_only_planning_and_keeps_its_hold_and_completion() {
        let (_home, store, task) = store_with_task();
        store
            .begin_task_pause(&task, &Starter::Person { name: None }, vec![])
            .unwrap();
        store.settle_task_pause(&task, false).unwrap();
        let request = store.request_task_completion(&task, None).unwrap().unwrap();
        store
            .set_completion_error(&task, request, Some("Merge required"))
            .unwrap();

        for open in [true, false] {
            let mut expected = store.revision_map().unwrap();
            *expected.0.get_mut("planning").unwrap() += 1;
            assert!(store.set_work_attended(&task, open, None).unwrap());
            assert_eq!(store.revision_map().unwrap(), expected);
            assert!(store.set_work_attended(&task, open, None).unwrap());
            assert_eq!(store.revision_map().unwrap(), expected);

            let reads = statements(&store, || {
                assert_no_empty_writes(&store, || {
                    assert_eq!(store.work_by_id(&task).unwrap().unwrap().pinned, open);
                    assert!(store.is_task_held(&task).unwrap());
                    assert_eq!(
                        store.task_completion_pending(&task).unwrap(),
                        Some((request, Some("Merge required".into())))
                    );
                });
            });
            assert_eq!(growing_scans(&store, &reads), Vec::<String>::new());
        }
    }

    #[test]
    fn a_retried_attend_leaves_a_newer_one_standing() {
        let (_home, store, task) = store_with_task();
        assert!(store.set_work_attended(&task, true, Some("first")).unwrap());
        assert!(store
            .set_work_attended(&task, false, Some("second"))
            .unwrap());

        let before = store.revision_map().unwrap();
        assert!(store.set_work_attended(&task, true, Some("first")).unwrap());
        assert_eq!(store.task_open_at(&task).unwrap(), None);
        assert_eq!(store.revision_map().unwrap(), before);

        assert!(!store
            .set_work_attended(&task, false, Some("first"))
            .unwrap());
    }
}
