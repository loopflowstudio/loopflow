//! Task ordering and inventory for native workspaces.
use super::children::{task_wave_scope, TASK_VISIBLE};
use super::repositories::checkout_tasks;
use super::SqliteStore;
use crate::execution::{TaskSection, TaskState};
use crate::{StoreError, StoreResult};
use loopflow_model::id::WorkId;
use rusqlite::{params, Connection};
use std::cmp::Reverse;
use std::collections::HashMap;

#[derive(Debug)]
pub struct WorkspaceTask {
    pub id: WorkId,
    pub title: String,
    pub checkout: Option<String>,
}

/// Working Tasks come first, newest start first. Backlog follows planning rank.
pub fn task_sort_key(id: &str, rank: u32, started_at: Option<i64>) -> impl Ord {
    let rank = if started_at.is_some() { 0 } else { rank };
    (Reverse(started_at), rank, id.to_owned())
}

impl SqliteStore {
    /// Started Tasks under a Wave, or outside any Wave for a repository overview.
    pub fn open_workspace_tasks(
        &self,
        repo: &str,
        wave: Option<&WorkId>,
    ) -> StoreResult<Vec<WorkspaceTask>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let scope = match wave {
            Some(_) => task_wave_scope("?2"),
            None => format!(
                "?2 IS NULL AND {} IS NULL",
                crate::work::ancestry::nearest_area("t.id")
            ),
        };
        let state = super::durable::task_state_sql("t");
        let source = checkout_tasks();
        let mut query = snapshot.prepare(&format!(
            "SELECT t.id,t.issue_title,c.path,t.planning_rank,t.planning_state,{state},
                    EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=t.id AND p.paused_at IS NOT NULL)
             FROM {source}
             LEFT JOIN workspaces c ON c.work_id=t.id AND c.repo_id=t.repository_id AND c.ended_at IS NULL
             WHERE {TASK_VISIBLE} AND {scope}"
        ))?;
        let mut rows = query.query(params![repo, wave.map(WorkId::as_str)])?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next()? {
            let state: String = row.get(5)?;
            let lifecycle = TaskState::parse(&state)
                .ok_or_else(|| StoreError::InvalidData(format!("invalid Task state {state:?}")))?
                .lifecycle(row.get::<_, Option<String>>(4)?.as_deref());
            if lifecycle.is_terminal() {
                continue;
            }
            let id = row.get::<_, WorkId>(0)?;
            let task = WorkspaceTask {
                id,
                title: row.get(1)?,
                checkout: row.get(2)?,
            };
            tasks.push((
                task,
                row.get::<_, u32>(3)?,
                lifecycle,
                row.get::<_, bool>(6)?,
            ));
        }
        let ids = super::children::ids_json(tasks.iter().map(|(task, ..)| task.id.as_str()));
        let (local, owners) = super::task_ownership::ownerships_in(&snapshot, &ids)?;
        let working = |task: &WorkspaceTask, state, held| {
            let owner = owners.get(&task.id);
            let remote = owner.is_some_and(|claim| claim.runs_on(&local).is_some());
            TaskSection::of(state, owner.is_some(), remote, held) == TaskSection::Working
        };
        // A remote claim counts as Working even without local execution records.
        tasks.retain(|(task, _, state, held)| {
            *state != TaskState::Unstarted || working(task, *state, *held)
        });
        let starts = start_times_in(
            &snapshot,
            tasks.iter().filter_map(|(task, _, state, held)| {
                working(task, *state, *held).then_some(task.id.as_str())
            }),
        )?;
        tasks.sort_by_cached_key(|(task, rank, ..)| {
            let id = task.id.as_str();
            task_sort_key(id, *rank, starts.get(id).copied())
        });
        Ok(tasks.into_iter().map(|(task, ..)| task).collect())
    }

    pub fn task_start_times<'a>(
        &self,
        ids: impl Iterator<Item = &'a str>,
    ) -> StoreResult<HashMap<String, i64>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        start_times_in(&conn, ids)
    }
}

fn start_times_in<'a>(
    conn: &Connection,
    ids: impl Iterator<Item = &'a str>,
) -> StoreResult<HashMap<String, i64>> {
    let mut ids = ids.peekable();
    if ids.peek().is_none() {
        return Ok(HashMap::new());
    }
    let mut statement = conn.prepare_cached(
        "SELECT t.id, COALESCE(
            (SELECT MIN(o.at) FROM task_ownership o WHERE o.task_id=t.id AND o.kind != 'unclaim'),
            (SELECT e.created_at FROM task_events e WHERE e.task_id=t.id
             AND json_extract(e.kind_json,'$.kind')='started' ORDER BY e.id LIMIT 1),
            t.created_at)
         FROM tasks t WHERE t.id IN (SELECT value FROM json_each(?1))",
    )?;
    let rows = statement.query_map([super::children::ids_json(ids)], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::task_sort_key;

    #[test]
    fn workspace_includes_nested_started_tasks_only_in_the_wave() {
        use loopflow_model::id::WorkId;
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
        let repo = crate::test_fixture::repository(&store, "/repo");
        let root = WorkId::new();
        let nested = WorkId::new();
        let started = WorkId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO tasks(id,repository_id,parent_task_id,short_name,issue_identifier,issue_title,created_at,planning_rank,planning_state)
                 VALUES (?2,?1,?1,'root','FIX-0','Root',1,0,NULL),
                        (?3,?1,?2,'nested','FIX-1','Nested',1,0,NULL),
                        (?4,?1,?2,NULL,'FIX-2','Waiting',1,2,NULL),
                        (?5,?1,?3,NULL,NULL,'Started',1,1,NULL),
                        (?6,?1,?3,NULL,'FIX-4','Closed',1,0,'completed'),
                        (?7,?1,?1,NULL,'FIX-5','Elsewhere',1,3,NULL)",
                rusqlite::params![
                    repo.as_str(), root, nested, WorkId::new(), started, WorkId::new(), WorkId::new(),
                ],
            ).unwrap();
            conn.execute(
                "INSERT INTO workspaces(work_id,repo_id,path) VALUES (?1,?2,'/repo/b')",
                rusqlite::params![started, repo.as_str()],
            )
            .unwrap();
        }
        crate::test_fixture::rebind_repository(&store, "/repo");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO workspaces(work_id,repo_id,path)
                 SELECT id,repository_id,'/repo/a' FROM tasks WHERE issue_identifier='FIX-5'",
                [],
            )
            .unwrap();
        let tasks = store.open_workspace_tasks("/repo", Some(&root)).unwrap();
        assert_eq!(
            tasks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["Started"]
        );
        assert_eq!(tasks[0].checkout.as_deref(), Some("/repo/b"));
        let overview = store.open_workspace_tasks("/repo", None).unwrap();
        assert_eq!(
            overview
                .iter()
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>(),
            ["Elsewhere"]
        );
    }

    #[test]
    fn working_by_start_then_backlog_by_rank_with_id_breaking_ties() {
        let mut tasks = [
            ("e", 3, None),
            ("b", 1, Some(5)),
            ("a", 2, Some(5)),
            ("c", 0, Some(3)),
            ("d", 3, None),
            ("f", 2, None),
        ];
        tasks.sort_by_cached_key(|(id, rank, start)| task_sort_key(id, *rank, *start));
        assert_eq!(tasks.map(|(id, ..)| id), ["a", "b", "c", "f", "d", "e"]);
    }
}
