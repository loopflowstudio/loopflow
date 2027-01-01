//! The primary cursor and its stops. Attempt history does not decide whether
//! a Run holds a Workspace or which checkpoint it can answer.

use crate::graph_process::Execution;
use loopflow_model::contract::{
    Checkpoint, CheckpointAnswer, CheckpointOption, CheckpointParty, CheckpointReplyResult,
    UnixSeconds,
};
use loopflow_model::durable::MachineId;
use loopflow_model::id::{LfProcessId, LfSessionId, RunId, RunStepId, StopId, WorkId, WorkspaceId};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::graph_inventory::{read_run, run_columns};
use super::run_admission::{ArrivalAnswer, InitialRun};
use super::sessions::DORMANT_SESSION;
use super::task_work::{self, SavedTaskGraphRow, TaskGraphClaim, END};
use super::SqliteStore;
use crate::{StoreError, StoreResult};

pub(super) fn park_in(
    tx: &Transaction<'_>,
    task: &WorkId,
    payload: &str,
) -> StoreResult<(RunStepId, u64)> {
    Ok(tx.query_row(
        "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
         SELECT p.run_id,p.updated_at,'checkpoint',
                (SELECT coalesce(max(stop_generation),0)+1 FROM work_stops
                 WHERE task_id=?1 AND stop_kind='checkpoint'),?2
         FROM primary_runs p WHERE p.task_id=?1 RETURNING id, stop_generation",
        params![task.as_str(), payload],
        |row| Ok((RunStepId::from_raw(row.get::<_, String>(0)?), row.get(1)?)),
    )?)
}

#[derive(Debug, Clone, Copy)]
pub enum CheckpointScope<'a> {
    Run(&'a RunId),
    Work(&'a WorkId),
}

/// An older store can have several stops at one generation. Only an exact
/// step id can answer one of those stops.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckpointLookup {
    NotFound,
    Unique { step: RunStepId, work: WorkId },
    Ambiguous { run: RunId, open: Option<RunStepId> },
}

/// A Work label as one shell argument.
pub fn shell_word(label: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:".contains(c);
    if !label.is_empty() && label.chars().all(plain) {
        label.to_string()
    } else {
        format!("'{}'", label.replace('\'', r"'\''"))
    }
}

pub(super) fn reply_command_in(
    conn: &Connection,
    work: &WorkId,
    step: &RunStepId,
    generation: u64,
    label: &str,
) -> StoreResult<String> {
    // Older stores may have several steps at one generation.
    let target = match checkpoint_step_in(conn, CheckpointScope::Work(work), generation)? {
        CheckpointLookup::Unique { step: found, .. } if found == *step => shell_word(label),
        _ => step.to_string(),
    };
    Ok(format!("lf run {target} --generation {generation}"))
}

fn checkpoint_step_in(
    conn: &Connection,
    scope: CheckpointScope<'_>,
    generation: u64,
) -> StoreResult<CheckpointLookup> {
    let Ok(generation) = i64::try_from(generation) else {
        return Ok(CheckpointLookup::NotFound);
    };
    let (column, id) = match scope {
        CheckpointScope::Run(run) => ("run_id", run.as_str()),
        CheckpointScope::Work(work) => ("task_id", work.as_str()),
    };
    // Two rows prove ambiguity. Keep the open one in that pair so the
    // error can name it, even when many older checkpoints share its number.
    let mut query = conn.prepare_cached(&format!(
        "SELECT id, task_id, run_id, ended_at IS NULL FROM work_stops
         WHERE {column}=?1 AND stop_kind='checkpoint' AND stop_generation=?2
         ORDER BY ended_at IS NULL DESC LIMIT 2"
    ))?;
    let mut rows = query.query(params![id, generation])?;
    let Some(row) = rows.next()? else {
        return Ok(CheckpointLookup::NotFound);
    };
    let step = RunStepId::parse(&row.get::<_, String>(0)?)
        .map_err(|error| StoreError::InvalidData(error.to_string()))?;
    let work: WorkId = row.get(1)?;
    let run: String = row.get(2)?;
    let waiting: bool = row.get(3)?;
    if rows.next()?.is_some() {
        return Ok(CheckpointLookup::Ambiguous {
            run: RunId::from_raw(run),
            open: waiting.then_some(step),
        });
    }
    Ok(CheckpointLookup::Unique { step, work })
}

pub(super) fn close_stop_in(tx: &Connection, task: &WorkId) -> StoreResult<()> {
    tx.execute(
        "UPDATE run_steps SET ended_at=?2
         WHERE run_id=(SELECT run_id FROM primary_runs WHERE task_id=?1)
           AND stop_kind IS NOT NULL AND ended_at IS NULL",
        params![task.as_str(), crate::rows::now_unix()],
    )?;
    Ok(())
}

/// Honor the frozen completion policy in the arrival transaction.
/// Older captures only distinguished ephemeral Flows.
pub(super) fn complete_work_at_end(tx: &Transaction<'_>, task: &WorkId) -> StoreResult<()> {
    let completes = tx
        .prepare_cached(
            "SELECT 1 FROM primary_runs WHERE task_id=?1 AND step='end'
         AND NOT coalesce(json_extract(graph,'$.leaves_work_open'),
                          json_extract(graph,'$.ephemeral'),0)",
        )?
        .exists([task.as_str()])?;
    if completes && !super::task_pause::is_paused_in(tx, task)? {
        super::children::request_completion_in(tx, task, None)?;
    }
    Ok(())
}

pub(super) fn admit_in(
    tx: &Connection,
    task: &WorkId,
    graph: &str,
    step: &str,
    replace: bool,
) -> StoreResult<bool> {
    let now = crate::rows::now_unix();
    if replace {
        close_stop_in(tx, task)?;
        tx.execute(
            "UPDATE runs SET replaced_at=?2
             WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL",
            params![task.as_str(), now],
        )?;
    }
    Ok(tx.execute(
        "INSERT INTO runs(task_id,workspace_id,graph,step,updated_at)
         SELECT t.id, w.id, ?2, ?3, ?4 FROM tasks t
         LEFT JOIN workspaces w ON w.work_id=t.id AND w.repo_id=t.repository_id AND w.ended_at IS NULL
         WHERE t.id=?1 AND NOT EXISTS(SELECT 1 FROM primary_runs WHERE task_id=?1)",
        params![task.as_str(), graph, step, now],
    )? > 0)
}

impl SqliteStore {
    pub fn checkpoint_addressee(&self, work: &WorkId) -> StoreResult<CheckpointParty> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        addressee_in(&conn, work)
    }

    /// Commit a prepared continuation and its answer together. The caller
    /// prepares the next cursor outside the lock and starts the attempt only
    /// on Accepted. A concurrent caller sees the exact winning answer.
    pub fn answer_checkpoint(
        &self,
        step: &RunStepId,
        generation: Option<u64>,
        answer: ArrivalAnswer<'_>,
        next: &InitialRun,
    ) -> StoreResult<CheckpointReplyResult> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // A loser reads the winning answer without taking the write lock.
        if let CheckpointReading::Answered(answer) = checkpoint_in(&conn, step, generation, None)? {
            return Ok(CheckpointReplyResult::AlreadyAnswered { answer });
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = answer_in(&tx, step, generation, answer, next)?;
        if matches!(result, CheckpointReplyResult::Accepted { .. }) {
            tx.commit()?;
        }
        Ok(result)
    }

    /// Whose checkpoint this is while it waits, or the answer that ended it.
    /// `NotFound` for a step outside the named Work or absent from this store,
    /// or one with no checkpoint when no generation is named.
    pub fn checkpoint(
        &self,
        step: &RunStepId,
        generation: Option<u64>,
        work: Option<&WorkId>,
    ) -> StoreResult<CheckpointReading> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        checkpoint_in(&conn, step, generation, work)
    }

    /// Standalone Flows have no Workspace. Their attempt starts at the checkout root.
    pub fn open_step_checkout(&self, process: &LfProcessId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT CASE WHEN r.workspace_id IS NULL THEN a.cwd ELSE w.path END
                 FROM run_steps s JOIN runs r USING(run_id)
                 JOIN run_attempts a ON a.lf_process_id=s.graph_lf_process_id
                 LEFT JOIN workspaces w ON w.id=r.workspace_id AND w.ended_at IS NULL
                 WHERE s.lf_process_id=?1 AND s.ended_at IS NULL",
                [process],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// A checkpoint refers to its producer after that step has finished.
    pub fn step_page_path(&self, process: &LfProcessId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT page_path FROM run_steps WHERE lf_process_id=?1",
                [process],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn record_step_page(&self, process: &LfProcessId, path: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE run_steps SET page_path=?2 WHERE lf_process_id=?1 AND ended_at IS NULL",
            params![process.as_str(), path],
        )?;
        Ok(())
    }

    /// Every unanswered checkpoint of a primary Run, oldest first,
    /// each addressed inside this one reading.
    pub fn waiting_checkpoints(&self) -> StoreResult<Vec<Checkpoint>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        waiting_checkpoints_in(&tx, None)
    }

    pub fn reply_command(
        &self,
        work: &WorkId,
        step: &RunStepId,
        generation: u64,
    ) -> StoreResult<String> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let label = super::work_tree::label(&tx, work)?;
        reply_command_in(&tx, work, step, generation, &label)
    }

    pub fn checkpoint_step(
        &self,
        scope: CheckpointScope<'_>,
        generation: u64,
    ) -> StoreResult<CheckpointLookup> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        checkpoint_step_in(&conn, scope, generation)
    }

    /// Save one notice for each waiting checkpoint addressed to `session`.
    /// A notice is once per (step, generation, Session): a checkpoint that
    /// moves to another Session tells that one too. Returns how many were new.
    pub fn save_checkpoint_notices(&self, session: &LfSessionId) -> StoreResult<usize> {
        self.save_checkpoint_notices_for(Some(session))
    }

    /// Tell dormant addressees in one pass through the waiting checkpoints.
    pub fn save_dormant_checkpoint_notices(&self) -> StoreResult<usize> {
        self.save_checkpoint_notices_for(None)
    }

    fn save_checkpoint_notices_for(&self, only: Option<&LfSessionId>) -> StoreResult<usize> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let dormant = format!("SELECT 1 FROM agent_sessions s WHERE {DORMANT_SESSION}");
        if only.is_none() && !conn.prepare_cached(&dormant)?.exists([])? {
            return Ok(0);
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut saved = 0;
        for checkpoint in waiting_checkpoints_in(&tx, None)? {
            let CheckpointParty::Session {
                session_id: session,
            } = checkpoint.addressee
            else {
                continue;
            };
            match only {
                Some(only) if only != &session => continue,
                None if !tx
                    .prepare_cached(&format!("{dormant} AND s.id=?1"))?
                    .exists([&session])? =>
                {
                    continue
                }
                _ => {}
            };
            let source = format!("checkpoint:{}", checkpoint.run_step_id);
            let revision = format!("{}:{session}", checkpoint.generation);
            if tx
                .query_row(
                    "SELECT 1 FROM steers WHERE source=?1 AND revision=?2",
                    params![source, revision],
                    |_| Ok(()),
                )
                .optional()?
                .is_some()
            {
                continue;
            }
            let work = checkpoint.work_id.as_ref().expect("primary Run has Work");
            let identifier = super::work_tree::label(&tx, work)?;
            let title: String = tx.query_row(
                "SELECT coalesce(issue_title,'') FROM tasks WHERE id=?1",
                params![work],
                |row| row.get(0),
            )?;
            let command = reply_command_in(
                &tx,
                work,
                &checkpoint.run_step_id,
                checkpoint.generation,
                &identifier,
            )?;
            let address = shell_word(&identifier);
            let text = format!(
                "{identifier} {title:?}, which this conversation conducts, waits at checkpoint \
                 {:?} and is closed, so it is yours to answer. Read it with \
                 lf work show {address}, then answer: {command}",
                checkpoint.question,
            );
            super::steers::save_in(
                &tx,
                ("session", session.as_str()),
                &source,
                &revision,
                &loopflow_model::durable::Author::Named("Loopflow".into()),
                crate::steer::SteerMessage::unkeyed(
                    &text,
                    crate::steer::SteerDeliveryMode::Immediate,
                ),
            )?;
            saved += 1;
        }
        tx.commit()?;
        Ok(saved)
    }
}

// Reopening a checkpoint restores its cursor, including the original producer.
const CHECKPOINT_PAGE: &str = "(SELECT p.page_path FROM run_steps p
    WHERE p.lf_process_id=json_extract(s.stop_payload,'$.cursor.producer') AND p.run_id=s.run_id)";

pub(super) fn waiting_checkpoints_in(
    conn: &Connection,
    run_ids: Option<&str>,
) -> StoreResult<Vec<Checkpoint>> {
    let scope = match run_ids {
        Some(_) => "AND s.run_id IN (SELECT value FROM json_each(?1))",
        None => "",
    };
    // Stale statistics can make all standing Runs look cheaper than the
    // handful of open stops. Keep the stop index on the outside of the join.
    let mut query = conn.prepare_cached(&format!(
        "SELECT s.id,s.stop_generation,r.task_id,r.step,s.run_id,{CHECKPOINT_PAGE}
         FROM run_steps s INDEXED BY run_steps_open_stops CROSS JOIN runs r USING(run_id)
         WHERE s.stop_kind='checkpoint' AND s.ended_at IS NULL
           AND r.is_primary=1 AND r.replaced_at IS NULL {scope}
         ORDER BY s.seq",
    ))?;
    let mut rows = query.query(rusqlite::params_from_iter(run_ids))?;
    let mut waiting = Vec::new();
    while let Some(row) = rows.next()? {
        let work_id: WorkId = row.get(2)?;
        let checkpoint = RecordedCheckpoint {
            page_path: row.get(5)?,
            generation: row.get(1)?,
            addressee: addressee_in(conn, &work_id)?,
            answer: None,
        };
        waiting.push(checkpoint.into_checkpoint(
            RunStepId::from_raw(row.get::<_, String>(0)?),
            RunId::from_raw(row.get::<_, String>(4)?),
            Some(work_id),
            row.get(3)?,
        ));
    }
    Ok(waiting)
}

/// One Run and every step it took or stopped at, in order.
#[derive(Debug)]
pub struct RunRecord {
    pub header: RunHeader,
    pub steps: Vec<RunStepRecord>,
}

/// The persisted definition and current position, without step history.
#[derive(Debug)]
pub struct RunHeader {
    pub run_id: RunId,
    pub work: Option<WorkId>,
    pub workspace_id: Option<WorkspaceId>,
    pub is_primary: bool,
    pub graph: String,
    pub position: RunPosition,
}

#[derive(Debug)]
pub enum RunPosition {
    Primary(Box<SavedTaskGraphRow>),
    Ended,
    Replaced(RunId),
    Standalone {
        attempt: Execution,
        open_processes: Vec<Execution>,
        waiting: bool,
        cwd: Option<String>,
        saved_position: Option<String>,
    },
}

#[derive(Debug)]
pub struct RunStepRecord {
    pub id: RunStepId,
    /// The compiled node a carried step ran; `None` for a stop.
    pub node: Option<u32>,
    pub iterations: Vec<Vec<u32>>,
    pub session_id: Option<LfSessionId>,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub stop: Option<RecordedStop>,
}

#[derive(Debug)]
pub enum RecordedStop {
    Checkpoint {
        payload: String,
        checkpoint: RecordedCheckpoint,
    },
    ExternalWait,
}

/// A checkpoint as its step recorded it. The frozen Flow supplies its question.
#[derive(Debug)]
pub struct RecordedCheckpoint {
    page_path: Option<String>,
    generation: u64,
    answer: Option<CheckpointAnswer>,
    addressee: CheckpointParty,
}

impl RecordedCheckpoint {
    pub fn into_checkpoint(
        self,
        run_step_id: RunStepId,
        run_id: RunId,
        work_id: Option<WorkId>,
        question: String,
    ) -> Checkpoint {
        Checkpoint {
            stop_id: stop_id(run_step_id.as_str()),
            run_step_id,
            run_id,
            work_id,
            generation: self.generation,
            question,
            options: vec![CheckpointOption {
                value: CONTINUE.into(),
                label: "Continue".into(),
            }],
            page_path: self.page_path,
            answer: self.answer,
            addressee: self.addressee,
        }
    }
}

impl SqliteStore {
    /// `run_id` and its steps in one reading; `None` when no such Run exists.
    pub fn run(&self, run_id: &RunId) -> StoreResult<Option<RunRecord>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        run_in(&tx, run_id)
    }

    pub fn run_header(&self, run_id: &RunId) -> StoreResult<Option<RunHeader>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        run_header_in(&tx, run_id)
    }

    /// One page in admission order. Read the cursor and headers in the same snapshot.
    pub fn run_headers(
        &self,
        repo: Option<&str>,
        checkout: Option<&std::path::Path>,
        work: Option<&str>,
        after: Option<&RunId>,
        limit: u32,
    ) -> StoreResult<(Vec<RunHeader>, Option<RunId>)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let conn = conn.savepoint()?;
        let before = after
            .map(|after| {
                conn.query_row(
                    "SELECT rowid FROM runs WHERE run_id=?1",
                    [after.as_str()],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::InvalidData(format!("Unknown Run cursor {after}")))
            })
            .transpose()?
            .unwrap_or(i64::MAX);
        let work = work
            .map(|address| {
                let id = super::work_tree::select_anywhere(&conn, repo, checkout, address)?;
                id.ok_or_else(|| StoreError::InvalidData(format!("Work {address:?} was not found")))
            })
            .transpose()?;
        let ids = match (work, repo) {
            (Some(work), _) => conn.prepare_cached(
                "SELECT run_id FROM runs WHERE task_id=?1 AND rowid<?2 ORDER BY rowid DESC LIMIT ?3",
            )?.query_map(params![work.as_str(), before, limit + 1], |row| row.get::<_, String>(0))?
              .collect::<rusqlite::Result<Vec<_>>>()?,
            (None, Some(repo)) => conn.prepare_cached(
                "SELECT r.run_id FROM runs r WHERE r.rowid<?1 AND (
                    EXISTS(SELECT 1 FROM tasks t WHERE t.id=r.task_id AND t.repository_id=?2)
                    OR EXISTS(SELECT 1 FROM run_attempts a WHERE a.run_id=r.run_id AND a.repo=?3)
                 ) ORDER BY r.rowid DESC LIMIT ?4",
            )?.query_map(params![before, super::repositories::repository_id_in(&conn, repo)?.map(|id| id.to_string()), repo, limit + 1], |row| row.get::<_, String>(0))?
              .collect::<rusqlite::Result<Vec<_>>>()?,
            (None, None) => conn.prepare_cached(
                "SELECT run_id FROM runs WHERE rowid<?1 ORDER BY rowid DESC LIMIT ?2",
            )?.query_map(params![before, limit + 1], |row| row.get::<_, String>(0))?
              .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        let processes = open_processes(&conn)?;
        let mut headers = Vec::with_capacity(ids.len().min(limit as usize));
        for id in ids.iter().take(limit as usize) {
            headers.extend(read_header(&conn, &RunId::from_raw(id), &processes)?);
        }
        let next = (ids.len() > limit as usize)
            .then(|| headers.last().map(|header| header.run_id.clone()))
            .flatten();
        Ok((headers, next))
    }

    /// The newest Run step that records this Session.
    pub fn session_run_step(
        &self,
        session: &LfSessionId,
    ) -> StoreResult<Option<(RunId, RunStepId)>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT run_id,id FROM run_steps WHERE session_id=?1 ORDER BY seq DESC LIMIT 1",
        )?;
        Ok(query
            .query_row([session.as_str()], |row| {
                Ok((
                    RunId::from_raw(row.get::<_, String>(0)?),
                    RunStepId::from_raw(row.get::<_, String>(1)?),
                ))
            })
            .optional()?)
    }

    /// Registration associates an attempt with exactly one Run.
    pub fn run_id_for_attempt(&self, attempt: &LfProcessId) -> StoreResult<Option<RunId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query =
            conn.prepare_cached("SELECT run_id FROM run_attempts WHERE lf_process_id=?1")?;
        Ok(query
            .query_row([attempt], |row| {
                Ok(RunId::from_raw(row.get::<_, String>(0)?))
            })
            .optional()?)
    }
}

pub(super) fn run_header_in(conn: &Connection, run_id: &RunId) -> StoreResult<Option<RunHeader>> {
    read_header(conn, run_id, &open_processes(conn)?)
}

fn read_header(
    conn: &Connection,
    run_id: &RunId,
    processes: &OpenProcesses,
) -> StoreResult<Option<RunHeader>> {
    let Some((work, workspace_id, graph, displaced, is_primary, superseded)) = conn
        .prepare_cached(
            "SELECT r.task_id,r.workspace_id,r.graph,r.replaced_at IS NOT NULL,r.is_primary=1,
                    CASE WHEN r.is_primary=1 AND r.replaced_at IS NOT NULL THEN (
                        SELECT later.run_id FROM runs later
                        WHERE later.task_id=r.task_id AND later.is_primary=1 AND later.rowid>r.rowid
                        ORDER BY later.rowid DESC LIMIT 1
                    ) END
             FROM runs r WHERE r.run_id=?1",
        )?
        .query_row([run_id.as_str()], |row| {
            Ok((
                row.get::<_, Option<WorkId>>(0)?,
                row.get::<_, Option<String>>(1)?.map(WorkspaceId::from_raw),
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, bool>(4)?,
                row.get::<_, Option<String>>(5)?.map(RunId::from_raw),
            ))
        })
        .optional()?
    else {
        return Ok(None);
    };
    let position = if is_primary {
        if let Some(next) = superseded {
            RunPosition::Replaced(next)
        } else if displaced {
            RunPosition::Ended
        } else {
            let work = work.as_ref().ok_or(StoreError::NotFound)?;
            let primary =
                primary_position_in(conn, work, processes)?.ok_or(StoreError::NotFound)?;
            RunPosition::Primary(Box::new(primary))
        }
    } else {
        let (attempt, waiting, cwd, saved_position) = conn
            .prepare_cached(&format!(
                "SELECT {},a.parked IS NOT NULL AND a.continued_by IS NULL, a.cwd,
                    CASE WHEN a.continued_by IS NULL THEN coalesce(a.saved_position,a.parked) END
             FROM run_attempts a WHERE a.run_id=?1 ORDER BY a.rowid DESC LIMIT 1",
                run_columns("a"),
            ))?
            .query_row([run_id.as_str()], |row| {
                Ok((read_run(row)?, row.get(7)?, row.get(8)?, row.get(9)?))
            })?;
        RunPosition::Standalone {
            attempt,
            waiting,
            cwd,
            saved_position,
            open_processes: processes.get(run_id).cloned().unwrap_or_default(),
        }
    };
    Ok(Some(RunHeader {
        run_id: run_id.clone(),
        work,
        workspace_id,
        is_primary,
        graph,
        position,
    }))
}

pub(super) const LATEST_PRIMARY_ATTEMPT: &str =
    "LEFT JOIN run_attempts g ON g.lf_process_id=p.lf_process_id AND g.run_id=p.run_id";

pub(super) const PRIMARY_EXTERNAL_WAIT: &str =
    "EXISTS(SELECT 1 FROM run_steps
            WHERE run_id=p.run_id AND stop_kind='external_wait' AND ended_at IS NULL) AS external_wait";

pub(super) type OpenProcesses = std::collections::HashMap<RunId, Vec<Execution>>;

// A reserved step lives only as long as its attempt.
fn launched_steps() -> String {
    format!(
        "SELECT {},s.run_id FROM run_steps s INDEXED BY run_steps_unended
         WHERE s.ended_at IS NULL AND s.lf_process_id IS NOT NULL AND s.pid IS NOT NULL",
        run_columns("s")
    )
}

pub(super) fn open_steps(conn: &Connection) -> StoreResult<OpenProcesses> {
    read_processes(conn, &launched_steps())
}

// Read both partial indexes once per snapshot. Older launchers can still
// hold the cursor under an ID other than their live attempt's.
pub(super) fn open_processes(conn: &Connection) -> StoreResult<OpenProcesses> {
    read_processes(
        conn,
        &format!(
            "{} UNION ALL SELECT {},g.run_id FROM run_attempts g INDEXED BY run_attempts_unended
         WHERE g.ended_at IS NULL",
            launched_steps(),
            run_columns("g")
        ),
    )
}

fn read_processes(conn: &Connection, sql: &str) -> StoreResult<OpenProcesses> {
    let mut query = conn.prepare_cached(sql)?;
    let mut processes = OpenProcesses::new();
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let run = RunId::from_raw(row.get::<_, String>(7)?);
        processes.entry(run).or_default().push(read_run(row)?);
    }
    Ok(processes)
}

pub(super) fn primary_position_in(
    conn: &Connection,
    work: &WorkId,
    processes: &OpenProcesses,
) -> StoreResult<Option<SavedTaskGraphRow>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT {}, {}, {PRIMARY_EXTERNAL_WAIT}
         FROM primary_runs p
         LEFT JOIN work_local l ON l.work_id=p.task_id
         LEFT JOIN task_auto a ON a.task_id=p.task_id
         {LATEST_PRIMARY_ATTEMPT}
         WHERE p.task_id=?1",
        run_columns("g"),
        task_work::SAVED_GRAPH_COLUMNS,
    ))?;
    let mut rows = query.query([work.as_str()])?;
    rows.next()?
        .map(|row| task_work::read_saved_graph(processes, row))
        .transpose()
}

fn run_in(conn: &Connection, run_id: &RunId) -> StoreResult<Option<RunRecord>> {
    let Some(header) = run_header_in(conn, run_id)? else {
        return Ok(None);
    };
    let mut query = conn.prepare_cached(&format!(
        "SELECT id,node,session_id,ended_at,exit_code,error,
                stop_kind,stop_payload,stop_generation,answered_at,answered_value,answered_from,
                answered_by_session,iterations,
                CASE WHEN stop_kind='checkpoint' THEN {CHECKPOINT_PAGE} END
         FROM run_steps s WHERE run_id=?1 ORDER BY seq",
    ))?;
    let mut rows = query.query([run_id.as_str()])?;
    let mut steps = Vec::new();
    while let Some(row) = rows.next()? {
        let id = RunStepId::from_raw(row.get::<_, String>(0)?);
        let ended_at: Option<i64> = row.get(3)?;
        let stop = match row.get::<_, Option<String>>(6)?.as_deref() {
            Some("checkpoint") => {
                let generation = row.get(8)?;
                let addressee = match &header.work {
                    Some(work) if ended_at.is_none() => addressee_in(conn, work)?,
                    _ => CheckpointParty::Person,
                };
                Some(RecordedStop::Checkpoint {
                    payload: row.get(7)?,
                    checkpoint: RecordedCheckpoint {
                        page_path: row.get(14)?,
                        generation,
                        answer: answer_at(row, 9, (&id, generation))?,
                        addressee,
                    },
                })
            }
            Some("external_wait") => Some(RecordedStop::ExternalWait),
            _ => None,
        };
        steps.push(RunStepRecord {
            id,
            node: row.get(1)?,
            iterations: row
                .get::<_, Option<String>>(13)?
                .map(|json| serde_json::from_str(&json))
                .transpose()?
                .unwrap_or_default(),
            session_id: row.get(2)?,
            ended_at,
            exit_code: row.get(4)?,
            error: row.get(5)?,
            stop,
        });
    }
    Ok(Some(RunRecord { header, steps }))
}

/// The reply that accepts a step's own proposal at a checkpoint.
pub const CONTINUE: &str = "continue";

/// A step stops at most once per generation, so its stop shares its identity.
fn stop_id(step: &str) -> StopId {
    StopId::from_raw(format!(
        "stop_{}",
        step.strip_prefix("step_").unwrap_or(step)
    ))
}

/// An open Work's checkpoint is the person's. A closed Work's goes to the
/// nearest open ancestor's Session on this Machine, even when dormant, or else the person:
/// an ancestor Session elsewhere is not visible here, so it errs toward asking.
/// A checkpoint's conductor, also used to keep that checkpoint out of the
/// child's primary conversation. SQL NULL means the checkpoint is for a person.
pub(super) fn checkpoint_session_sql(work: &str) -> String {
    format!(
        "(CASE WHEN NOT {watched} THEN (
             WITH RECURSIVE up(id,depth) AS (
                 SELECT parent_task_id,1 FROM tasks WHERE id={work} AND parent_task_id IS NOT NULL
                 UNION SELECT ancestor.parent_task_id,up.depth+1
                 FROM up JOIN tasks ancestor ON ancestor.id=up.id
                 WHERE ancestor.parent_task_id IS NOT NULL AND up.depth<64
             )
                 SELECT conductor.id FROM up
                 JOIN work_local watch ON watch.work_id=up.id AND watch.open_at IS NOT NULL
                 JOIN task_primary_sessions primary_session ON primary_session.task_id=up.id
                 JOIN agent_sessions conductor ON conductor.id=primary_session.session_id
                 WHERE conductor.interactive=1 AND conductor.completed_at IS NULL
                   AND conductor.moved_to_machine_id IS NULL
                 ORDER BY up.depth LIMIT 1) END)",
        watched = super::work_local::work_attended_sql(work),
    )
}

fn addressee_in(conn: &Connection, work: &WorkId) -> StoreResult<CheckpointParty> {
    let session: Option<String> = conn
        .prepare_cached(&format!("SELECT {}", checkpoint_session_sql("?1")))?
        .query_row([work.as_str()], |row| row.get(0))?;
    Ok(match session {
        Some(session_id) => CheckpointParty::Session {
            session_id: LfSessionId::from(session_id),
        },
        None => CheckpointParty::Person,
    })
}

#[derive(Debug)]
pub enum CheckpointReading {
    Waiting {
        task: WorkId,
        run_id: String,
        arrival: LfProcessId,
        generation: u64,
    },
    Answered(CheckpointAnswer),
}

fn stale(step: &RunStepId) -> StoreError {
    StoreError::Stale(format!("Checkpoint {step} no longer waits"))
}

fn checkpoint_in(
    conn: &Connection,
    step: &RunStepId,
    generation: Option<u64>,
    work: Option<&WorkId>,
) -> StoreResult<CheckpointReading> {
    // A generation SQLite cannot hold matches no stop.
    let named = generation.map(|generation| i64::try_from(generation).unwrap_or(-1));
    let Some((ended, run_id, task, arrival, stop, answer)) = conn
        .query_row(
            "SELECT s.ended_at,s.run_id,r.task_id,json_extract(s.stop_payload,'$.id'),
                s.answered_at,s.answered_value,s.answered_from,s.answered_by_session,
                CASE WHEN s.stop_kind='checkpoint' THEN s.stop_generation END
         FROM run_steps s JOIN runs r USING(run_id)
         WHERE s.id=?1",
            params![step.as_str()],
            |row| {
                let stop = row.get::<_, Option<i64>>(8)?;
                let answer = match stop {
                    Some(stop) => answer_at(row, 4, (step, stop as u64))?,
                    None => None,
                };
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get(1)?,
                    row.get::<_, Option<WorkId>>(2)?,
                    row.get::<_, Option<LfProcessId>>(3)?,
                    stop,
                    answer,
                ))
            },
        )
        .optional()?
    else {
        return Err(StoreError::NotFound);
    };
    if work.is_some_and(|work| Some(work) != task.as_ref()) {
        return Err(StoreError::NotFound);
    }
    let Some(stop) = stop else {
        return Err(match named {
            Some(_) => stale(step),
            None => StoreError::NotFound,
        });
    };
    if named.is_some_and(|named| named != stop) {
        return Err(stale(step));
    }
    if let Some(answer) = answer {
        return Ok(CheckpointReading::Answered(answer));
    }
    let arrival = arrival
        .filter(|_| ended.is_none())
        .ok_or_else(|| stale(step))?;
    let task = task.ok_or_else(|| stale(step))?;
    Ok(CheckpointReading::Waiting {
        task,
        run_id,
        arrival,
        generation: stop as u64,
    })
}

fn answer_in(
    tx: &Transaction<'_>,
    step: &RunStepId,
    generation: Option<u64>,
    answer: ArrivalAnswer<'_>,
    next: &InitialRun,
) -> StoreResult<CheckpointReplyResult> {
    let (task, run_id, arrival, generation) = match checkpoint_in(tx, step, generation, None)? {
        CheckpointReading::Answered(answer) => {
            return Ok(CheckpointReplyResult::AlreadyAnswered { answer });
        }
        CheckpointReading::Waiting {
            task,
            run_id,
            arrival,
            generation,
        } => (task, run_id, arrival, generation),
    };
    let saved = task_work::task_graph_row(tx, &task)?
        .filter(|saved| saved.run_id.as_str() == run_id && saved.run.is_none())
        .ok_or_else(|| stale(step))?;
    // A checkpoint reply continues the Run. Release the hold in the same
    // transaction that records the answer and advances the cursor.
    super::task_pause::clear_in(tx, &task)?;
    let advanced = match next {
        InitialRun::Attempt { cursor, launch } => task_work::start_run_in(
            tx,
            &task,
            TaskGraphClaim {
                graph: &saved.graph,
                step: &saved.step,
                stopped: None,
                arrival: Some(&arrival),
            },
            cursor,
            launch,
        )?,
        InitialRun::At(step) => {
            let advanced = task_work::set_step_in(tx, &task, step)?;
            if advanced && step == END {
                complete_work_at_end(tx, &task)?;
            }
            advanced
        }
    };
    if !advanced {
        return Err(stale(step));
    }
    let answer = record_answer_in(tx, &task, step, generation, answer)?;
    Ok(CheckpointReplyResult::Accepted { answer })
}

pub(super) fn record_answer_in(
    tx: &Transaction<'_>,
    task: &WorkId,
    step: &RunStepId,
    generation: u64,
    ArrivalAnswer {
        value,
        from,
        by,
        comment,
    }: ArrivalAnswer<'_>,
) -> StoreResult<CheckpointAnswer> {
    let answered_at = crate::rows::now_unix();
    let written = tx.execute(
        "UPDATE run_steps SET answered_at=?3,answered_value=?4,answered_from=?5,
                answered_by_session=?6
         WHERE id=?1 AND stop_generation=?2 AND answered_at IS NULL AND ended_at IS NOT NULL",
        params![
            step.as_str(),
            generation,
            answered_at,
            value,
            from.as_str(),
            by.map(LfSessionId::as_str),
        ],
    )?;
    if written != 1 {
        return Err(stale(step));
    }
    if let Some(comment) = comment {
        super::task_comments::insert_authored_comment(tx, task, comment)?;
    }
    Ok(CheckpointAnswer {
        run_step_id: step.clone(),
        generation,
        answered_at: UnixSeconds(answered_at),
        answered_value: value.into(),
        answered_from: from.clone(),
        answered_by: party(by.cloned()),
    })
}

pub fn party(session: Option<LfSessionId>) -> CheckpointParty {
    match session {
        Some(session_id) => CheckpointParty::Session { session_id },
        None => CheckpointParty::Person,
    }
}

/// The answer recorded in `answered_at, answered_value, answered_from,
/// answered_by_session` starting at column `at`, if the step was answered.
fn answer_at(
    row: &rusqlite::Row<'_>,
    at: usize,
    (step, generation): (&RunStepId, u64),
) -> rusqlite::Result<Option<CheckpointAnswer>> {
    row.get::<_, Option<i64>>(at)?
        .map(|answered_at| {
            Ok(CheckpointAnswer {
                run_step_id: step.clone(),
                generation,
                answered_at: UnixSeconds(answered_at),
                answered_value: row.get(at + 1)?,
                answered_from: MachineId::from_raw(row.get::<_, String>(at + 2)?),
                answered_by: party(row.get::<_, Option<String>>(at + 3)?.map(LfSessionId::from)),
            })
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    use loopflow_model::id::{RunId, RunStepId, WorkspaceId};

    use crate::graph::{CompiledGraph, GraphPosition};
    use crate::graph_process::ExecutionStart;
    use crate::migration_runner::{apply_before_migration, upgrade_from_migration};
    use crate::test_fixture;

    #[test]
    fn retiring_the_carrier_relinks_only_stopped_local_attempts() {
        let conn = Connection::open_in_memory().unwrap();
        let slug = "retire_task_run_carrier";
        apply_before_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo','/repo',1);
             INSERT INTO tasks(id,issue_identifier,repository_id,created_at) VALUES
                ('stopped','T-1','repo',1),('live','T-2','repo',1),('moved','T-3','repo',1);
             INSERT INTO runs(run_id,task_id,graph,step,updated_at,lf_process_id,run_start,run_pid)
             VALUES ('one','stopped','{}','start',1,'old','{}',NULL),
                    ('two','live','{}','start',1,'current','{}',123),
                    ('three','moved','{}','start',1,'arrival','{}',NULL);
             INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,task_id,started_at,ended_at,task_carrier_id)
             VALUES ('first','one','code','{}','stopped',1,2,'old'),
                    ('last','one','code','{}','stopped',3,4,'old'),
                    ('child','two','code','{}','live',1,NULL,'current');"
        ).unwrap();
        upgrade_from_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );
        let claim = |run: &str| {
            conn.query_row(
                "SELECT lf_process_id FROM primary_runs WHERE run_id=?1",
                [run],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        assert_eq!(claim("one"), "last");
        assert_eq!(claim("two"), "current");
        assert_eq!(claim("three"), "arrival");
    }

    #[test]
    fn finished_work_migration_ends_only_live_primaries_and_open_views() {
        let conn = Connection::open_in_memory().unwrap();
        let slug = "end_finished_work_state";
        apply_before_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );
        conn.execute_batch(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('repo','/repo',1);
             INSERT INTO tasks(id,issue_identifier,repository_id,created_at,updated_at,planning_state,short_name,
                               abandoned_at,planning_deleted_at)
             VALUES ('done','T-1','repo',1,20,'completed',NULL,NULL,NULL),
                    ('abandoned','T-2','repo',1,20,'canceled',NULL,21,NULL),
                    ('deleted','T-3','repo',1,20,'started',NULL,NULL,22),
                    ('upstream-canceled','T-4','repo',1,20,'canceled',NULL,NULL,NULL),
                    ('project','T-5','repo',1,20,'completed','project',NULL,NULL),
                    ('open','T-6','repo',1,20,'started',NULL,NULL,NULL),
                    ('naturally-ended','T-7','repo',1,20,'completed',NULL,NULL,NULL);
             INSERT INTO workspaces(id,work_id,repo_id,path) VALUES('ws','done','repo','/repo/done');
             INSERT INTO runs(run_id,task_id,workspace_id,graph,step,updated_at)
             SELECT id,id,CASE id WHEN 'done' THEN 'ws' END,'{}',
                    CASE id WHEN 'naturally-ended' THEN 'end' ELSE 'review' END,3
             FROM tasks WHERE issue_identifier GLOB 'T-[1-7]';
             UPDATE runs SET lf_process_id='carrier',run_start='{}',run_pid=7,run_os_started_at=8
             WHERE run_id='abandoned';
             INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
             VALUES('done',3,'checkpoint',1,'{}');
             INSERT INTO work_local(work_id,open_at,paused_at,paused_by,stopping_sessions,completion_request,completion_error)
             SELECT task_id,4,5,'{}','[]',6,'merge required' FROM runs;",
        )
        .unwrap();
        upgrade_from_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );

        let closed: Vec<(String, i64)> = conn
            .prepare(
                "SELECT run_id,replaced_at FROM runs WHERE replaced_at IS NOT NULL ORDER BY run_id",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            closed,
            [
                ("abandoned".into(), 21),
                ("deleted".into(), 22),
                ("done".into(), 20)
            ]
        );
        let open: Vec<String> = conn
            .prepare("SELECT work_id FROM work_local ORDER BY work_id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(open, ["open", "project", "upstream-canceled"]);
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM work_local WHERE open_at=4 AND paused_at=5 AND paused_by='{}'
                 AND stopping_sessions='[]' AND completion_request=6 AND completion_error='merge required'",
                [], |r| r.get::<_, usize>(0),
            ).unwrap(),
            open.len()
        );
        assert_eq!(
            conn.query_row(
                "SELECT
                    (SELECT count(*) FROM workspaces WHERE id='ws' AND ended_at IS NULL),
                    (SELECT count(*) FROM runs WHERE run_id='abandoned' AND run_pid=7 AND run_os_started_at=8),
                    (SELECT count(*) FROM run_steps WHERE run_id='done' AND ended_at=20
                     AND stop_kind='checkpoint' AND stop_generation=1 AND stop_payload='{}')",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
            )
            .unwrap(),
            (1, 1, 1)
        );
    }

    #[test]
    fn finished_work_edits_delete_local_state_by_key() {
        use super::super::planning_write;
        use crate::work::edit::WorkEdit;
        use loopflow_model::plan::{Disposition, WorkValue};

        for write in [planning_write::local, planning_write::tracker] {
            for value in [
                WorkValue::TaskDeletedAt(Some(20)),
                WorkValue::Disposition(Disposition {
                    planning_state: Some("completed".into()),
                    planning_completed: 1,
                    planning_completed_at: Some("2026-12-06T12:00:00Z".into()),
                }),
            ] {
                let (_home, store, task) = test_fixture::store_with_task();
                let edits = WorkEdit::for_target(task.as_str(), &[value]);
                store.set_work_attended(&task, true, None).unwrap();
                let conn = store.conn.lock().unwrap();
                conn.set_db_config(
                    rusqlite::config::DbConfig::SQLITE_DBCONFIG_TRIGGER_EQP,
                    true,
                )
                .unwrap();
                conn.execute(
                    "UPDATE work_local SET paused_at=5,paused_by='{}',stopping_sessions='[]',
                     completion_request=6,completion_error='merge required' WHERE work_id=?1",
                    [task.as_str()],
                )
                .unwrap();
                drop(conn);
                let mut traced = crate::query_plans::assert_no_empty_writes(&store, || {
                    crate::query_plans::statements(&store, || {
                        let mut conn = store.conn.lock().unwrap();
                        let tx = conn.transaction().unwrap();
                        assert!(write(&tx, &edits).unwrap());
                        tx.commit().unwrap();
                    })
                });
                traced.retain(|sql| sql.starts_with("UPDATE tasks"));
                assert!(!traced.is_empty());
                let scans = crate::query_plans::growing_scans(&store, &traced);
                assert!(scans.is_empty(), "{scans:#?}");
                assert!(!store
                    .conn
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM work_local WHERE work_id=?1)",
                        [task.as_str()],
                        |r| r.get::<_, bool>(0)
                    )
                    .unwrap());
            }
        }
    }

    #[test]
    fn finished_work_hides_its_run_and_checkpoint_until_reopened() {
        use crate::work::edit::WorkEdit;
        use loopflow_model::durable::WorkRef;
        use loopflow_model::plan::{Disposition, WorkValue};

        let home = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&home.path().join("store.db")).unwrap();
        let repo = test_fixture::repository(&store, "/repo");
        let finish_from_tracker = |task: &WorkId, value| {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            super::super::planning_write::tracker(
                &tx,
                &WorkEdit::for_target(task.as_str(), &[value]),
            )
            .unwrap();
            tx.commit().unwrap();
        };

        let arrival = serde_json::json!({"id": LfProcessId::new()}).to_string();
        let machine = MachineId::from_raw("home_reopen");
        for how in ["complete", "abandon", "delete", "tracker"] {
            let task = WorkId::new();
            let run = RunId::new();
            {
                let conn = store.conn.lock().unwrap();
                conn.execute(
                    "INSERT INTO tasks(id,repository_id,created_at,updated_at,issue_identifier,issue_title)
                     VALUES(?1,?2,1,1,?3,?3)",
                    params![task.as_str(), repo.as_str(), how],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO task_ownership(id,task_id,kind,person,machine_id,at,written_here)
                     VALUES(?1,?2,'claim','Jack',?3,1,1)",
                    params![
                        loopflow_model::durable::OwnershipEntryId::new().as_str(),
                        task.as_str(),
                        machine.as_str()
                    ],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO runs(run_id,task_id,graph,step,updated_at) VALUES(?1,?2,'{}','ship-review',2)",
                    params![run.as_str(), task.as_str()],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
                     VALUES(?1,2,'checkpoint',1,?2)",
                    params![run.as_str(), arrival],
                )
                .unwrap();
            }
            store.set_work_attended(&task, true, None).unwrap();
            let waiting = || {
                store
                    .waiting_checkpoints()
                    .unwrap()
                    .into_iter()
                    .find(|checkpoint| checkpoint.work_id.as_ref() == Some(&task))
            };
            let checkpoint = waiting().unwrap();
            let answer = |stop: &Checkpoint| {
                store.answer_checkpoint(
                    &stop.run_step_id,
                    Some(stop.generation),
                    ArrivalAnswer {
                        value: CONTINUE,
                        from: &machine,
                        by: None,
                        comment: None,
                    },
                    &InitialRun::At("next".into()),
                )
            };
            let stale = || {
                assert!(
                    matches!(answer(&checkpoint), Err(StoreError::Stale(_))),
                    "{how}"
                )
            };
            assert!(store.require_new_run(&task).is_err());

            match how {
                "complete" => {
                    let task = store.task(&task).unwrap().unwrap();
                    store.complete_task_now(&task, None, None).unwrap();
                }
                "abandon" => {
                    store
                        .abandon(&WorkRef::Task(task.clone()), "finished")
                        .unwrap();
                }
                "delete" => finish_from_tracker(&task, WorkValue::TaskDeletedAt(Some(20))),
                "tracker" => finish_from_tracker(
                    &task,
                    WorkValue::Disposition(Disposition {
                        planning_state: Some("completed".into()),
                        planning_completed: 1,
                        planning_completed_at: Some("2026-12-06T12:00:00Z".into()),
                    }),
                ),
                _ => unreachable!(),
            }

            assert!(store.task_open_at(&task).unwrap().is_none(), "{how}");
            assert!(
                !store
                    .machine_facts(&[])
                    .unwrap()
                    .works
                    .iter()
                    .any(|w| w.work == task),
                "{how}"
            );
            assert!(waiting().is_none(), "{how}");
            store.require_new_run(&task).unwrap();
            let ended = store.run(&run).unwrap().unwrap();
            assert!(matches!(ended.header.position, RunPosition::Ended), "{how}");
            assert!(ended.steps[0].ended_at.is_some(), "{how}");
            assert_eq!(ended.steps[0].id, checkpoint.run_step_id, "{how}");

            stale();
            if how != "delete" {
                let reopened = store.reopen_task(&task, None).unwrap();
                assert_eq!(reopened.state.as_deref(), Some("started"));
                let restored = waiting().expect("the reopened Run should wait");
                assert_ne!(restored.run_step_id, checkpoint.run_step_id, "{how}");
                assert_eq!(restored.generation, 2, "{how}");
                stale();
                assert!(store.require_new_run(&task).is_err());
                let RunPosition::Primary(primary) =
                    store.run(&run).unwrap().unwrap().header.position
                else {
                    panic!("reopened Run should be primary ({how})");
                };
                assert_eq!(primary.step, "ship-review");
                assert!(store.task_open_at(&task).unwrap().is_none());
                assert!(
                    matches!(
                        answer(&restored).unwrap(),
                        CheckpointReplyResult::Accepted { .. }
                    ),
                    "{how}"
                );
                assert!(waiting().is_none(), "{how}");
            }
        }
    }

    #[test]
    fn reopening_work_does_not_restore_a_checkpoint_skipped_before_completion() {
        let (_home, store, work) = test_fixture::unowned_task();
        let db = store.conn.lock().unwrap();
        db.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_TRIGGER_EQP,
            true,
        )
        .unwrap();
        db.execute(
            "INSERT INTO runs(task_id,graph,step,updated_at) VALUES(?1,'{}','review',1)",
            [work.as_str()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
             SELECT run_id,1,'checkpoint',1,'{}' FROM primary_runs WHERE task_id=?1",
            [work.as_str()],
        )
        .unwrap();
        drop(db);

        assert!(store.set_task_graph_step(&work, "next").unwrap());
        let task = store.task(&work).unwrap().unwrap();
        store.complete_task_now(&task, None, None).unwrap();
        let mut traced = crate::query_plans::statements(&store, || {
            store.reopen_task(&work, None).unwrap();
        });
        traced.retain(|sql| sql.starts_with("UPDATE tasks"));
        assert!(
            !traced.is_empty(),
            "observe the write that fires the reopen trigger"
        );
        let scans = crate::query_plans::growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:#?}");
        assert!(store.waiting_checkpoints().unwrap().is_empty());
        assert_eq!(store.task_graph_row(&work).unwrap().unwrap().step, "next");
    }

    fn park_review(store: &SqliteStore, task: &WorkId, replace: bool) -> Checkpoint {
        {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            admit_in(&tx, task, "{}", "review", replace).unwrap();
            let payload = serde_json::json!({"id": LfProcessId::new()});
            park_in(&tx, task, &payload.to_string()).unwrap();
            tx.commit().unwrap();
        }
        store.waiting_checkpoints().unwrap().pop().unwrap()
    }

    fn reopen_review(store: &SqliteStore, task: &WorkId) -> Checkpoint {
        let row = store.task(task).unwrap().unwrap();
        store.complete_task_now(&row, None, None).unwrap();
        store.reopen_task(task, None).unwrap();
        store.waiting_checkpoints().unwrap().pop().unwrap()
    }

    #[test]
    fn checkpoint_keeps_only_its_producers_page_across_reopen() {
        for expected in [Some("review.html"), None] {
            let (_home, store, task) = test_fixture::unowned_task();
            let attempt = LfProcessId::new();
            let producer = LfProcessId::new();
            {
                let mut db = store.conn.lock().unwrap();
                let tx = db.transaction().unwrap();
                admit_in(&tx, &task, "{}", "review", false).unwrap();
                tx.execute(
                    "INSERT INTO run_attempts(lf_process_id,run_id,graph,compiled,started_at,cwd)
                     SELECT ?1,run_id,'proof','{}',1,'/checkout' FROM primary_runs WHERE task_id=?2",
                    params![attempt, task.as_str()],
                )
                .unwrap();
                for (node, step, page) in [
                    (0, LfProcessId::new(), Some("earlier.html")),
                    (1, producer.clone(), expected),
                ] {
                    tx.execute(
                        "INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at,ended_at,page_path)
                         SELECT run_id,?1,?2,?3,'[]',1,2,?4 FROM run_attempts WHERE lf_process_id=?1",
                        params![attempt, step, node, page],
                    ).unwrap();
                }
                let payload =
                    serde_json::json!({"id": LfProcessId::new(), "cursor":{"producer":producer}});
                park_in(&tx, &task, &payload.to_string()).unwrap();
                tx.commit().unwrap();
            }
            assert_eq!(store.open_step_checkout(&producer).unwrap(), None);
            store.record_step_page(&producer, "late.html").unwrap();
            assert_eq!(
                store.step_page_path(&producer).unwrap().as_deref(),
                expected
            );
            assert_eq!(
                store.waiting_checkpoints().unwrap()[0].page_path.as_deref(),
                expected
            );
            assert_eq!(reopen_review(&store, &task).page_path.as_deref(), expected);
        }
    }

    #[test]
    fn repro_5e_a_reopened_checkpoint_keeps_run_generation_addresses_distinct() {
        let (_home, store, task) = test_fixture::unowned_task();
        let first = park_review(&store, &task, false);
        assert_eq!(first.page_path, None);
        store.set_task_graph_step(&task, "next").unwrap();
        let second = park_review(&store, &task, false);
        let restored = reopen_review(&store, &task);
        let run = CheckpointScope::Run(&first.run_id);
        let work = CheckpointScope::Work(first.work_id.as_ref().unwrap());
        let history = store.run(&first.run_id).unwrap().unwrap();
        let rows: Vec<_> = history
            .steps
            .into_iter()
            .map(|step| {
                let Some(RecordedStop::Checkpoint { checkpoint, .. }) = step.stop else {
                    panic!("expected a checkpoint");
                };
                (checkpoint.generation, step.ended_at.is_none())
            })
            .collect();
        assert_eq!(rows, [(1, false), (2, false), (3, true)]);
        assert_eq!(
            store.checkpoint_step(run, 4).unwrap(),
            CheckpointLookup::NotFound
        );
        let again = reopen_review(&store, &task);
        for (n, checkpoint) in [(1, &first), (2, &second), (3, &restored), (4, &again)] {
            for scope in [run, work] {
                assert_eq!(
                    store.checkpoint_step(scope, n).unwrap(),
                    CheckpointLookup::Unique {
                        step: checkpoint.run_step_id.clone(),
                        work: checkpoint.work_id.clone().unwrap()
                    }
                );
            }
        }
        let statements = crate::query_plans::statements(&store, || {
            let next = park_review(&store, &task, true);
            assert_ne!(next.run_id, first.run_id);
            assert_eq!(next.generation, 5);
            assert!(store
                .reply_command(&task, &next.run_step_id, next.generation)
                .unwrap()
                .ends_with(" --generation 5"));
            assert_eq!(
                store.checkpoint_step(run, 5).unwrap(),
                CheckpointLookup::NotFound
            );
            assert_eq!(
                store.checkpoint_step(work, 1).unwrap(),
                CheckpointLookup::Unique {
                    step: first.run_step_id.clone(),
                    work: first.work_id.clone().unwrap()
                }
            );
        });
        let scans = crate::query_plans::growing_scans(&store, &statements);
        assert!(scans.is_empty(), "{scans:#?}");
    }

    #[test]
    fn upgrading_keeps_duplicate_stops_and_issues_a_fresh_generation_on_reopen() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("db");
        let conn = Connection::open(&path).unwrap();
        let slug = "fresh_reopened_checkpoint_generation";
        let task = WorkId::new();
        let run = RunId::new();
        let answered = RunStepId::new();
        let from = MachineId::new();
        apply_before_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );
        // Let the previous trigger create the duplicate.
        let repo = "repo_11111111111111111111111111111111";
        conn.execute_batch(&format!(
            "INSERT INTO repository_plans(id,repo,selected) VALUES('{repo}','/repo',1);
             INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,created_at,updated_at)
             VALUES('{task}','{repo}','T-1','Review',1,1);
             INSERT INTO runs(run_id,task_id,graph,step,updated_at)
             VALUES('{run}','{task}','{{}}','review',1);
             INSERT INTO run_steps(id,run_id,started_at,ended_at,stop_kind,stop_generation,stop_payload,
                                   answered_at,answered_value,answered_from)
             VALUES('{answered}','{run}',1,2,'checkpoint',1,'{{}}',2,'iterate','{from}');
             INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
             VALUES('{run}',3,'checkpoint',2,'{{}}');
             UPDATE tasks SET abandoned_at=4 WHERE id='{task}';
             UPDATE tasks SET abandoned_at=NULL WHERE id='{task}';"
        )).unwrap();
        let open: String = conn
            .query_row("SELECT id FROM run_steps WHERE ended_at IS NULL", [], |r| {
                r.get(0)
            })
            .unwrap();
        upgrade_from_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );
        drop(conn);
        let store = test_fixture::open(&path).unwrap();
        let scope = CheckpointScope::Run(&run);
        let waiting = store.waiting_checkpoints().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].run_step_id.as_str(), open);
        assert_eq!(
            store.checkpoint_step(scope, 1).unwrap(),
            CheckpointLookup::Ambiguous {
                run: run.clone(),
                open: Some(waiting[0].run_step_id.clone())
            }
        );
        let CheckpointReading::Answered(receipt) =
            store.checkpoint(&answered, Some(1), None).unwrap()
        else {
            panic!("lost the old answer");
        };
        assert_eq!(receipt.answered_at, UnixSeconds(2));
        assert_eq!(receipt.answered_value, "iterate");
        assert_eq!(receipt.answered_from, from);
        assert_eq!(reopen_review(&store, &task).generation, 3);
        assert_eq!(
            store.checkpoint_step(scope, 1).unwrap(),
            CheckpointLookup::Ambiguous {
                run: run.clone(),
                open: None
            }
        );
    }

    #[test]
    fn stale_replies_cannot_win_a_race_with_the_restored_step() {
        for historical in [false, true] {
            let (home, store, task) = test_fixture::unowned_task();
            let first = park_review(&store, &task, false);
            let answer = |store: &SqliteStore, stop: &Checkpoint| {
                store.answer_checkpoint(
                    &stop.run_step_id,
                    Some(stop.generation),
                    ArrivalAnswer {
                        value: CONTINUE,
                        from: &MachineId::new(),
                        by: None,
                        comment: None,
                    },
                    &InitialRun::At("next".into()),
                )
            };
            let CheckpointReplyResult::Accepted { answer: receipt } =
                answer(&store, &first).unwrap()
            else {
                panic!("first answer must advance");
            };
            let closed = park_review(&store, &task, false);
            let current = if historical {
                let conn = store.conn.lock().unwrap();
                close_stop_in(&conn, &task).unwrap();
                conn.execute(
                    "INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload)
                     SELECT run_id,3,stop_kind,1,stop_payload FROM run_steps WHERE id=?1",
                    [closed.run_step_id.as_str()],
                ).unwrap();
                drop(conn);
                store.waiting_checkpoints().unwrap().pop().unwrap()
            } else {
                reopen_review(&store, &task)
            };
            let wrong_generation = Checkpoint {
                generation: 2,
                ..current.clone()
            };
            let peers = std::array::from_fn::<_, 4, _>(|_| {
                test_fixture::open(&home.path().join("db")).unwrap()
            });
            let barrier = std::sync::Barrier::new(5);
            let race = |db: &SqliteStore, request: &Checkpoint| {
                barrier.wait();
                answer(db, request)
            };
            std::thread::scope(|threads| {
                let replay = threads.spawn(|| race(&peers[0], &first));
                let stale = threads.spawn(|| race(&peers[1], &closed));
                let wrong = threads.spawn(|| race(&peers[2], &wrong_generation));
                let other = threads.spawn(|| race(&peers[3], &current));
                let result = race(&store, &current).unwrap();
                let second = other.join().unwrap().unwrap();
                assert_eq!(
                    replay.join().unwrap().unwrap(),
                    CheckpointReplyResult::AlreadyAnswered { answer: receipt }
                );
                assert!(matches!(stale.join().unwrap(), Err(StoreError::Stale(_))));
                assert!(matches!(wrong.join().unwrap(), Err(StoreError::Stale(_))));
                use CheckpointReplyResult::{Accepted, AlreadyAnswered};
                let winner = match (result, second) {
                    (Accepted { answer }, AlreadyAnswered { answer: replay })
                    | (AlreadyAnswered { answer: replay }, Accepted { answer }) => {
                        assert_eq!(answer, replay);
                        answer
                    }
                    results => panic!("expected one advance: {results:?}"),
                };
                assert_eq!(winner.run_step_id, current.run_step_id);
                assert_eq!(
                    answer(&store, &current).unwrap(),
                    AlreadyAnswered { answer: winner }
                );
            });
            assert!(store.waiting_checkpoints().unwrap().is_empty());
        }
    }

    #[test]
    fn primary_external_wait_is_a_step_without_a_checkpoint() {
        let (_home, store, work) = test_fixture::unowned_task();
        let run = RunId::new();
        let session = LfSessionId::from("session_00000000000000000000000000000001");
        let previous = RunStepId::new();
        let waiting = RunStepId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO runs(run_id,task_id,graph,step,updated_at) VALUES(?1,?2,'{}','wait',2)",
                params![run.as_str(), work.as_str()],
            ).unwrap();
            conn.execute(
                "INSERT INTO run_steps(id,run_id,session_id,started_at,ended_at,stop_kind,stop_generation,stop_payload)
                 VALUES(?1,?3,?4,1,2,'external_wait',1,'{}'),(?2,?3,?4,2,NULL,'external_wait',1,'{}')",
                params![previous.as_str(), waiting.as_str(), run.as_str(), session.as_str()],
            ).unwrap();
            let has_breakpoint: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('primary_runs') WHERE name='breakpoint')",
                [], |row| row.get(0),
            ).unwrap();
            assert!(!has_breakpoint);
            let checkpoint: Option<String> = conn
                .query_row(
                    "SELECT checkpoint FROM primary_runs WHERE run_id=?1",
                    [run.as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(checkpoint, None);
        }
        assert!(store.waiting_checkpoints().unwrap().is_empty());
        let record = store.run(&run).unwrap().unwrap();
        assert!(
            matches!(record.header.position, RunPosition::Primary(primary) if primary.external_wait)
        );
        assert!(matches!(
            record.steps[1].stop,
            Some(RecordedStop::ExternalWait)
        ));
        let traced = crate::query_plans::assert_no_empty_writes(&store, || {
            crate::query_plans::statements(&store, || {
                assert_eq!(
                    store.session_run_step(&session).unwrap(),
                    Some((run, waiting))
                );
                assert_eq!(
                    store
                        .session_run_step(&LfSessionId::from("missing"))
                        .unwrap(),
                    None
                );
            })
        });
        let scans = crate::query_plans::growing_scans(&store, &traced);
        assert!(scans.is_empty(), "{scans:#?}");
    }

    #[test]
    fn finished_work_refuses_late_attempt_arrival_and_distinguishes_supersession() {
        use rusqlite::config::DbConfig::SQLITE_DBCONFIG_TRIGGER_EQP;

        let (_home, store, task) = test_fixture::unowned_task();
        let run = RunId::new();
        let process = LfProcessId::new();
        {
            let conn = store.conn.lock().unwrap();
            conn.set_db_config(SQLITE_DBCONFIG_TRIGGER_EQP, true)
                .unwrap();
            conn.execute(
                "INSERT INTO runs(run_id,task_id,graph,step,updated_at,run_start,lf_process_id)
                 VALUES(?1,?2,'{}','start',2,'{}',?3)",
                params![run.as_str(), task.as_str(), process.as_str()],
            )
            .unwrap();
        }
        let sql = crate::query_plans::statements(&store, || {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE tasks SET planning_state='completed' WHERE id=?1",
                    [task.as_str()],
                )
                .unwrap();
            let record = store.run(&run).unwrap().unwrap();
            assert!(matches!(record.header.position, RunPosition::Ended));
        });
        let scans = crate::query_plans::growing_scans(&store, &sql);
        assert!(scans.is_empty(), "{scans:#?}");
        let late = test_fixture::breakpoint_handoff("{}".into(), "Late review");
        assert!(store
            .arrive_task_graph(&task, &process, "review", Some(late))
            .unwrap()
            .is_none());
        store
            .arrive_task_graph(&task, &process, "end", None)
            .unwrap();
        assert!(store.task_completion_pending(&task).unwrap().is_none());
        assert_eq!(
            store
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT lf_process_id,step FROM runs WHERE run_id=?1",
                    [run.as_str()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .unwrap(),
            (process.to_string(), "start".into())
        );

        // A newer primary, even naturally ended and written in the same
        // second, wins over the ended Run when the Work reopens.
        let next = RunId::new();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs(run_id,task_id,graph,step,updated_at) VALUES(?1,?2,'{}','end',2)",
                params![next.as_str(), task.as_str()],
            )
            .unwrap();
        assert!(matches!(
            store.run(&run).unwrap().unwrap().header.position,
            RunPosition::Replaced(current) if current == next
        ));
        store.reopen_task(&task, None).unwrap();
        assert_eq!(store.task_graph_row(&task).unwrap().unwrap().run_id, next);
        assert!(matches!(
            store.run(&run).unwrap().unwrap().header.position,
            RunPosition::Replaced(current) if current == next
        ));
    }

    /// Demo step 2's routing: a closed child's checkpoint is the open parent
    /// Session's until the person opens the child.
    #[test]
    fn a_closed_works_checkpoint_goes_to_its_open_parents_session() {
        let home = tempfile::tempdir().unwrap();
        let store = test_fixture::open(&home.path().join("store.db")).unwrap();
        store.test_session("parent-session", &crate::session_record::new_artifact_key());
        let [parent, child] = [WorkId::new(), WorkId::new()];
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO repository_plans(id,repo,selected) VALUES('repo_00000000000040008000000000000001','/repo',1);
                 INSERT INTO tasks(id,repository_id,issue_identifier,created_at)
                 VALUES('{parent}','repo_00000000000040008000000000000001','P-1',1);
                 INSERT INTO tasks(id,repository_id,issue_identifier,created_at,parent_task_id)
                 VALUES('{child}','repo_00000000000040008000000000000001','P-2',1,'{parent}');
                 INSERT INTO task_primary_sessions(task_id,session_id) VALUES('{parent}','parent-session');
                 UPDATE agent_sessions SET task_id='{parent}',interactive=1 WHERE id='parent-session';
                 INSERT INTO runs(run_id,task_id,graph,step,updated_at,replaced_at)
                 VALUES('run_old','{child}','{{}}','review',1,2),('run_1','{child}','{{}}','review',2,NULL);
                 INSERT INTO run_steps(run_id,started_at,ended_at,stop_kind,stop_generation,stop_payload)
                 VALUES('run_old',1,2,'checkpoint',1,'{{}}');
                 INSERT INTO run_steps(id,run_id,started_at,stop_kind,stop_generation,stop_payload)
                 VALUES('step_00000000000000000000000000000001','run_1',2,'checkpoint',1,'{{}}');"
            ))
            .unwrap();
        let stop = store.waiting_checkpoints().unwrap().pop().unwrap();
        assert_eq!(
            store
                .checkpoint_step(CheckpointScope::Run(&stop.run_id), 1)
                .unwrap(),
            CheckpointLookup::Unique {
                step: stop.run_step_id.clone(),
                work: stop.work_id.clone().unwrap()
            }
        );
        assert_eq!(
            store
                .checkpoint_step(CheckpointScope::Work(stop.work_id.as_ref().unwrap()), 1)
                .unwrap(),
            CheckpointLookup::Ambiguous {
                run: stop.run_id.clone(),
                open: Some(stop.run_step_id.clone())
            }
        );
        let set_open = |work: &WorkId, open: bool| {
            store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO work_local(work_id,open_at) VALUES(?1,?2)
                 ON CONFLICT(work_id) DO UPDATE SET open_at=excluded.open_at",
                    params![work.as_str(), open.then_some(5)],
                )
                .unwrap();
        };
        let addressee = || {
            let waiting = store.waiting_checkpoints().unwrap();
            assert_eq!(waiting.len(), 1);
            assert_eq!(
                waiting[0].work_id.as_ref().map(WorkId::as_str),
                Some(child.as_str())
            );
            assert_eq!(waiting[0].question, "review");
            waiting[0].addressee.clone()
        };
        assert_eq!(
            addressee(),
            CheckpointParty::Person,
            "no open ancestor asks the person"
        );
        let session = LfSessionId::from("parent-session".to_owned());
        let notices = || {
            store
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM steers WHERE session_id='parent-session'
                       AND source='checkpoint:step_00000000000000000000000000000001'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
        };
        assert_eq!(store.save_checkpoint_notices(&session).unwrap(), 0);
        set_open(&parent, true);
        let parent_session = CheckpointParty::Session {
            session_id: session.clone(),
        };
        assert_eq!(addressee(), parent_session);
        assert_eq!(store.save_dormant_checkpoint_notices().unwrap(), 0);
        crate::test_fixture::start_steer_session(&store, &session);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET agent_pid=NULL,agent_os_started_at=NULL,
             agent_ended_at=6,idle_stopped_at=6 WHERE id=?1",
                [&session],
            )
            .unwrap();
        assert_eq!(
            addressee(),
            parent_session,
            "idle shutdown keeps the address"
        );
        assert_eq!(store.save_dormant_checkpoint_notices().unwrap(), 1);
        assert_eq!(store.save_dormant_checkpoint_notices().unwrap(), 0);
        assert_eq!(store.save_checkpoint_notices(&session).unwrap(), 0);
        let wakes = store.read_steer_wakes().unwrap();
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].session, session.as_str());
        assert_eq!(wakes[0].identity, None);
        assert_eq!(notices(), 1, "the parent Session is told once");
        let notice = store
            .steer_by_source(
                &format!("checkpoint:{}", stop.run_step_id),
                &format!("1:{session}"),
            )
            .unwrap()
            .unwrap();
        assert!(notice
            .text
            .contains(&format!("lf run {} --generation 1", stop.run_step_id)));
        set_open(&child, true);
        assert_eq!(
            addressee(),
            CheckpointParty::Person,
            "the person opened the child"
        );
        set_open(&child, false);
        assert_eq!(addressee(), parent_session);
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET completed_at=9 WHERE id='parent-session'",
                [],
            )
            .unwrap();
        assert_eq!(
            addressee(),
            CheckpointParty::Person,
            "an ended Session answers nothing"
        );
        let mut statements = Vec::new();
        crate::query_plans::assert_no_empty_writes(&store, || {
            statements = crate::query_plans::statements(&store, || {
                store.waiting_checkpoints().unwrap();
            });
        });
        let scans = crate::query_plans::growing_scans(&store, &statements);
        assert!(scans.is_empty(), "{scans:#?}");
        // A Machine last analyzed with one primary and no waiting stops can
        // have many primaries by the time a Session asks who needs an answer.
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE sqlite_stat1 SET stat='1 1' WHERE idx='runs_standing_work';
             UPDATE sqlite_stat1 SET stat='0 0' WHERE idx='run_steps_open_stops';
             ANALYZE sqlite_schema;",
            )
            .unwrap();
        let scans = crate::query_plans::growing_scans(&store, &statements);
        assert!(scans.is_empty(), "{scans:#?}");
    }

    #[test]
    fn migrated_checkpoint_replies_advance_once_and_keep_quota_recovery() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("store.db");
        let task = WorkId::new();
        let run = RunId::new();
        let workspace = WorkspaceId::new();
        let arrival = LfProcessId::new();
        let old_attempt = LfProcessId::new();
        let old_step = LfProcessId::new();
        let graph = CompiledGraph {
            name: "proof".into(),
            steps: vec![],
        };
        let compiled = serde_json::to_string(&graph).unwrap();
        let conn = Connection::open(&path).unwrap();
        let slug = "single_writer_run_session_steer_move";
        apply_before_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );
        let repo = "repo_11111111111111111111111111111111";
        conn.execute(
            "INSERT INTO repository_plans(id,repo,selected) VALUES(?1,'/repo',1)",
            [repo],
        )
        .unwrap();
        conn.execute("INSERT INTO tasks(id,repository_id,issue_identifier,created_at) VALUES(?1,?2,'PROOF-1',1)",
            params![task.as_str(), repo]).unwrap();
        conn.execute(
            "INSERT INTO workspaces(id,work_id,repo_id,path) VALUES(?1,?2,?3,'/repo/proof')",
            params![workspace.as_str(), task.as_str(), repo],
        )
        .unwrap();
        let parked =
            serde_json::json!({"id":arrival,"graph_process":old_attempt,"cursor":{"index":1}})
                .to_string();
        conn.execute("INSERT INTO task_graphs(task_id,run_id,graph,step,updated_at,breakpoint) VALUES(?1,?2,?3,'review',3,?4)",
            params![task.as_str(),run.as_str(),compiled,parked]).unwrap();
        conn.execute("INSERT INTO graph_processes(lf_process_id,graph,compiled,task_id,started_at,ended_at,parked,task_carrier_id)
            VALUES(?1,'proof',?2,?3,1,3,'{\"name\":\"review\"}',?4)",
            params![old_attempt,compiled,task.as_str(),arrival]).unwrap();
        conn.execute("INSERT INTO graph_process_steps(graph_lf_process_id,lf_process_id,node,iterations,started_at,ended_at)
            VALUES(?1,?2,0,'[]',1,2)", params![old_attempt,old_step]).unwrap();
        conn.execute(
            "INSERT INTO agent_limit_recoveries(lf_process_id,provider,reason,updated_at)
            VALUES(?1,'codex','released limit',2)",
            [&old_step],
        )
        .unwrap();
        upgrade_from_migration(
            &test_fixture::observers(),
            &test_fixture::build(),
            &conn,
            slug,
        );

        let stop: String = conn
            .query_row(
                "SELECT s.id FROM run_steps s JOIN runs r USING(run_id)
             WHERE s.run_id=?1 AND s.stop_kind='checkpoint' AND s.stop_generation=1
               AND s.ended_at IS NULL AND r.workspace_id=?2",
                params![run.as_str(), workspace.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let stop = RunStepId::parse(&stop).unwrap();
        let unbound = RunStepId::new();
        conn.execute_batch(
            "INSERT INTO runs(run_id,is_primary,graph,step,updated_at)
             VALUES('unbound',0,'{}','end',1);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_steps(id,run_id,started_at,ended_at,stop_kind,stop_generation,stop_payload)
             VALUES(?1,'unbound',1,2,'external_wait',1,'{}')",
            [unbound.as_str()],
        )
        .unwrap();
        let store = test_fixture::open(&path).unwrap();
        assert!(matches!(
            store.checkpoint(&unbound, Some(1), None),
            Err(StoreError::Stale(_))
        ));
        assert!(
            !store.has_unfinished_execution().unwrap(),
            "a checkpoint is not a live process"
        );
        let waiting = store.waiting_checkpoints().unwrap();
        assert_eq!(
            waiting
                .iter()
                .map(|w| (
                    w.work_id.as_ref().map(WorkId::as_str),
                    &w.run_step_id,
                    &w.addressee
                ))
                .collect::<Vec<_>>(),
            [(Some(task.as_str()), &stop, &CheckpointParty::Person)],
            "the migrated parked Task waits for the person"
        );
        assert!(
            matches!(store.require_new_run(&task), Err(StoreError::Stale(message)) if message.contains(run.as_str()))
        );
        assert_eq!(
            store
                .agent_limit_recovery(&old_step)
                .unwrap()
                .unwrap()
                .reason,
            "released limit"
        );

        let comment = |value: &str| loopflow_model::comment::TaskComment {
            id: uuid::Uuid::new_v4().to_string(),
            body: format!("{value}\n<!-- loopflow-breakpoint:{arrival} -->"),
            author: loopflow_model::comment::TaskCommentAuthor::Person { name: None },
            created_at: Some("2026-12-31T00:00:00Z".into()),
        };
        let start = ExecutionStart::reserved(4);
        let prepare = |id: &LfProcessId| InitialRun::Attempt {
            cursor: r#"{"index":2}"#.into(),
            launch: Box::new(test_fixture::graph_launch(id, "proof")),
        };
        let reply = |store: &SqliteStore,
                     generation,
                     value: &str,
                     from: &MachineId,
                     process: &LfProcessId| {
            store.answer_checkpoint(
                &stop,
                generation,
                ArrivalAnswer {
                    value,
                    from,
                    by: None,
                    comment: Some(&comment(value)),
                },
                &prepare(process),
            )
        };
        assert!(matches!(
            reply(
                &store,
                Some(2),
                "stale",
                &MachineId::new(),
                &LfProcessId::new()
            ),
            Err(StoreError::Stale(_))
        ));

        let [first, second] = [LfProcessId::new(), LfProcessId::new()];
        let [laptop, mini] = [MachineId::new(), MachineId::new()];
        let other = test_fixture::open(&path).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let attempt = |store: &SqliteStore,
                       generation,
                       value: &str,
                       from: &MachineId,
                       process: &LfProcessId| {
            barrier.wait();
            let mut result = None;
            let statements = crate::query_plans::statements(store, || {
                result = Some(reply(store, generation, value, from, process).unwrap());
            });
            (result.unwrap(), statements)
        };
        let ((left, left_sql), (right, right_sql)) = std::thread::scope(|scope| {
            let child = scope.spawn(|| attempt(&other, None, "revise", &mini, &second));
            (
                attempt(&store, Some(1), "ship", &laptop, &first),
                child.join().unwrap(),
            )
        });
        let (answer, expected, winner, loser) = match (left, right) {
            (
                CheckpointReplyResult::Accepted { answer },
                CheckpointReplyResult::AlreadyAnswered { answer: expected },
            ) => {
                assert_eq!(
                    (answer.answered_from.clone(), answer.answered_value.as_str()),
                    (laptop, "ship")
                );
                (answer, expected, first, second)
            }
            (
                CheckpointReplyResult::AlreadyAnswered { answer: expected },
                CheckpointReplyResult::Accepted { answer },
            ) => {
                assert_eq!(
                    (answer.answered_from.clone(), answer.answered_value.as_str()),
                    (mini, "revise")
                );
                (answer, expected, second, first)
            }
            results => panic!("exactly one caller must advance: {results:?}"),
        };
        assert_eq!(answer, expected);
        let comments = crate::sqlite::read_work_replies_at(&path, &task).unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(
            comments[0].lines().next(),
            Some(answer.answered_value.as_str())
        );
        assert_eq!(answer.answered_by, CheckpointParty::Person);
        let scans = crate::query_plans::growing_scans(&store, &[left_sql, right_sql].concat());
        assert!(scans.is_empty(), "{scans:#?}");
        let saved = store.task_graph_row(&task).unwrap().unwrap();
        assert_eq!(saved.run_id, run);
        assert!(saved.breakpoint.is_none());
        let (cursor, process) = saved.run.unwrap();
        assert_eq!((cursor.as_str(), &process), (r#"{"index":2}"#, &winner));
        crate::query_plans::assert_no_empty_writes(&store, || {
            assert_eq!(
                reply(&store, Some(1), "replayed", &MachineId::new(), &loser).unwrap(),
                CheckpointReplyResult::AlreadyAnswered { answer }
            );
        });

        assert!(store.run_id_for_attempt(&loser).unwrap().is_none());
        assert_eq!(saved.latest_attempt.unwrap().id, winner);
        let next_step = LfProcessId::new();
        store
            .record_graph_step(
                &winner,
                &next_step,
                &GraphPosition {
                    key: 1,
                    iterations: vec![],
                },
                &start,
            )
            .unwrap();
        store
            .record_agent_limit_recovery(&next_step, "codex", "new limit", Some(50), None)
            .unwrap();
        assert_eq!(
            store
                .agent_limit_recovery(&next_step)
                .unwrap()
                .unwrap()
                .retry_at,
            Some(50)
        );
        let linked: String = conn.query_row(
            "SELECT s.run_id FROM run_steps s JOIN run_attempts a ON a.lf_process_id=s.graph_lf_process_id
             WHERE s.lf_process_id=?1 AND s.run_id=a.run_id", [&next_step], |row| row.get(0)).unwrap();
        assert_eq!(linked, run.as_str());
        let legacy: (i64, i64, i64) = conn.query_row(
            "SELECT (SELECT count(*) FROM task_graphs WHERE breakpoint IS NOT NULL),
                    (SELECT count(*) FROM graph_processes), (SELECT count(*) FROM graph_process_steps)",
            [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap();
        assert_eq!(legacy, (1, 1, 1));
        let broken_key: Option<String> = conn
            .query_row("PRAGMA foreign_key_check", [], |row| row.get(0))
            .optional()
            .unwrap();
        assert!(broken_key.is_none(), "{broken_key:?}");
    }
}
