//! One association rule for CLI and Desktop. A Task's work is its Sessions and
//! its Graph runs; each records its Task once, when it starts
//! ([`starting_task_in`]), and reads follow that column, never a path.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::OptionalExtension;

use crate::task_session::TaskSession;
use crate::StoreResult;
use loopflow_model::durable::{RepositoryId, TaskId};
use loopflow_model::id::{LfProcessId, LfSessionId};

use crate::graph_process::{Execution, ExecutionStart};

use super::{sessions::DORMANT_SESSION, SqliteStore};

pub const START: &str = "start";
pub const END: &str = "end";

/// A Task's Sessions, Graph runs and Graph, read in one snapshot.
#[derive(Debug)]
pub struct TaskWorkRecords {
    pub sessions: Vec<TaskSession>,
    pub graph_processes: Vec<crate::execution::GraphProcessInventoryEntry>,
    pub graph: Option<SavedTaskGraphRow>,
}

/// Repository and Wave primaries keep their own scope, even in a Task checkout.
pub(super) fn counts_for_task(session: &str) -> String {
    format!("{session}.primary_scope IS NULL")
}

pub(super) fn session_in_task(session: &str, task: &str) -> String {
    format!("{session}.task_id={task} AND {}", counts_for_task(session))
}

/// Named Work primaries conduct their Work, not the checkout they happen to use.
pub(super) fn conducted_parent(session: &str) -> String {
    format!(
        "CASE {session}.primary_scope
        WHEN 'wave' THEN coalesce({session}.task_id,{session}.wave_id)
        ELSE CASE WHEN {session}.primary_scope IS NULL THEN {session}.task_id END END"
    )
}

fn conducted_tasks_in(
    conn: &rusqlite::Connection,
    filter: &str,
    args: impl rusqlite::Params,
) -> StoreResult<Vec<(TaskId, Option<String>)>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT DISTINCT c.id, CASE WHEN c.abandoned_at IS NOT NULL THEN 'abandoned'
            WHEN c.planning_state='completed' THEN 'done' END
         FROM agent_sessions s CROSS JOIN tasks c ON c.parent_task_id=({parent})
         WHERE {filter} ORDER BY c.created_at, c.id",
        parent = conducted_parent("s")
    ))?;
    let rows = query.query_map(args, |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    rows.map(|row| {
        let (id, closed) = row?;
        let id = TaskId::parse(&id)
            .map_err(|error| crate::StoreError::InvalidData(error.to_string()))?;
        Ok((id, closed))
    })
    .collect()
}

fn session_task_in(conn: &rusqlite::Connection, session: &str) -> StoreResult<Option<String>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT s.task_id FROM agent_sessions s WHERE s.id=?1 AND {}",
                counts_for_task("s")
            ),
            [session],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// SQL for the Task whose checkout is exactly `root`, lower id on a shared root.
fn checkout_at(root: &str) -> String {
    format!(
        "(SELECT c.work_id FROM workspaces c INDEXED BY workspaces_live_root
          WHERE c.ended_at IS NULL AND c.work_id IS NOT NULL
            AND (?3 IS NULL OR c.repo_id=?3) AND rtrim(c.path,'/')=rtrim({root},'/') ORDER BY c.work_id LIMIT 1)"
    )
}

/// The Task whose checkout is the Git worktree holding `dir` on this Machine:
/// root equality, so a worktree nested inside a Task's checkout is no Task's.
/// The root matches as `dir` is spelled and as it resolves through symlinks; a
/// directory no Git worktree holds is its own root, the only answer the store
/// has for a path that is gone.
pub(super) fn checkout_owner_in(
    conn: &rusqlite::Connection,
    dir: &Path,
    repository: Option<&RepositoryId>,
) -> StoreResult<Option<TaskId>> {
    let root = |dir: &Path| crate::address::worktree_root(dir).unwrap_or_else(|| dir.to_path_buf());
    let spelled = root(dir);
    let resolved = dir
        .canonicalize()
        .ok()
        .filter(|resolved| resolved != dir)
        .map(|dir| root(&dir));
    Ok(conn.query_row(
        &format!(
            "SELECT coalesce({},{})",
            checkout_at("?1"),
            checkout_at("?2")
        ),
        rusqlite::params![
            spelled.to_string_lossy(),
            resolved.as_deref().map(Path::to_string_lossy),
            repository.map(RepositoryId::as_str),
        ],
        |row| Ok(row.get::<_, Option<String>>(0)?.map(TaskId::from_raw)),
    )?)
}

/// The Task a Session or a Graph run belongs to, read once as it starts: the
/// Task it names, else the Task whose checkout is its directory's Git
/// worktree on this Machine, else the Task of the Session that started it. A
/// command run inside a checkout is that Task's work whoever ran it.
pub(super) fn starting_task_in(
    conn: &rusqlite::Connection,
    named: Option<&TaskId>,
    cwd: Option<&Path>,
    started_by: Option<&LfSessionId>,
) -> StoreResult<Option<TaskId>> {
    if let Some(named) = named {
        return Ok(Some(named.clone()));
    }
    if let Some(cwd) = cwd {
        if let Some(task) = checkout_owner_in(conn, cwd, None)? {
            return Ok(Some(task));
        }
    }
    match started_by {
        Some(session) => Ok(session_task_in(conn, session.as_str())?.map(TaskId::from_raw)),
        None => Ok(None),
    }
}

pub(super) fn graphs_of_task(
    conn: &rusqlite::Connection,
    task: &TaskId,
) -> StoreResult<Vec<crate::graph_process::GraphExecution>> {
    super::graph_inventory::graphs_in(conn, "g.task_id=?1", &[&task.as_str()])
}

/// Cleanup can outlive the worker that originally held the Graph cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseStage {
    Stopping,
    Held,
}

/// The Task's Graph row: the graph it took up, the step it stands at or its
/// run left, and that run with the cursor its next attempt sets out from: where
/// it began, then the step after the last one it finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedTaskGraphRow {
    pub run_id: loopflow_model::id::RunId,
    pub breakpoint: Option<String>,
    pub graph: String,
    pub step: String,
    pub run: Option<(String, crate::graph_process::TaskCarrier)>,
    /// The Task's auto state, which names who takes part next.
    pub auto: Option<Auto>,
    pub pause: Option<PauseStage>,
}

/// A Task's Graph as another Machine takes it up: the graph it took up, the
/// step it stands at and the cursor its run sets out from again, if it is on
/// one. The run's Process stays behind.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedTaskGraphRecord {
    pub breakpoint: Option<String>,
    pub graph: String,
    pub step: String,
    pub run_start: Option<String>,
}

// The position projection is shared by the single-Work and Machine readers.
pub(super) const SAVED_GRAPH_COLUMNS: &str =
    "p.graph,p.step,p.run_start,p.lf_process_id AS carrier_id,p.run_pid,p.run_os_started_at,p.run_died_at,
     p.checkpoint,p.run_id,CASE WHEN l.paused_at IS NOT NULL THEN l.stopping_sessions IS NOT NULL END AS stopping,
     a.state AS auto_state,a.set_at AS auto_at,a.set_by AS auto_set_by";

pub(super) fn task_graph_row(
    conn: &rusqlite::Connection,
    task: &TaskId,
) -> StoreResult<Option<SavedTaskGraphRow>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT {SAVED_GRAPH_COLUMNS}
         FROM primary_runs p
         LEFT JOIN work_local l ON l.work_id=p.task_id
         LEFT JOIN task_auto a ON a.task_id=p.task_id
         WHERE p.task_id=?1",
    ))?;
    let mut rows = query.query([task.as_str()])?;
    rows.next()?.map(read_saved_graph).transpose()
}

pub(super) fn read_saved_graph(row: &rusqlite::Row<'_>) -> StoreResult<SavedTaskGraphRow> {
    let carrier = row
        .get::<_, Option<LfProcessId>>("carrier_id")?
        .map(|id| -> rusqlite::Result<_> {
            Ok(crate::graph_process::TaskCarrier {
                id,
                pid: row.get("run_pid")?,
                os_started_at: row.get("run_os_started_at")?,
                died_at: row.get("run_died_at")?,
            })
        })
        .transpose()?;
    let auto = row
        .get::<_, Option<String>>("auto_state")?
        .map(|state| -> StoreResult<_> {
            let state = AutoState::parse(&state)?;
            let by: crate::process::Starter =
                serde_json::from_str(&row.get::<_, String>("auto_set_by")?)?;
            Ok(Auto {
                state,
                by,
                at: row.get("auto_at")?,
            })
        })
        .transpose()?;
    Ok(SavedTaskGraphRow {
        run_id: loopflow_model::id::RunId::from_raw(row.get::<_, String>("run_id")?),
        breakpoint: row.get("checkpoint")?,
        graph: row.get("graph")?,
        step: row.get("step")?,
        run: row.get::<_, Option<String>>("run_start")?.zip(carrier),
        auto,
        pause: row.get::<_, Option<bool>>("stopping")?.map(|stopping| {
            if stopping {
                PauseStage::Stopping
            } else {
                PauseStage::Held
            }
        }),
    })
}

/// The captured definition and position a run claims in its start transaction.
#[derive(Debug)]
pub struct TaskGraphClaim<'a> {
    pub graph: &'a str,
    pub step: &'a str,
    pub stopped: Option<&'a LfProcessId>,
    pub arrival: Option<&'a LfProcessId>,
}

/// Put the Task on a run from `cursor`, carried by `by` as it started at
/// `start`, if it still stands where the caller read it: at `step`, with `stopped` the run that last left
/// it, if any.
pub(super) fn start_run_in(
    tx: &rusqlite::Transaction<'_>,
    task: &TaskId,
    from: TaskGraphClaim<'_>,
    cursor: &str,
    (by, start): (&LfProcessId, &ExecutionStart),
) -> StoreResult<bool> {
    let left = tx.execute(
        "UPDATE runs SET continuing_from=CASE
             WHEN ?6 IS NULL THEN (SELECT json_extract(checkpoint,'$.graph_process')
                                   FROM primary_runs WHERE run_id=runs.run_id)
             ELSE continuing_from END,
            run_start=?2,lf_process_id=?3,run_pid=?7,run_os_started_at=?8,
            run_died_at=NULL,updated_at=?4
         WHERE run_id=(SELECT run_id FROM primary_runs WHERE task_id=?1
             AND step=?5 AND lf_process_id IS ?6 AND json_extract(checkpoint,'$.id') IS ?9 AND graph=?10)",
        rusqlite::params![
            task.as_str(),
            cursor,
            by.as_str(),
            crate::rows::now_unix(),
            from.step,
            from.stopped.map(LfProcessId::as_str),
            start.pid,
            start.os_started_at,
            from.arrival.map(LfProcessId::as_str), from.graph
        ],
    )?;
    Ok(left > 0)
}

/// Apply the released interactive-step conversion without minting a new Run.
pub(super) fn rewrite_capture_in(
    tx: &rusqlite::Transaction<'_>,
    task: &TaskId,
    graph: &str,
) -> StoreResult<()> {
    tx.execute(
        "UPDATE runs SET graph=?2 WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL AND graph IS NOT ?2",
        rusqlite::params![task.as_str(), graph],
    )?;
    Ok(())
}

/// How many times a Task's run was carried again after its carrier died, since
/// it last finished a step, and when it last was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskRunRestarts {
    pub count: u32,
    pub at: Option<i64>,
}

fn run_restarts_in(conn: &rusqlite::Connection, task: &TaskId) -> StoreResult<TaskRunRestarts> {
    Ok(conn
        .query_row(
            "SELECT restarts,restarted_at FROM primary_runs WHERE task_id=?1",
            [task.as_str()],
            |row| {
                Ok(TaskRunRestarts {
                    count: row.get(0)?,
                    at: row.get(1)?,
                })
            },
        )
        .optional()?
        .unwrap_or(TaskRunRestarts { count: 0, at: None }))
}

/// Auto, a setting on the Task: whether its Graph runs through breakpoints
/// on the default path, and whether its landing may merge.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AutoState {
    /// `lf work update --auto on` or an `auto: on` configuration turned it on.
    On,
    /// `lf work update --auto off` turned it off; `-b` leaves it off.
    Off,
}

impl AutoState {
    /// The word people type and the store keeps: `on` or `off`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }

    pub(super) fn parse(value: &str) -> StoreResult<Self> {
        match value {
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            other => Err(crate::StoreError::InvalidData(format!(
                "unknown auto state {other:?}"
            ))),
        }
    }
}

/// The Task's auto mark: its state, when it was set and who set it.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct Auto {
    pub state: AutoState,
    pub at: i64,
    pub by: crate::process::Starter,
}

/// Write the Task's mark, replacing or keeping (`on_conflict`) one it holds.
/// Returns how many rows changed.
fn write_auto_in(
    conn: &rusqlite::Connection,
    task: &TaskId,
    mark: &Auto,
    on_conflict: &str,
) -> StoreResult<usize> {
    Ok(conn.execute(
        &format!(
            "INSERT OR {on_conflict} INTO task_auto(task_id,state,set_at,set_by) VALUES(?1,?2,?3,?4)"
        ),
        rusqlite::params![
            task.as_str(),
            mark.state.as_str(),
            mark.at,
            serde_json::to_string(&mark.by)?
        ],
    )?)
}

pub(super) fn auto_in(conn: &rusqlite::Connection, task: &TaskId) -> StoreResult<Option<Auto>> {
    let mut query =
        conn.prepare_cached("SELECT state,set_at,set_by FROM task_auto WHERE task_id=?1")?;
    let Some((state, at, by)) = query
        .query_row([task.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .optional()?
    else {
        return Ok(None);
    };
    Ok(Some(Auto {
        state: AutoState::parse(&state)?,
        at,
        by: serde_json::from_str(&by)?,
    }))
}

pub(super) fn set_task_auto_in(
    conn: &rusqlite::Connection,
    task: &TaskId,
    mark: &Auto,
    unset_only: bool,
) -> StoreResult<Option<Auto>> {
    let before = auto_in(conn, task)?;
    if unset_only && before.is_some() {
        return Ok(before);
    }
    // A second off, even in the same second, revokes the previous review.
    let mut mark = mark.clone();
    if let Some(previous) = &before {
        mark.at = mark.at.max(previous.at.saturating_add(1));
    }
    write_auto_in(conn, task, &mark, "REPLACE")?;
    if before.as_ref().map(|before| before.state) != Some(mark.state) {
        let summary = format!("auto {}: {}", mark.state.as_str(), mark.by);
        super::children::insert_task_event_in(
            conn,
            task,
            &crate::work::task::TaskEventKind::Progress { summary },
        )?;
    }
    Ok(before)
}

/// The run `carrier` started stopped at `step`, or reached `end`: put the
/// Task there. A Task another run or a person moved meanwhile stays put.
/// Returns whether this put the Run at `end`.
fn arrive_in(
    tx: &rusqlite::Transaction<'_>,
    task: &TaskId,
    carrier: &LfProcessId,
    step: &str,
    breakpoint: Option<(&str, &str)>,
) -> StoreResult<bool> {
    let arrived = tx.execute(
        "UPDATE runs SET continuing_from=NULL,step=?2,run_start=NULL,lf_process_id=NULL,run_pid=NULL,run_os_started_at=NULL,
             run_died_at=NULL,
             updated_at=?3,restarts=0,restarted_at=NULL
         WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL AND lf_process_id=?4",
        rusqlite::params![
            task.as_str(),
            step,
            crate::rows::now_unix(),
            carrier.as_str()
        ],
    )? > 0;
    if let Some((record, review)) = breakpoint.filter(|_| arrived) {
        super::runs::park_in(tx, task, record)?;
        tx.execute(
            "UPDATE run_attempts
             SET parked=json_object('name',?2,'position',json_extract(?1,'$.position'))
             WHERE lf_process_id=json_extract(?1,'$.graph_process') AND task_id=?3",
            rusqlite::params![record, step, task.as_str()],
        )?;
        super::steers::save_in(
            tx,
            ("task", task.as_str()),
            &format!("breakpoint:{task}"),
            carrier.as_str(),
            &loopflow_model::durable::Author::Named("Loopflow".into()),
            review,
            crate::steer::SteerDeliveryMode::Immediate,
        )?;
    }
    let ended = arrived && step == END;
    if ended {
        super::runs::complete_work_at_end(tx, task)?;
    }
    Ok(ended)
}

pub(super) fn set_step_in(
    tx: &rusqlite::Transaction<'_>,
    task: &TaskId,
    step: &str,
) -> StoreResult<bool> {
    super::runs::close_stop_in(tx, task)?;
    Ok(tx.execute(
        "UPDATE runs SET continuing_from=NULL,step=?2,run_start=NULL,lf_process_id=NULL,run_pid=NULL,run_os_started_at=NULL,
             run_died_at=NULL,updated_at=?3,restarts=0,restarted_at=NULL
         WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL",
        rusqlite::params![task.as_str(), step, crate::rows::now_unix()],
    )? > 0)
}

const OPEN_GRAPHS: &str =
    "SELECT lf_process_id FROM run_attempts INDEXED BY run_attempts_unended WHERE ended_at IS NULL
             UNION
             SELECT graph_lf_process_id FROM run_steps INDEXED BY run_steps_unended
             WHERE ended_at IS NULL AND lf_process_id IS NOT NULL AND pid IS NOT NULL";

/// Unended Graph runs paired with each selected Task they occupy: the Task a
/// run recorded, or for a run that recorded none, a Task at the same
/// worktree root. A Task can take a checkout a run is already in; that run stays
/// out of the Task's history and still keeps a second run from starting
/// beside it. The few unended runs seed it.
pub(super) fn task_open_graph_pairs(selector: &str) -> String {
    // Drive the join from the bounded set of active attempts.
    format!(
        "SELECT tw.id AS task_id,g.lf_process_id AS graph
         FROM (
             {OPEN_GRAPHS}
         ) active CROSS JOIN run_attempts g ON g.lf_process_id=active.lf_process_id
         JOIN tasks tw ON tw.id IN ({selector}) AND (g.task_id=tw.id OR (g.task_id IS NULL
            AND EXISTS(SELECT 1 FROM workspaces c WHERE c.work_id=tw.id AND c.ended_at IS NULL
                       AND rtrim(g.cwd,'/')=rtrim(c.path,'/'))))"
    )
}

/// What runs in a Task's work, or in a checkout no Task holds: an open
/// Session whose agent started and has not ended, or a Graph run that has
/// not ended. Whether it still runs is asked of the OS by its own pid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenWork {
    Session {
        id: loopflow_model::id::LfSessionId,
        agent: loopflow_model::id::AgentProcessId,
        interactive: bool,
        /// The lf that attached its current agent.
        launcher: Option<LfProcessId>,
        held_terminal: Option<loopflow_model::id::TerminalId>,
    },
    Graph {
        run: Execution,
        steps: Vec<Execution>,
        held_terminal: Option<loopflow_model::id::TerminalId>,
    },
}

impl OpenWork {
    /// What a person names it by: the Session or the Graph run.
    pub fn label(&self) -> String {
        match self {
            Self::Session { id, .. } => format!("Session {id}"),
            Self::Graph { run, .. } => format!("Graph run {}", run.id),
        }
    }

    pub fn held_terminal(&self) -> Option<&loopflow_model::id::TerminalId> {
        match self {
            Self::Session { held_terminal, .. } | Self::Graph { held_terminal, .. } => {
                held_terminal.as_ref()
            }
        }
    }
}

/// Open work whose Session `a` or Graph run `g` matches the scopes, which
/// share their parameters.
fn open_work_in(
    conn: &rusqlite::Connection,
    sessions: &str,
    graphs: &str,
    values: &[&dyn rusqlite::ToSql],
) -> StoreResult<Vec<OpenWork>> {
    let mut work = conn
        .prepare(&format!(
            "SELECT a.id,a.agent_process_id,a.agent_launcher_lf_process_id,a.held_terminal_id,a.interactive
             FROM agent_sessions a INDEXED BY agent_sessions_unended_agent
             WHERE a.agent_process_id IS NOT NULL AND a.agent_ended_at IS NULL
                AND a.agent_started_at IS NOT NULL AND a.completed_at IS NULL AND ({sessions})
             ORDER BY a.created_at,a.id"
        ))?
        .query_map(values, |row| {
            Ok(OpenWork::Session {
                id: row.get(0)?,
                agent: row.get(1)?,
                launcher: row.get(2)?,
                held_terminal: row.get(3)?,
                interactive: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let steps = super::runs::open_steps(conn)?;
    let runs = conn
        .prepare(&format!(
            "SELECT {},g.held_terminal_id,g.run_id FROM run_attempts g
             WHERE g.lf_process_id IN ({OPEN_GRAPHS}) AND ({graphs}) ORDER BY g.rowid",
            super::graph_inventory::run_columns("g")
        ))?
        .query_and_then(values, |row| {
            Ok(OpenWork::Graph {
                steps: steps
                    .get(&loopflow_model::id::RunId::from_raw(
                        row.get::<_, String>(8)?,
                    ))
                    .cloned()
                    .unwrap_or_default(),
                run: super::graph_inventory::read_run(row)?,
                held_terminal: row.get(7)?,
            })
        })?
        .collect::<StoreResult<Vec<_>>>()?;
    work.extend(runs);
    Ok(work)
}

/// One of a Task's Graph processes with its inventory entry.
type MemberGraph = (
    crate::graph_process::GraphExecution,
    crate::execution::GraphProcessInventoryEntry,
);

/// A Task's Sessions and its Graphs. The entries name the Task being read and
/// its Wave, read once for all of them.
fn members(
    tx: &rusqlite::Connection,
    task: &TaskId,
) -> StoreResult<(Vec<TaskSession>, Vec<MemberGraph>)> {
    let sessions = tx
        .prepare(&format!(
            "SELECT s.id,s.title,s.interactive,{},s.completed_at
            FROM agent_sessions s WHERE {} ORDER BY s.created_at,s.id",
            super::sessions::SESSION_GRAPH,
            session_in_task("s", "?1")
        ))?
        .query_and_then([task.as_str()], |row| {
            Ok(TaskSession {
                id: row.get(0)?,
                title: row.get(1)?,
                interactive: row.get(2)?,
                graph_lf_process_id: row.get(3)?,
                completed_at: row.get(4)?,
            })
        })?
        .collect::<StoreResult<Vec<_>>>()?;
    Ok((sessions, member_graphs(tx, task)?))
}

/// A Task's Graphs with their inventory entries.
fn member_graphs(tx: &rusqlite::Connection, task: &TaskId) -> StoreResult<Vec<MemberGraph>> {
    let graphs = graphs_of_task(tx, task)?;
    let wave = if graphs.is_empty() {
        None
    } else {
        super::durable::task_wave_in(tx, task)?
    };
    Ok(graphs
        .into_iter()
        .map(|graph| {
            let entry = super::graph_inventory::entry_of(&graph, wave.clone());
            (graph, entry)
        })
        .collect())
}

pub(super) fn place_moved_graph_in(
    tx: &rusqlite::Transaction<'_>,
    task: &TaskId,
    record: &SavedTaskGraphRecord,
    by: Option<&LfProcessId>,
) -> StoreResult<()> {
    super::runs::admit_in(tx, task, &record.graph, &record.step, true)?;
    if let Some(cursor) = &record.run_start {
        let carrier = by.cloned().unwrap_or_else(LfProcessId::new);
        tx.execute(
            "UPDATE runs SET run_start=?2,lf_process_id=?3
             WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL",
            rusqlite::params![task.as_str(), cursor, carrier],
        )?;
        // `run_carrier_start_from_process` copies the live receiving process's
        // PID if `carrier` is an open row in `processes`. Clear it atomically
        // so the arrived Run stays stopped until continuation runs once and
        // `run_recovery` never races `relay_task`.
        tx.execute(
            "UPDATE runs SET run_pid=NULL,run_os_started_at=NULL,run_died_at=NULL
             WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL
               AND (run_pid IS NOT NULL OR run_os_started_at IS NOT NULL OR run_died_at IS NOT NULL)",
            [task.as_str()],
        )?;
    }
    if let Some(payload) = &record.breakpoint {
        super::runs::park_in(tx, task, payload)?;
    }
    Ok(())
}

pub(super) fn place_moved_auto_in(
    conn: &rusqlite::Connection,
    task: &TaskId,
    mark: Option<&Auto>,
) -> StoreResult<()> {
    match mark {
        Some(mark) => write_auto_in(conn, task, mark, "REPLACE")?,
        None => conn.execute("DELETE FROM task_auto WHERE task_id=?1", [task.as_str()])?,
    };
    Ok(())
}

impl SqliteStore {
    /// The Task whose checkout is the Git worktree holding `dir` on this
    /// Machine; two Tasks recorded on one root resolve to the lower id. Work
    /// in a worktree nested inside a Task's checkout is no Task's until a Task
    /// adopts that worktree as its own checkout.
    pub fn task_checkout_owner(&self, dir: &Path) -> StoreResult<Option<TaskId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        checkout_owner_in(&conn, dir, None)
    }

    /// Held terminals of unfinished member Sessions, without loading
    /// retained history.
    pub fn task_session_terminals(
        &self,
        task: &TaskId,
    ) -> StoreResult<Vec<loopflow_model::id::TerminalId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(&format!(
            "SELECT DISTINCT s.held_terminal_id FROM agent_sessions s
             WHERE {} AND s.completed_at IS NULL AND s.held_terminal_id IS NOT NULL",
            session_in_task("s", "?1")
        ))?;
        let terminals = query
            .query_map([task.as_str()], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(terminals)
    }

    pub fn task_ids_in_work(
        &self,
        work: &loopflow_model::id::WorkId,
    ) -> StoreResult<std::collections::HashSet<TaskId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let subtree = crate::work::ancestry::subtree("?1");
        let mut query = conn.prepare_cached(&format!("{subtree} SELECT id FROM subtree"))?;
        let rows = query.query_map([work], |row| row.get::<_, String>(0).map(TaskId::from_raw))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn task_ids_in_wave(
        &self,
        wave: &loopflow_model::id::WaveId,
    ) -> StoreResult<std::collections::HashSet<TaskId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let subtree = crate::work::ancestry::wave_work_subtree("?1");
        let mut statement =
            conn.prepare_cached(&format!("SELECT id FROM ({subtree}) WHERE is_task"))?;
        let rows = statement.query_map([wave], |row| row.get::<_, String>(0))?;
        rows.map(|id| {
            TaskId::parse(&id?).map_err(|error| crate::StoreError::InvalidData(error.to_string()))
        })
        .collect()
    }

    pub fn session_task(&self, session: &str) -> StoreResult<Option<TaskId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        session_task_in(&conn, session)?
            .map(|id| TaskId::parse(&id))
            .transpose()
            .map_err(|error| crate::StoreError::InvalidData(error.to_string()))
    }

    /// The Tasks `session` conducts, each with `done` or `abandoned` once it
    /// closed. A few rows by index: a hook reads this at every boundary.
    pub fn session_conducted_tasks(
        &self,
        session: &str,
    ) -> StoreResult<Vec<(TaskId, Option<String>)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conducted_tasks_in(&conn, "s.id=?1", [session])
    }

    /// Children whose conductor is dormant. The Work of a Task primary must
    /// still be attended (open, not on auto) here. A named Work primary owns its own lifetime.
    pub fn dormant_conducted_tasks(&self) -> StoreResult<Vec<(TaskId, Option<String>)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conducted_tasks_in(
            &conn,
            &format!(
                "{DORMANT_SESSION} AND (s.primary_scope='wave' OR EXISTS(
                    SELECT 1 FROM task_primary_sessions p
                    WHERE p.task_id=s.task_id AND p.session_id=s.id AND {attended}))",
                attended = super::work_local::work_wakes_itself_sql("p.task_id"),
            ),
            [],
        )
    }

    /// Both named Work and a Task can conduct a child. The Task projection's
    /// parent omits named Work, so read the recorded parent here.
    pub fn task_has_conductor(&self, task: &TaskId) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn
            .prepare_cached("SELECT 1 FROM tasks WHERE id=?1 AND parent_task_id<>repository_id")?;
        Ok(query.exists([task.as_str()])?)
    }

    /// The Task's overview and, for each of its Graphs in the same order, what
    /// `graph.run.get` says of it.
    pub fn task_overview_records(
        &self,
        task: &TaskId,
    ) -> StoreResult<(TaskWorkRecords, Vec<crate::execution::GraphProcessDetail>)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let (sessions, graphs) = members(&tx, task)?;
        let graph = task_graph_row(&tx, task)?;
        tx.commit()?;
        drop(conn);
        let details = graphs
            .iter()
            .map(|(graph, entry)| graph.detail(entry.clone()))
            .collect();
        Ok((
            TaskWorkRecords {
                sessions,
                graph_processes: graphs.into_iter().map(|(_, entry)| entry).collect(),
                graph,
            },
            details,
        ))
    }

    /// The Task's Graph position and executions in one snapshot for Task updates.
    pub fn task_progress_records(
        &self,
        task: &TaskId,
    ) -> StoreResult<(
        Option<SavedTaskGraphRow>,
        Vec<crate::graph_process::GraphExecution>,
    )> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let graphs = graphs_of_task(&tx, task)?;
        let graph = task_graph_row(&tx, task)?;
        tx.commit()?;
        Ok((graph, graphs))
    }

    /// Read the Task's Sessions, Graph runs and Graph in one SQLite snapshot,
    /// including closed history.
    pub fn task_work_records(&self, task: &TaskId) -> StoreResult<TaskWorkRecords> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let (sessions, graphs) = members(&tx, task)?;
        let graphs = graphs.into_iter().map(|(_, entry)| entry).collect();
        let graph = task_graph_row(&tx, task)?;
        tx.commit()?;
        drop(conn);
        Ok(TaskWorkRecords {
            sessions,
            graph_processes: graphs,
            graph,
        })
    }

    /// What runs in the Task's work, for execution gates; no history.
    pub fn task_open_work(&self, task: &TaskId) -> StoreResult<Vec<OpenWork>> {
        self.task_and_checkout_open_work(Some(task), None)
    }

    /// Checkout writers must also respect processes working here under another scope.
    pub fn task_and_checkout_open_work(
        &self,
        task: Option<&TaskId>,
        checkout: Option<&Path>,
    ) -> StoreResult<Vec<OpenWork>> {
        let mut connection = self.conn.lock().expect("store mutex poisoned");
        let conn = connection.savepoint()?;
        let within = |alias: &str| format!("instr({alias}.cwd || '/', ?2 || '/') = 1");
        open_work_in(
            &conn,
            &format!("({}) OR {}", session_in_task("a", "?1"), within("a")),
            &format!(
                "g.lf_process_id IN (SELECT graph FROM ({})) OR {}",
                task_open_graph_pairs("?1"),
                within("g")
            ),
            &[
                &task.map(TaskId::as_str),
                &checkout.map(Path::to_string_lossy),
            ],
        )
    }

    /// The Task's Graph as captured, for running it.
    pub fn task_graph_row(&self, task: &TaskId) -> StoreResult<Option<SavedTaskGraphRow>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        task_graph_row(&conn, task)
    }

    /// The Task's Graph as it moves to another Machine.
    pub fn task_graph_record(&self, task: &TaskId) -> StoreResult<Option<SavedTaskGraphRecord>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let Some((graph, step, run_start, breakpoint)) = conn
            .query_row(
                "SELECT graph,step,run_start,checkpoint FROM primary_runs WHERE task_id=?1",
                [task.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get(3)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        Ok(Some(SavedTaskGraphRecord {
            breakpoint,
            graph,
            step,
            run_start,
        }))
    }

    /// Take up a Graph that moved here. A Task on a run stays on it, carried
    /// by `by`, or a freshly minted arrival carrier ID if none is active: it
    /// leaves `run_pid` and `run_died_at` unset so recovery never races
    /// continuation and the next `lf task run` continues where it stopped.
    #[cfg(any(test, feature = "test-support"))]
    pub fn place_moved_task_graph(
        &self,
        task: &TaskId,
        record: &SavedTaskGraphRecord,
        by: Option<&LfProcessId>,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        place_moved_graph_in(&tx, task, record, by)?;
        tx.commit()?;
        Ok(())
    }

    /// A Task that moved here holds the auto mark it left with, or none.
    #[cfg(any(test, feature = "test-support"))]
    pub fn place_moved_task_auto(&self, task: &TaskId, mark: Option<&Auto>) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        place_moved_auto_in(&conn, task, mark)
    }

    /// Take up `graph` for the Task as it is defined now, at `start`. It
    /// replaces the Task's earlier Graph.
    #[cfg(any(test, feature = "test-support"))]
    pub fn take_up_task_graph(&self, task: &TaskId, graph: &str) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        super::runs::admit_in(&tx, task, graph, START, true)?;
        tx.commit()?;
        Ok(())
    }

    /// Put the Task on a run from `cursor`, carried by `by`. Returns false,
    /// writing nothing, when the Task no longer stands where `row` read it, so
    /// two runs cannot both set out.
    #[cfg(any(test, feature = "test-support"))]
    pub fn start_task_graph_run(
        &self,
        task: &TaskId,
        from: TaskGraphClaim<'_>,
        (cursor, converted): (&str, Option<&str>),
        carrier: (&LfProcessId, &ExecutionStart),
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let started = start_run_in(&tx, task, from, cursor, carrier)?;
        if started {
            super::task_pause::clear_in(&tx, task)?;
        }
        if let Some(graph) = converted.filter(|_| started) {
            rewrite_capture_in(&tx, task, graph)?;
        }
        tx.commit()?;
        Ok(started)
    }

    /// The run `carrier` carries finished a step: its next attempt, or the
    /// next `lf task run`, sets out from `cursor`, and a later death of its
    /// carrier is carried again at once. A run that no longer carries the
    /// Task writes nothing.
    pub fn advance_task_graph_run(
        &self,
        task: &TaskId,
        carrier: &LfProcessId,
        cursor: &str,
    ) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE runs SET run_start=?3,updated_at=?4,restarts=0,restarted_at=NULL
             WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL AND lf_process_id=?2 AND run_start IS NOT ?3",
            rusqlite::params![
                task.as_str(),
                carrier.as_str(),
                cursor,
                crate::rows::now_unix()
            ],
        )?;
        Ok(())
    }

    /// The run `carrier` carries stopped at `step` (or reached `end`): put the
    /// Task there. Returns whether the Run reached `end`.
    pub fn arrive_task_graph(
        &self,
        task: &TaskId,
        carrier: &LfProcessId,
        step: &str,
        breakpoint: Option<(&str, &str)>,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let ended = arrive_in(&tx, task, carrier, step, breakpoint)?;
        tx.commit()?;
        Ok(ended)
    }

    /// Finish from the saved stop after an explicit run finds no work left.
    /// A held Task at `end` can settle its completion on this request.
    pub fn end_task_graph(
        &self,
        task: &TaskId,
        stopped: Option<&LfProcessId>,
        arrival: Option<&LfProcessId>,
    ) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let released = super::task_pause::clear_in(&tx, task)?;
        let ended = if let Some(carrier) = stopped {
            arrive_in(&tx, task, carrier, END, None)?
        } else {
            let ended = tx.execute(
                "UPDATE runs SET step=?2,updated_at=?3
                 WHERE run_id=(SELECT run_id FROM primary_runs
                     WHERE task_id=?1 AND (step!=?2 OR ?5) AND lf_process_id IS NULL
                     AND json_extract(checkpoint,'$.id') IS ?4)",
                rusqlite::params![
                    task.as_str(),
                    END,
                    crate::rows::now_unix(),
                    arrival.map(LfProcessId::as_str),
                    released
                ],
            )? > 0;
            if ended {
                super::runs::close_stop_in(&tx, task)?;
                super::runs::complete_work_at_end(&tx, task)?;
            }
            ended
        };
        if ended {
            tx.commit()?;
        }
        Ok(ended)
    }

    /// Put the Task at `step` without running anything. Returns false when the
    /// Task has no Graph.
    pub fn set_task_graph_step(&self, task: &TaskId, step: &str) -> StoreResult<bool> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let set = set_step_in(&tx, task, step)?;
        if set {
            super::task_pause::clear_in(&tx, task)?;
        }
        tx.commit()?;
        Ok(set)
    }

    /// Set the Task's auto mark, noting it in the Task's history. With
    /// `unset_only`, a standing mark stays and nothing is written. Returns the
    /// mark it had.
    pub fn set_task_auto(
        &self,
        task: &TaskId,
        mark: &Auto,
        unset_only: bool,
    ) -> StoreResult<Option<Auto>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let before = set_task_auto_in(&tx, task, mark, unset_only)?;
        tx.commit()?;
        Ok(before)
    }

    /// The Task's auto mark, if anyone set one.
    pub fn task_auto(&self, task: &TaskId) -> StoreResult<Option<Auto>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        auto_in(&conn, task)
    }

    /// Tasks checked out here whose run's carrier has not cleared its OS
    /// process, or was found dead.
    pub fn local_task_runs(&self) -> StoreResult<Vec<TaskId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT task_id FROM primary_runs WHERE (run_pid IS NOT NULL OR run_died_at IS NOT NULL)
             AND NOT EXISTS(SELECT 1 FROM work_local p WHERE p.work_id=primary_runs.task_id AND p.paused_at IS NOT NULL)
             AND task_id IN (SELECT work_id FROM workspaces WHERE ended_at IS NULL AND work_id IS NOT NULL)",
        )?;
        let rows = query.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|id| {
            TaskId::parse(&id?).map_err(|error| crate::StoreError::InvalidData(error.to_string()))
        })
        .collect()
    }

    /// How many times the Task's run was carried again since it last finished
    /// a step, and when it last was.
    pub fn task_run_restarts(&self, task: &TaskId) -> StoreResult<TaskRunRestarts> {
        run_restarts_in(&self.conn.lock().expect("store mutex poisoned"), task)
    }

    /// Count one more start of the Task's run, if it still stands where the
    /// caller read it, carried by the `carrier` that died. Returns false,
    /// writing nothing, when the carrier recorded its own exit or another
    /// start came first.
    pub fn count_task_run_restart(
        &self,
        task: &TaskId,
        carrier: &LfProcessId,
        seen: u32,
    ) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.execute(
            "UPDATE runs SET restarts=restarts+1,restarted_at=?4
             WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL AND lf_process_id=?2 AND restarts=?3
               AND (run_pid IS NOT NULL OR run_died_at IS NOT NULL)",
            rusqlite::params![
                task.as_str(),
                carrier.as_str(),
                seen,
                crate::rows::now_unix()
            ],
        )? > 0)
    }

    /// Each of `tasks`' most recently launched Graph, read for all of them at once.
    pub fn latest_task_graphs(
        &self,
        tasks: &[&TaskId],
    ) -> StoreResult<HashMap<TaskId, crate::graph_process::GraphExecution>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        let ids = super::children::ids_json(tasks.iter().map(|task| task.as_str()));
        // The task_id index ends in rowid, so each Task needs only its last entry.
        let graphs = super::graph_inventory::graphs_in(
            &snapshot,
            "g.rowid IN (SELECT (SELECT last.rowid FROM run_attempts last
                WHERE last.task_id=task.value ORDER BY last.rowid DESC LIMIT 1)
                FROM json_each(?1) task)",
            &[&ids],
        )?;
        Ok(graphs
            .into_iter()
            .map(|graph| {
                let task = graph.task_id.clone().expect("selected by Task id");
                (task, graph)
            })
            .collect())
    }

    pub fn latest_task_graph(
        &self,
        task: &TaskId,
    ) -> StoreResult<Option<crate::graph_process::GraphExecution>> {
        Ok(self.latest_task_graphs(&[task])?.remove(task))
    }

    /// Only attempts that may still own processes, including standalone
    /// Graphs launched inside the checkout.
    pub fn open_task_graphs(
        &self,
        task: &TaskId,
    ) -> StoreResult<Vec<crate::graph_process::GraphExecution>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let snapshot = conn.savepoint()?;
        super::graph_inventory::graphs_in(
            &snapshot,
            &format!(
                "g.lf_process_id IN (SELECT graph FROM ({}))",
                task_open_graph_pairs("?1")
            ),
            &[&task.as_str()],
        )
    }

    /// Every Graph among the Task's work, oldest first.
    pub fn task_graphs(
        &self,
        task: &TaskId,
    ) -> StoreResult<Vec<crate::graph_process::GraphExecution>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        graphs_of_task(&conn, task)
    }
}

#[cfg(test)]
mod tests {

    use rusqlite::params;

    use loopflow_model::durable::{ProjectId, TaskId};
    use loopflow_model::id::{LfProcessId, LfSessionId, TraceId, WaveId};

    use super::OpenWork;

    #[test]
    fn work_keeps_its_task_when_its_repository_moves_and_its_path_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let base = dir.path().canonicalize().unwrap();
        let repository = crate::test_fixture::repository(&store, base.to_str().unwrap());
        let task = |title: &str| {
            store
                .create_task(&crate::work::task::NewTask {
                    parent_task_id: None,
                    id: TaskId::new(),
                    repository_id: repository.clone(),
                    project_id: None,
                    title: title.into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap()
                .id
        };
        let (first, second) = (task("First"), task("Second"));
        let root = base.join("task");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(root.join(".git"), "gitdir: /repo/.git/worktrees/task").unwrap();
        let (root, src) = (root.to_str().unwrap(), src.to_str().unwrap());
        let checkout = |task: &TaskId| {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
                    [task.as_str(), root],
                )
                .unwrap();
        };
        // Neither names a Task: each belongs to the checkout it starts in.
        let conversation = |cwd: &str| {
            let mut session = crate::test_fixture::unpublished_conversation(None, None, 1);
            session.work_source = None;
            session.interactive = true;
            session.cwd = cwd.into();
            store.create_session_prepared(session, None).unwrap().id
        };
        let graph = crate::graph::CompiledGraph {
            name: "proof".into(),
            steps: vec![],
        };
        let run = |cwd: &str, started_by: Option<&LfSessionId>| {
            let id = LfProcessId::new();
            let mut start = crate::graph_process::ExecutionStart::reserved(1);
            start.caller_session = started_by.cloned();
            store
                .record_graph(&id, &graph, None, &start, None, Some(cwd), None, None)
                .unwrap();
            id
        };
        checkout(&first);
        let first_conversation = conversation(src);
        let first_run = run(src, None);
        // A run the conversation starts elsewhere is its Task's work too,
        // and still is once the conversation is the Task's primary.
        let elsewhere = run("/tmp", Some(&first_conversation));
        store
            .choose_task_primary(&first, first_conversation.as_str())
            .unwrap();
        let from_primary = run("/tmp", Some(&first_conversation));
        // The repository moves, and another Task's clone takes the old path.
        store.relocate_repository(&repository, "/moved").unwrap();
        checkout(&second);
        let second_conversation = conversation(root);
        // The checkout holding a run outranks the Session that started it.
        let second_run = run(root, Some(&first_conversation));
        let work = |task: &TaskId| {
            let records = store.task_work_records(task).unwrap();
            let sessions: Vec<_> = records.sessions.into_iter().map(|s| s.id).collect();
            let runs: Vec<_> = store
                .task_graphs(task)
                .unwrap()
                .iter()
                .map(|graph| graph.id().clone())
                .collect();
            assert_eq!(records.graph_processes.len(), runs.len());
            (sessions, runs)
        };
        assert_eq!(
            work(&first),
            (
                vec![first_conversation],
                vec![first_run, elsewhere, from_primary]
            )
        );
        assert_eq!(
            work(&second),
            (vec![second_conversation], vec![second_run.clone()])
        );
        let open: Vec<_> = store
            .task_open_work(&second)
            .unwrap()
            .iter()
            .map(OpenWork::label)
            .collect();
        assert_eq!(open, [format!("Graph run {second_run}")]);
    }

    #[test]
    fn a_directory_belongs_to_the_task_whose_checkout_is_its_git_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let repository = crate::test_fixture::repository(&store, "/repo");
        let base = dir.path().canonicalize().unwrap();
        let worktree = |path: &str| {
            let path = base.join(path);
            std::fs::create_dir_all(path.join("src")).unwrap();
            std::fs::write(path.join(".git"), "gitdir: /repo/.git/worktrees/x").unwrap();
            path
        };
        let task = |worktree: &std::path::Path| {
            let id = store
                .create_task(&crate::work::task::NewTask {
                    parent_task_id: None,
                    id: TaskId::new(),
                    repository_id: repository.clone(),
                    project_id: None,
                    title: worktree.display().to_string(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap()
                .id;
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
                    [id.as_str(), worktree.to_str().unwrap()],
                )
                .unwrap();
            id
        };
        let outer_root = worktree("outer");
        let outer = task(&outer_root);
        let nested = task(&worktree("outer/nested"));
        // A worktree a harness nests inside the checkout belongs to no Task.
        let claude = worktree("outer/.claude/worktrees/agent");
        let shared = worktree("shared");
        let (one, two) = (task(&shared), task(&shared.join("")));
        let lower = if one.as_str() < two.as_str() {
            one
        } else {
            two
        };
        let owner = |path: &std::path::Path| store.task_checkout_owner(path).unwrap();

        assert_eq!(owner(&outer_root), Some(outer.clone()));
        assert_eq!(owner(&outer_root.join("src")), Some(outer.clone()));
        assert_eq!(owner(&outer_root.join("nested/src")), Some(nested));
        assert_eq!(owner(&claude), None);
        assert_eq!(owner(&claude.join("src")), None);
        assert_eq!(owner(&shared), Some(lower.clone()));
        assert_eq!(owner(&base), None);
        // A directory named through a symlink is in the checkout it resolves to.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&outer_root, &link).unwrap();
        assert_eq!(owner(&link.join("src")), Some(outer.clone()));

        // A Session and a Graph run started in the nested worktree get no
        // Task; started in a subdirectory of a checkout, they get its Task.
        let shared_src = shared.join("src");
        let session = |cwd: &std::path::Path| {
            let mut session = crate::test_fixture::unpublished_conversation(None, None, 1);
            session.work_source = None;
            session.cwd = cwd.into();
            store
                .create_session_prepared(session, None)
                .unwrap()
                .task_id
        };
        assert_eq!(session(&claude.join("src")), None);
        assert_eq!(session(&shared_src), Some(lower.clone()));
        let graph = crate::graph::CompiledGraph {
            name: "proof".into(),
            steps: vec![],
        };
        let run = |cwd: &std::path::Path| {
            let id = LfProcessId::new();
            store
                .record_graph(
                    &id,
                    &graph,
                    None,
                    &crate::graph_process::ExecutionStart::reserved(1),
                    None,
                    Some(cwd.to_str().unwrap()),
                    None,
                    None,
                )
                .unwrap();
            store
                .graph_process(id.as_str())
                .unwrap()
                .unwrap()
                .1
                .summary
                .task_id
        };
        assert_eq!(run(&claude), None);
        assert_eq!(run(&shared_src), Some(lower.clone()));

        assert_eq!(
            store.task_state(&outer).unwrap(),
            crate::execution::TaskState::Idle
        );
        assert!(store
            .graph_execution_facts([], &[&outer])
            .unwrap()
            .open_graphs
            .is_empty());
        assert!(store.task_open_work(&outer).unwrap().is_empty());

        // A directory that is gone is its own root.
        assert_eq!(owner(&base.join("gone")), None);
        std::fs::remove_dir_all(&outer_root).unwrap();
        assert_eq!(owner(&outer_root), Some(outer));
        assert_eq!(owner(&outer_root.join("src")), None);
    }

    #[test]
    fn upgrade_gives_graph_runs_that_named_no_task_theirs() {
        use crate::migration_runner::{apply_before_migration, migration_section_sql};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "task_facts_once",
        );
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_1','/repo',1);
             INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES
                ('task_1','repo_1','FIX-1',1),('task_2','repo_1','FIX-2',1);
             INSERT INTO task_checkouts(task_id,worktree) VALUES('task_1','/repo/1');
             INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,cwd,task_id)
             VALUES('caller','Caller','human',1,0,'/elsewhere','task_2');
             INSERT INTO task_primary_sessions(task_id,session_id) VALUES('task_2','caller');
             INSERT INTO graph_processes(lf_process_id,graph,compiled,task_id,started_at,cwd,caller_session_id) VALUES
                ('inside','code','{}',NULL,1,'/repo/1/src','caller'),
                ('called','code','{}',NULL,1,'/tmp','caller'),
                ('named','code','{}','task_2',1,'/repo/1',NULL),
                ('nowhere','code','{}',NULL,1,'/tmp',NULL);",
        )
        .unwrap();
        conn.execute_batch(&migration_section_sql("task_facts_once"))
            .unwrap();
        let runs: Vec<(String, Option<String>)> = conn
            .prepare("SELECT lf_process_id,task_id FROM graph_processes ORDER BY lf_process_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            runs,
            [
                ("called".into(), Some("task_2".into())),
                ("inside".into(), Some("task_1".into())),
                ("named".into(), Some("task_2".into())),
                ("nowhere".into(), None),
            ]
        );
        // A run's Task is fixed again once the upgrade has recorded it.
        assert!(conn
            .execute(
                "UPDATE graph_processes SET task_id='task_1' WHERE lf_process_id='nowhere'",
                [],
            )
            .is_err());
    }

    #[test]
    fn upgrade_records_the_task_each_session_belonged_to_by_path() {
        use crate::migration_runner::{apply_before_migration, apply_pending_migrations};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "session_list_indexes",
        );
        crate::history::attach_empty(&conn);
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_11111111111111111111111111111111','/repo',1);
             WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1000)
             INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,worktree,checkout_machine_id,created_at)
             SELECT printf('task_%032x',i),'repo_11111111111111111111111111111111','FIX-'||i,'Task','/repo/'||i,
                (SELECT id FROM machines WHERE is_local=1),1 FROM n;
             INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,cwd,task_id)
             VALUES('bound','Bound','human',1,0,'/repo/999','task_00000000000000000000000000000001');
             INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,cwd,task_id,work_source)
             VALUES('inherited','Inherited','human',1,0,'/tmp','task_00000000000000000000000000000002','inherited');
             INSERT INTO agent_sessions(id,title,title_source,created_at,input_published,cwd) VALUES
                ('helper','Helper','human',1,0,'/repo/99/sub'),
                ('nested','Nested','human',1,0,'/repo/1/x'),
                ('outside','Outside','human',1,0,'/tmp'),
                ('primary','Primary','human',1,0,'/elsewhere');
             UPDATE tasks SET primary_session_id='primary' WHERE worktree='/repo/5';",
        )
        .unwrap();
        // The upgrade moves the released checkouts into `task_checkouts` and the
        // primary Session's mark onto its row, then records each
        // Session's Task.
        apply_pending_migrations(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
        );
        let sessions: Vec<(String, Option<String>, Option<String>)> = conn
            .prepare("SELECT id,task_id,work_source FROM agent_sessions ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let task = |i: u32| Some(format!("task_{i:032x}"));
        let checkout = Some("checkout".to_owned());
        assert_eq!(
            sessions,
            [
                ("bound".into(), task(1), None),
                ("helper".into(), task(99), checkout.clone()),
                // A Task declared through the starting Session is declared.
                ("inherited".into(), task(2), Some("declared".into())),
                ("nested".into(), task(1), checkout),
                ("outside".into(), None, None),
                ("primary".into(), task(5), None),
            ]
        );
        assert_eq!(
            conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }

    #[test]
    fn an_auto_off_stands_until_auto_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let store = crate::test_fixture::open(&path).unwrap();
        let task = store
            .create_task(&crate::work::task::NewTask {
                parent_task_id: None,
                id: TaskId::new(),
                repository_id: crate::test_fixture::repository(&store, "/auto"),
                project_id: None,
                title: "Auto".into(),
                description: String::new(),
                due_date: None,
            })
            .unwrap();
        let mark = |state, at| super::Auto {
            state,
            at,
            by: crate::process::Starter::Person {
                name: Some("Casey".into()),
            },
        };
        let on = mark(super::AutoState::On, 10);
        let stopped = mark(super::AutoState::Off, 20);
        // The Task holds its mark before it takes up a Graph.
        assert_eq!(store.set_task_auto(&task.id, &on, false).unwrap(), None);
        assert_eq!(
            store.set_task_auto(&task.id, &stopped, false).unwrap(),
            Some(on)
        );
        // A configured default keeps a stop; taking up a graph, then another, keeps it too.
        assert_eq!(
            store
                .set_task_auto(&task.id, &mark(super::AutoState::On, 30), true)
                .unwrap(),
            Some(stopped.clone())
        );
        for graph in ["code", "feature"] {
            store
                .take_up_task_graph(&task.id, &format!(r#"{{"name":"{graph}","steps":[]}}"#))
                .unwrap();
        }
        drop(store);
        let store = crate::test_fixture::open(&path).unwrap();
        assert_eq!(store.task_auto(&task.id).unwrap(), Some(stopped.clone()));
        store.set_task_auto(&task.id, &stopped, false).unwrap();
        assert!(store.task_auto(&task.id).unwrap().unwrap().at > stopped.at);
        // `lf work update --auto on` lifts it.
        store
            .set_task_auto(&task.id, &mark(super::AutoState::On, 40), false)
            .unwrap();
        assert_eq!(
            store.task_auto(&task.id).unwrap(),
            Some(mark(super::AutoState::On, 40))
        );
    }

    #[test]
    fn end_request_is_atomic_and_survives_reopening_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let store = crate::test_fixture::open(&path).unwrap();
        let task = TaskId::new();
        let wave = WaveId::new();
        let project = ProjectId::new();
        {
            let mut conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO waves(id,name,repo,created_at) VALUES(?1,'proof','/repo',1)",
                [&wave],
            )
            .unwrap();
            conn.execute("INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES(?1,?2,'project',1)",params![project.as_str(),wave]).unwrap();
            conn.execute("INSERT INTO repository_plans(id,repo,selected) SELECT 'repo_'||lower(hex(randomblob(16))),w.repo,1 FROM waves w WHERE NOT EXISTS(SELECT 1 FROM repository_plans r WHERE r.repo=w.repo AND r.selected=1) GROUP BY w.repo", []).unwrap();
            conn.execute("INSERT INTO tasks(repository_id,id,project_id,external_issue_id,issue_identifier,created_at,updated_at,issue_title,issue_description,pm_snapshot_synced_at) VALUES((SELECT r.id FROM projects p JOIN waves w ON w.id=p.wave_id JOIN repository_plans r ON r.repo=w.repo AND r.selected=1 WHERE p.id=?1),?2,?1,'issue','PROOF-1',1,1,'Findings','Accepted findings',1)",params![project.as_str(),task.as_str()]).unwrap();
            let carrier = LfProcessId::new();
            conn.execute(
                "INSERT INTO processes(id,trace_id,cwd,started_at) VALUES(?1,?2,'/repo',1)",
                params![carrier, TraceId::new()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO runs(task_id,graph,step,run_start,lf_process_id,updated_at) VALUES(?1,'{\"name\":\"findings\",\"steps\":[]}','start','{\"index\":0}',?2,1)",
                params![task.as_str(), carrier],
            )
            .unwrap();
            conn.execute_batch("CREATE TRIGGER refuse_request BEFORE INSERT ON task_events WHEN json_extract(NEW.kind_json,'$.kind')='completion_requested' BEGIN SELECT RAISE(ABORT,'unavailable'); END").unwrap();
            let at_end = |conn: &rusqlite::Connection| -> bool {
                conn.query_row(
                    "SELECT step='end' FROM primary_runs WHERE task_id=?1",
                    [task.as_str()],
                    |row| row.get(0),
                )
                .unwrap()
            };
            {
                let tx = conn.transaction().unwrap();
                assert!(super::arrive_in(&tx, &task, &carrier, super::END, None).is_err());
            }
            assert!(!at_end(&conn));
            conn.execute_batch("DROP TRIGGER refuse_request").unwrap();
            let tx = conn.transaction().unwrap();
            assert!(super::arrive_in(&tx, &task, &carrier, super::END, None).unwrap());
            tx.commit().unwrap();
        }
        let (request, _) = store.task_completion_pending(&task).unwrap().unwrap();
        store
            .fail_task_completion(&task, request, "provider unavailable")
            .unwrap();
        let graph = store.task_graph_row(&task).unwrap().map(|row| row.graph);
        drop(store);
        let store = crate::test_fixture::open(&path).unwrap();
        assert_eq!(
            store.task_completion_pending(&task).unwrap(),
            Some((request, "provider unavailable".into()))
        );
        let retained = store.task(&task).unwrap().unwrap();
        assert!(matches!(
            store.complete_task(&retained, request).unwrap(),
            super::super::children::CompletionSettlement::Settled
        ));
        assert!(matches!(
            store.complete_task(&retained, request).unwrap(),
            super::super::children::CompletionSettlement::Settled
        ));
        assert!(store.task_completion_pending(&task).unwrap().is_none());
        assert_eq!(
            store.task_graph_row(&task).unwrap().map(|row| row.graph),
            graph
        );
        assert!(store.task(&task).unwrap().unwrap().completed_at.is_some());
        let conn = store.conn.lock().unwrap();
        let completed: i64 = conn.query_row("SELECT count(*) FROM task_events WHERE task_id=?1 AND json_extract(kind_json,'$.kind')='completed'",[task.as_str()],|row| row.get(0)).unwrap();
        assert_eq!(completed, 1);
        drop(conn);
        store.reopen_task(&task, Some("Continue findings")).unwrap();
        assert!(matches!(
            store.complete_task(&retained, request).unwrap(),
            super::super::children::CompletionSettlement::Superseded
        ));
        assert!(store.task_completion_pending(&task).unwrap().is_none());
        assert_eq!(
            store.task_graph_row(&task).unwrap().map(|row| row.graph),
            graph
        );
        assert!(store.task(&task).unwrap().unwrap().completed_at.is_none());
    }

    #[test]
    fn every_task_latest_graph_matches_its_own_graphs() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
        let wave = WaveId::new();
        let project = ProjectId::new();
        let (task, sibling, idle) = (TaskId::new(), TaskId::new(), TaskId::new());
        let mut graphs = Vec::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO waves(id,name,repo,created_at) VALUES(?1,'proof','/repo',1)",
                [&wave],
            )
            .unwrap();
            conn.execute("INSERT INTO projects(id,wave_id,external_project_id,created_at) VALUES(?1,?2,'project',1)", params![project.as_str(), wave]).unwrap();
            conn.execute(
                "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_proof','/repo',1)",
                [],
            )
            .unwrap();
            for (id, n, worktree) in [
                (&task, 1, "/repo/task/"),
                (&sibling, 2, "/repo/task-other"),
                (&idle, 3, "/repo/idle"),
            ] {
                conn.execute("INSERT INTO tasks(repository_id,id,project_id,issue_identifier,created_at) VALUES('repo_proof',?1,?2,?3,1)",params![id.as_str(),project.as_str(),format!("PROOF-{n}")]).unwrap();
                conn.execute(
                    "INSERT INTO workspaces(work_id,path,repo_id) VALUES(?1,?2,(SELECT repository_id FROM tasks WHERE id=?1))",
                    params![id.as_str(), worktree],
                )
                .unwrap();
            }
            for (cwd, owner) in [
                ("/repo/task", Some(&task)),
                ("/repo/task-other", Some(&sibling)),
                ("/repo/task/deep/er", Some(&task)),
                ("/repo/task-other/x", Some(&sibling)),
                ("/elsewhere", None),
            ] {
                graphs.push((LfProcessId::new(), cwd, owner));
            }
        }
        let graph = crate::graph::CompiledGraph {
            name: "proof".into(),
            steps: vec![],
        };
        for (id, cwd, owner) in &graphs {
            let start = crate::graph_process::ExecutionStart::reserved(1);
            store
                .record_graph(id, &graph, *owner, &start, None, Some(cwd), None, None)
                .unwrap();
        }
        let latest = store.latest_task_graphs(&[&task, &sibling, &idle]).unwrap();
        for id in [&task, &sibling, &idle] {
            assert_eq!(
                latest.get(id),
                store.task_graphs(id).unwrap().last(),
                "{id}"
            );
        }
        assert_eq!(latest[&task].cwd.as_deref(), Some("/repo/task/deep/er"));
        assert_eq!(latest[&sibling].cwd.as_deref(), Some("/repo/task-other/x"));
        assert!(!latest.contains_key(&idle));
    }

    #[test]
    fn a_moved_task_keeps_its_auto_mark_where_it_arrives() {
        let (laptop_dir, mini_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let id = TaskId::new();
        let open = |dir: &tempfile::TempDir| {
            let store = crate::test_fixture::open(&dir.path().join("db")).unwrap();
            store
                .create_task(&crate::work::task::NewTask {
                    parent_task_id: None,
                    id: id.clone(),
                    repository_id: crate::test_fixture::repository(&store, "/moving"),
                    project_id: None,
                    title: "Move".into(),
                    description: String::new(),
                    due_date: None,
                })
                .unwrap();
            store
        };
        let (laptop, mini) = (open(&laptop_dir), open(&mini_dir));
        let on = super::Auto {
            state: super::AutoState::On,
            at: 7,
            by: crate::process::Starter::Person {
                name: Some("Casey".into()),
            },
        };
        laptop.set_task_auto(&id, &on, false).unwrap();
        // It has taken up no Graph. Delivered twice, as a retried move is.
        let mark = laptop.task_auto(&id).unwrap();
        mini.place_moved_task_auto(&id, mark.as_ref()).unwrap();
        mini.place_moved_task_auto(&id, mark.as_ref()).unwrap();
        assert_eq!(mini.task_auto(&id).unwrap(), Some(on));
        // Reopened where it went, it comes back with none.
        laptop.place_moved_task_auto(&id, None).unwrap();
        assert_eq!(laptop.task_auto(&id).unwrap(), None);
    }

    #[test]
    fn a_released_tasks_ship_log_becomes_its_auto_mark() {
        use crate::migration_runner::{apply_before_migration, upgrade_from_migration};

        let conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_before_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "task_auto",
        );
        let (shipping, stopped, withdrawn, never) =
            (TaskId::new(), TaskId::new(), TaskId::new(), TaskId::new());
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_1','/repo',1);",
        )
        .unwrap();
        for (task, issue) in [
            (&shipping, "SHIP-1"),
            (&stopped, "SHIP-2"),
            (&withdrawn, "SHIP-3"),
            (&never, "SHIP-4"),
        ] {
            conn.execute_batch(&format!(
                "INSERT INTO tasks(id,repository_id,issue_identifier,created_at,shipped_at)
                 VALUES('{task}','repo_1','{issue}',1,10);"
            ))
            .unwrap();
        }
        // The stopped Task never ran: it has no Graph, and its stop still arrives.
        for task in [&shipping, &withdrawn, &never] {
            conn.execute(
                "INSERT INTO task_graphs(task_id,graph,step,updated_at)
                 VALUES(?1,'{\"name\":\"code\",\"steps\":[]}','start',1)",
                [task.as_str()],
            )
            .unwrap();
        }
        conn.execute_batch(&format!(
            "INSERT INTO task_ship_events(task_id,kind,at,person) VALUES
                 ('{stopped}','approved',10,NULL),('{stopped}','stopped',20,'Casey'),
                 ('{shipping}','stopped',5,'Casey'),('{shipping}','approved',30,NULL),
                 ('{withdrawn}','approved',10,NULL),('{withdrawn}','withdrawn',40,NULL);"
        ))
        .unwrap();
        upgrade_from_migration(
            &crate::test_fixture::observers(),
            &crate::test_fixture::build(),
            &conn,
            "task_auto",
        );
        let mark = |task| super::auto_in(&conn, task).unwrap();
        let person = |name: Option<&str>| crate::process::Starter::Person {
            name: name.map(str::to_owned),
        };
        assert_eq!(
            mark(&shipping),
            Some(super::Auto {
                state: super::AutoState::On,
                at: 30,
                by: person(None),
            })
        );
        assert_eq!(
            mark(&stopped),
            Some(super::Auto {
                state: super::AutoState::Off,
                at: 20,
                by: person(Some("Casey")),
            })
        );
        assert_eq!(mark(&withdrawn).unwrap().state, super::AutoState::Off);
        assert_eq!(mark(&never), None);
        // A released lf reads no Task as shipping.
        let shipped: i64 = conn
            .query_row(
                "SELECT count(*) FROM tasks WHERE shipped_at IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(shipped, 0);
    }
}
