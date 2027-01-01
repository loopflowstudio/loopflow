//! What a plan reads about each of its Tasks, one statement per concern over
//! every Task in scope, so a reading's cost does not grow a statement per Task.
use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};

use super::children::{ids_json, map_task_event_row, tracker_states_in};
use super::task_pause::PauseCleanup;
use super::work_tree::{work_links_in, work_rows_in, WorkLink, WorkRow};
use super::workspaces::{map_task_pr_row, TASK_PR_COLUMNS};
use super::{Auto, AutoState, SqliteStore};
use crate::execution::{TaskSection, TaskState, WorkingGroup};
use crate::planning_sync::TrackerActions;
use crate::work::task::{Task, TaskEvent, TaskPr, TaskPrId};
use crate::{StoreError, StoreResult, TrackerState};
use loopflow_model::delivery::QueuedCompletion;
use loopflow_model::durable::{RepositoryId, TaskOwnership};
use loopflow_model::id::WorkId;
use loopflow_model::plan::PublishedPullRequest;

#[derive(Debug)]
pub struct TaskPlanLinks {
    pub issue_url: Option<String>,
    pub pull_request: Option<PublishedPullRequest>,
}

/// The queued sentence and the PR it describes must come from the same snapshot.
#[derive(Debug, Default)]
pub struct TaskDelivery {
    pub pr: Option<TaskPr>,
    pub completion: Option<QueuedCompletion>,
}

/// Durable facts about a set of Tasks, read in one snapshot.
#[derive(Debug)]
pub struct TaskDetailFacts {
    pub work: HashMap<WorkId, WorkRow>,
    pub work_links: HashMap<WorkId, Vec<WorkLink>>,
    pub working_groups: HashMap<WorkId, WorkingGroup>,
    pub states: HashMap<WorkId, TaskState>,
    /// The hold and any cleanup still in progress, keyed by Task.
    pub holds: HashMap<WorkId, Option<PauseCleanup>>,
    pub open_children: HashMap<WorkId, u32>,
    pub delivery: HashMap<WorkId, TaskDelivery>,
    /// Predecessor PRs the Tasks are stacked on.
    pub parent_prs: HashMap<TaskPrId, TaskPr>,
    pub links: HashMap<WorkId, TaskPlanLinks>,
    /// Each owned Task's ownership; unowned Tasks are absent.
    pub ownership: HashMap<WorkId, TaskOwnership>,
    pub tracker_states: HashMap<WorkId, TrackerState>,
    pub latest_events: HashMap<WorkId, TaskEvent>,
    /// The name of the graph each Task took up.
    pub graph_names: HashMap<WorkId, String>,
    /// The step each Task stands at on its graph; absent while a run carries it.
    pub steps: HashMap<WorkId, String>,
    /// Each Task parked at a breakpoint: its breakpoint name and saved arrival JSON.
    pub breakpoints: HashMap<WorkId, (String, String)>,
    pub tracker_actions: HashMap<WorkId, TrackerActions>,
    pub repository_paths: HashMap<RepositoryId, String>,
}

impl SqliteStore {
    pub fn task_delivery(&self, work: &WorkId) -> StoreResult<TaskDelivery> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let ids = ids_json([work.as_str()]);
        Ok(task_deliveries_in(&snapshot, &ids)?
            .remove(work)
            .unwrap_or_default())
    }

    pub fn saved_task_detail_facts(
        &self,
        tasks: &[&Task],
        graph_detail: GraphDetailReader<'_>,
    ) -> StoreResult<(loopflow_model::durable::MachineId, TaskDetailFacts)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let json = ids_json(tasks.iter().map(|task| task.id.as_str()));
        let states = states_in(&snapshot, &json)?;
        let holds = keyed(
            &snapshot,
            "SELECT work_id,stopping_sessions IS NOT NULL,json_extract(stopping_sessions,'$[0].session')
             FROM work_local WHERE paused_at IS NOT NULL AND work_id IN (SELECT value FROM json_each(?1))",
            &json,
            |row| {
                let cleanup = PauseCleanup { worker_session: row.get(2)? };
                Ok((row.get::<_, WorkId>(0)?, row.get::<_, bool>(1)?.then_some(cleanup)))
            },
        )?;
        let (local, ownership) = super::task_ownership::ownerships_in(&snapshot, &json)?;
        let auto = auto_marks_in(&snapshot, &json)?;
        let mut working_groups = HashMap::new();
        let mut inspect = HashSet::new();
        for task in tasks {
            let Some(state) = states.get(&task.id) else {
                continue;
            };
            let state = state.lifecycle(task.state.as_deref());
            let owner = ownership.get(&task.id);
            let remote = owner.is_some_and(|owner| owner.runs_on(&local).is_some());
            let held = !remote && holds.contains_key(&task.id);
            if TaskSection::of(state, owner.is_some(), remote, held) != TaskSection::Working {
                continue;
            }
            let observed = state.observed_here(remote);
            let (group, check_graph) = WorkingGroup::before_graph(
                held,
                auto.get(&task.id).map(|mark| mark.state) == Some(AutoState::On),
                observed.is_some(),
            );
            working_groups.insert(task.id.clone(), group);
            if check_graph {
                inspect.insert(task.id.as_str());
            }
        }
        let mut graph_names = HashMap::new();
        let mut steps = HashMap::new();
        let mut breakpoints = HashMap::new();
        {
            let need_graph = ids_json(inspect);
            let mut query = snapshot.prepare(
                "SELECT task_id,json_extract(graph,'$.name'),step,run_start,
                        CASE WHEN task_id IN (SELECT value FROM json_each(?2)) THEN graph END,checkpoint
                 FROM primary_runs WHERE task_id IN (SELECT value FROM json_each(?1))",
            )?;
            let mut rows = query.query(params![&json, need_graph])?;
            while let Some(row) = rows.next()? {
                let id = row.get::<_, WorkId>(0)?;
                graph_names.insert(id.clone(), row.get::<_, String>(1)?);
                let step: String = row.get(2)?;
                let run_start: Option<String> = row.get(3)?;
                let breakpoint: Option<String> = row.get(5)?;
                if let Some(graph) = row.get::<_, Option<String>>(4)? {
                    if graph_detail(GraphDetailInput {
                        graph: &graph,
                        step: &step,
                        cursor: run_start.as_deref(),
                        auto: auto.get(&id),
                    })? {
                        working_groups.insert(id.clone(), WorkingGroup::Shipping);
                    }
                }
                if run_start.is_none() {
                    if let Some(arrival) = breakpoint {
                        breakpoints.insert(id.clone(), (step.clone(), arrival));
                    }
                    steps.insert(id, step);
                }
            }
        }
        let facts = TaskDetailFacts {
            work: work_rows_in(&snapshot, tasks, &json)?,
            work_links: work_links_in(&snapshot, &json)?,
            working_groups,
            states,
            holds,
            open_children: keyed(
                &snapshot,
                &format!(
                    "SELECT parent_task_id, COUNT(*) FROM tasks t
                     WHERE parent_task_id IN (SELECT value FROM json_each(?1)) AND {}
                     GROUP BY parent_task_id",
                    super::children::open_task_children_where()
                ),
                &json,
                |row| Ok((row.get::<_, WorkId>(0)?, row.get::<_, u32>(1)?)),
            )?,
            delivery: task_deliveries_in(&snapshot, &json)?,
            parent_prs: keyed(
                &snapshot,
                &format!(
                    "{TASK_PR_COLUMNS} WHERE id IN (SELECT parent_pr_id FROM workspaces
                     WHERE ended_at IS NULL AND work_id IN (SELECT value FROM json_each(?1)))"
                ),
                &json,
                |row| {
                    let pr: TaskPr = map_task_pr_row(row)?;
                    Ok((pr.id.clone(), pr))
                },
            )?,
            links: keyed(
                &snapshot,
                &format!(
                    "SELECT id,planning_url,{} FROM tasks w
                 WHERE id IN (SELECT value FROM json_each(?1))",
                    super::work_tree::PUBLICATION
                ),
                &json,
                |row| {
                    let pull_request = row
                        .get::<_, Option<String>>(2)?
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()
                        .map_err(|error| super::children::invalid_column(2, error))?;
                    Ok((
                        row.get::<_, WorkId>(0)?,
                        TaskPlanLinks {
                            issue_url: row.get(1)?,
                            pull_request,
                        },
                    ))
                },
            )?,
            ownership,
            tracker_states: tracker_states_in(&snapshot, tasks, true)?,
            latest_events: keyed(
                &snapshot,
                "SELECT id, task_id, kind_json, created_at FROM task_events
                 WHERE id IN (SELECT max(id) FROM task_events
                    WHERE task_id IN (SELECT value FROM json_each(?1)) GROUP BY task_id)",
                &json,
                |row| {
                    let event = map_task_event_row(row)?;
                    Ok((event.task_id.clone(), event))
                },
            )?,
            graph_names,
            steps,
            breakpoints,
            tracker_actions: super::planning_sync::task_tracker_actions_in(&snapshot, &json)?,
            repository_paths: repository_paths_in(&snapshot)?,
        };
        snapshot.commit()?;
        Ok((local, facts))
    }
}

/// Inputs for inspecting a Task's captured Graph inside `saved_task_detail_facts`.
#[derive(Debug)]
pub struct GraphDetailInput<'a> {
    pub graph: &'a str,
    pub step: &'a str,
    pub cursor: Option<&'a str>,
    pub auto: Option<&'a Auto>,
}

/// Execution interprets the cursor and the CLI recognizes commands that land a PR.
pub type GraphDetailReader<'a> = &'a mut dyn FnMut(GraphDetailInput<'_>) -> StoreResult<bool>;

/// Read only the auto marks on the Tasks in this reading.
fn auto_marks_in(conn: &Connection, ids: &str) -> StoreResult<HashMap<WorkId, Auto>> {
    let mut statement = conn.prepare(
        "SELECT task_id,state AS auto_state,set_at,set_by FROM task_auto WHERE task_id IN (SELECT value FROM json_each(?1))",
    )?;
    let mut rows = statement.query([ids])?;
    let mut marks = HashMap::new();
    while let Some(row) = rows.next()? {
        marks.insert(row.get::<_, WorkId>(0)?, Auto::read(row)?);
    }
    Ok(marks)
}

pub(super) fn task_deliveries_in(
    conn: &Connection,
    ids: &str,
) -> StoreResult<HashMap<WorkId, TaskDelivery>> {
    let mut deliveries = keyed(
        conn,
        &format!(
            "{TASK_PR_COLUMNS} WHERE rowid IN (
                 SELECT (SELECT rowid FROM pull_requests WHERE task_id=value AND historical=0
                         ORDER BY sequence DESC LIMIT 1) FROM json_each(?1)
             )"
        ),
        ids,
        |row| {
            let pr: TaskPr = map_task_pr_row(row)?;
            Ok((
                pr.task_id.clone(),
                TaskDelivery {
                    pr: Some(pr),
                    completion: None,
                },
            ))
        },
    )?;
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
    let mut prefixes = super::children::short_task_prefixes(
        conn,
        queued
            .iter()
            .filter(|(_, label, _)| label.is_none())
            .map(|(id, ..)| id),
    )?;
    for (id, label, error) in queued {
        let label = label
            .or_else(|| prefixes.remove(&id))
            .unwrap_or_else(|| id.to_string());
        let delivery = deliveries.entry(id).or_default();
        let hold = delivery.pr.as_ref().and_then(TaskPr::completion_hold);
        delivery.completion = Some(QueuedCompletion::of(&label, hold, error.as_deref()));
    }
    Ok(deliveries)
}

fn keyed<K: std::hash::Hash + Eq, V>(
    conn: &Connection,
    sql: &str,
    ids: &str,
    map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<(K, V)>,
) -> StoreResult<HashMap<K, V>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([ids], map)?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(StoreError::from)
}

/// Each listed Task's state, in one statement; `ids` is a JSON array.
pub(super) fn states_in(conn: &Connection, ids: &str) -> StoreResult<HashMap<WorkId, TaskState>> {
    let sql = format!(
        "SELECT t.id,{} FROM tasks t WHERE t.id IN (SELECT value FROM json_each(?1))",
        super::durable::task_state_sql("t")
    );
    let labels = keyed(conn, &sql, ids, |row| {
        Ok((row.get::<_, WorkId>(0)?, row.get::<_, String>(1)?))
    })?;
    labels
        .into_iter()
        .map(|(id, state)| {
            TaskState::parse(&state)
                .map(|state| (id, state))
                .ok_or_else(|| StoreError::InvalidData(format!("invalid Task state {state:?}")))
        })
        .collect()
}

fn repository_paths_in(conn: &Connection) -> StoreResult<HashMap<RepositoryId, String>> {
    let mut statement = conn.prepare_cached("SELECT id,repo FROM repository_plans")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
