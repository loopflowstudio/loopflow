//! Task activity for roadmap rows and the inventory for native workspaces.
use super::children::{task_wave_scope, TASK_VISIBLE};
use super::sessions::{SessionProjection, SessionProjectionInputs};
use super::{AutoState, SqliteStore};
use crate::execution::{TaskSection, TaskState};
use crate::work::selection::SelectionState;
use crate::{StoreError, StoreResult};
use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_model::id::WaveId;
use loopflow_model::program_status::State;
use rusqlite::{params, Connection, OptionalExtension};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

pub type TaskActivity = HashMap<TaskId, BTreeSet<SelectionState>>;

#[derive(Debug)]
pub struct WorkspaceTask {
    pub id: TaskId,
    pub title: String,
    pub checkout: Option<String>,
    pub started_here: bool,
}

/// Working Tasks come first, newest start first. Backlog follows planning rank.
pub fn task_sort_key(id: &str, rank: u32, started_at: Option<i64>) -> impl Ord {
    let rank = if started_at.is_some() { 0 } else { rank };
    (Reverse(started_at), rank, id.to_owned())
}

impl SqliteStore {
    /// Include unstarted Tasks so each remote Machine can check its own execution.
    pub fn open_workspace_tasks(
        &self,
        repository: &RepositoryId,
        wave: Option<&WaveId>,
    ) -> StoreResult<Vec<WorkspaceTask>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let scope = task_wave_scope(wave, "?2");
        let state = super::durable::task_state_sql("t");
        let mut query = snapshot.prepare(&format!(
            "SELECT t.id,t.issue_title,c.path,t.planning_rank,t.planning_state,{state},
                    EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=t.id AND p.paused_at IS NOT NULL)
             FROM tasks t
             LEFT JOIN workspaces c ON c.work_id=t.id AND c.repo_id=t.repository_id AND c.ended_at IS NULL
             WHERE t.repository_id=?1 AND {TASK_VISIBLE} AND {scope}"
        ))?;
        let mut rows = query.query(params![repository.as_str(), wave.map(WaveId::as_str)])?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next()? {
            let state: String = row.get(5)?;
            let lifecycle = TaskState::parse(&state)
                .ok_or_else(|| StoreError::InvalidData(format!("invalid Task state {state:?}")))?
                .lifecycle(row.get::<_, Option<String>>(4)?.as_deref());
            if lifecycle.is_terminal() {
                continue;
            }
            let task = WorkspaceTask {
                id: TaskId::from_raw(row.get::<_, String>(0)?),
                title: row.get(1)?,
                checkout: row.get(2)?,
                started_here: lifecycle != TaskState::Unstarted,
            };
            tasks.push((
                task,
                row.get::<_, u32>(3)?,
                lifecycle,
                row.get::<_, bool>(6)?,
            ));
        }
        let ids: Vec<_> = tasks.iter().map(|(task, ..)| task.id.clone()).collect();
        let (local, owners) = super::task_ownership::ownerships_in(&snapshot, &ids)?;
        let starts = start_times_in(
            &snapshot,
            tasks.iter().filter_map(|(task, _, state, held)| {
                let owner = owners.get(&task.id);
                let remote = owner.is_some_and(|claim| claim.runs_on(&local).is_some());
                (TaskSection::of(*state, owner.is_some(), remote, *held) == TaskSection::Working)
                    .then_some(task.id.as_str())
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

    pub fn projected_task_activity(
        &self,
        repository: &RepositoryId,
        inputs: &SessionProjectionInputs,
        projection: &SessionProjection,
    ) -> StoreResult<Option<TaskActivity>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let Some(snapshot) = inputs.pin(&mut conn)? else {
            return Ok(None);
        };
        let repo = repository_path_in(&snapshot, repository)?;
        Ok(Some(task_activity_in(&snapshot, &repo, projection)?))
    }
}

fn repository_path_in(conn: &Connection, repository: &RepositoryId) -> StoreResult<String> {
    conn.query_row(
        "SELECT repo FROM repository_plans WHERE id=?1",
        [repository.as_str()],
        |row| row.get(0),
    )
    .optional()?
    .ok_or(StoreError::NotFound)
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

pub fn task_selection_states(
    state: Option<TaskState>,
    section: TaskSection,
    claimed_or_published: bool,
    auto: Option<AutoState>,
    at_breakpoint: bool,
    activity: Option<&BTreeSet<SelectionState>>,
) -> BTreeSet<SelectionState> {
    let mut states = activity.cloned().unwrap_or_default();
    let open = matches!(section, TaskSection::Backlog | TaskSection::Working);
    if claimed_or_published && open {
        states.insert(SelectionState::Open);
    }
    if auto == Some(AutoState::On) && open {
        states.insert(SelectionState::Auto);
    }
    if at_breakpoint && open && state == Some(TaskState::Active) {
        states.insert(SelectionState::Breakpoint);
    }
    states.extend(state.map(|state| match state {
        TaskState::Unstarted => SelectionState::Unstarted,
        TaskState::Idle => SelectionState::Idle,
        TaskState::Active => SelectionState::Active,
        TaskState::Moving => SelectionState::Moving,
        TaskState::Done | TaskState::Abandoned => SelectionState::Done,
    }));
    states.extend(match section {
        TaskSection::Area => None,
        TaskSection::Backlog => Some(SelectionState::Backlog),
        TaskSection::Working => Some(SelectionState::Working),
        TaskSection::Done | TaskSection::Abandoned => Some(SelectionState::Done),
    });
    states
}

fn task_activity_in(
    conn: &Connection,
    repo: &str,
    projection: &SessionProjection,
) -> StoreResult<TaskActivity> {
    let sessions = super::sessions::session_summaries_in(
        conn,
        &crate::session::SessionFilter {
            repo: Some(repo.to_owned()),
            limit: 0,
            after: Some(String::new()),
            ..Default::default()
        },
        projection,
    )?;
    let mut activity = TaskActivity::new();
    for session in sessions
        .iter()
        .filter(|session| session.completed_at.is_none())
    {
        if let Some(task) = session.member_task() {
            let states = activity.entry(task.clone()).or_default();
            if session.available {
                states.insert(SelectionState::Available);
            }
            for report in session
                .program_status
                .iter()
                .flat_map(|status| &status.records)
            {
                let state = match report.state {
                    State::Working => SelectionState::Busy,
                    State::Blocked => SelectionState::Blocked,
                    State::Error => SelectionState::Error,
                    _ => continue,
                };
                states.insert(state);
            }
        }
    }
    Ok(activity)
}

#[cfg(test)]
mod tests {
    use super::{task_selection_states, task_sort_key, AutoState};
    use crate::execution::{TaskSection, TaskState};
    use crate::work::selection::SelectionState;
    use std::collections::BTreeSet;

    #[test]
    fn workspace_keeps_backlog_for_remote_routing_and_includes_nested_waves() {
        use loopflow_model::id::WaveId;
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("store.db")).unwrap();
        let repo = crate::test_fixture::repository(&store, "/repo");
        let root = WaveId::new();
        let nested = WaveId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO tasks(id,repository_id,parent_task_id,short_name,issue_identifier,issue_title,created_at,planning_rank,planning_state)
                 VALUES (?2,?1,?1,'root','FIX-0','Root',1,0,NULL),
                        (?3,?1,?2,'nested','FIX-1','Nested',1,0,NULL),
                        ('a',?1,?2,NULL,'FIX-2','Waiting',1,2,NULL),
                        ('b',?1,?3,NULL,'FIX-3','Started',1,1,NULL),
                        ('c',?1,?3,NULL,'FIX-4','Closed',1,0,'completed'),
                        ('d',?1,?1,NULL,'FIX-5','Elsewhere',1,3,NULL)",
                rusqlite::params![repo.as_str(),root,nested],
            ).unwrap();
            conn.execute(
                "INSERT INTO workspaces(work_id,repo_id,path) VALUES ('b',?1,'/repo/b')",
                [repo.as_str()],
            )
            .unwrap();
        }
        let tasks = store.open_workspace_tasks(&repo, Some(&root)).unwrap();
        assert_eq!(
            tasks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["Started", "Waiting"]
        );
        assert!(tasks[0].started_here);
        assert_eq!(tasks[0].checkout.as_deref(), Some("/repo/b"));
        assert!(!tasks[1].started_here);
        assert_eq!(store.open_workspace_tasks(&repo, None).unwrap().len(), 3);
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

    #[test]
    fn task_selection_states_show_only_observed_runtime_states() {
        use SelectionState::{Active, Auto, Breakpoint, Open, Working};
        for state in [TaskState::Unstarted, TaskState::Idle, TaskState::Active] {
            let states = task_selection_states(
                state.observed_here(true),
                TaskSection::Working,
                true,
                Some(AutoState::On),
                true,
                None,
            );
            assert_eq!(states, BTreeSet::from([Open, Working, Auto]));
        }
        let parked = task_selection_states(
            Some(TaskState::Active),
            TaskSection::Working,
            true,
            None,
            true,
            None,
        );
        assert_eq!(parked, BTreeSet::from([Open, Working, Active, Breakpoint]));
        let idle = task_selection_states(
            Some(TaskState::Idle),
            TaskSection::Working,
            true,
            None,
            true,
            None,
        );
        assert!(!idle.contains(&Breakpoint));
        for (state, expected) in [
            (TaskState::Moving, SelectionState::Moving),
            (TaskState::Done, SelectionState::Done),
            (TaskState::Abandoned, SelectionState::Done),
        ] {
            let section = TaskSection::of(state, true, true, false);
            let states = task_selection_states(
                state.observed_here(true),
                section,
                true,
                Some(AutoState::On),
                true,
                None,
            );
            assert!(states.contains(&expected));
            assert!(!states.contains(&Breakpoint));
        }
    }
}
