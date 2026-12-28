//! Provider turns in `history.turns`: one row from dispatch to end. A turn
//! keeps its first completion. Usage and the final answer can advance as the
//! provider resumes the same turn.

use std::collections::HashMap;

use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::Value;

use crate::session::{RecordedUsage, SessionTurnOrigin, Turn, TurnContext};
use crate::{StoreError, StoreResult};
use loopflow_model::chat::types::TurnUsage;
use loopflow_model::id::{AgentSessionId, LfProcessId};

use super::SqliteStore;

/// The columns [`read_turn`] reads, each named under `alias`.
pub(crate) fn turn_columns(alias: &str) -> String {
    [
        "id",
        "session_id",
        "provider_thread",
        "provider_turn",
        "captured_event",
        "lf_process_id",
        "agent_process_id",
        "task_id",
        "wave_id",
        "project_id",
        "repository",
        "skill",
        "graph",
        "step",
        "started_at",
        "ended_at",
        "status",
        "duration_ms",
        "error",
        "provider",
        "model",
        "usage_at",
        "usage_final",
        "usage_partial",
        "input_tokens",
        "cached_input_tokens",
        "cache_write_tokens",
        "output_tokens",
        "reasoning_tokens",
        "total_input_tokens",
        "peak_input_tokens",
        "context_window_tokens",
        "cost_usd",
        "first_request_tokens",
        "peak_request_tokens",
        "tool_results",
        "tool_output_tokens",
        "compactions",
        "compaction_tokens",
    ]
    .map(|column| format!("{alias}.{column}"))
    .join(",")
}

/// One turn from a row selected with [`turn_columns`].
pub(crate) fn read_turn(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoreResult<Turn>> {
    let count = |index: usize| -> rusqlite::Result<Option<u64>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(|count| count as u64))
    };
    let usage_at: Option<i64> = row.get(21)?;
    let usage = match usage_at {
        Some(observed_at) => Some(RecordedUsage {
            observed_at,
            final_reading: row.get(22)?,
            partial: row.get(23)?,
            usage: TurnUsage {
                input_tokens: count(24)?,
                cache_read_tokens: count(25)?,
                cache_write_tokens: count(26)?,
                output_tokens: count(27)?,
                reasoning_tokens: count(28)?,
                total_input_tokens: count(29)?,
                peak_input_tokens: count(30)?,
                context_window_tokens: count(31)?,
                cost_usd: row.get(32)?,
                model: row.get(20)?,
            },
        }),
        None => None,
    };
    let context = match row.get::<_, Option<i64>>(35)? {
        Some(tool_results) => Some(TurnContext {
            first_request_tokens: count(33)?,
            peak_request_tokens: count(34)?,
            tool_results: tool_results as u64,
            tool_output_tokens: count(36)?.unwrap_or(0),
            compactions: count(37)?.unwrap_or(0),
            compaction_tokens: count(38)?,
        }),
        None => None,
    };
    let error = row
        .get::<_, Option<String>>(18)?
        .map(|error| serde_json::from_str(&error))
        .transpose();
    let error = match error {
        Ok(error) => error,
        Err(error) => return Ok(Err(error.into())),
    };
    Ok(Ok(Turn {
        id: row.get(0)?,
        session_id: row.get::<_, String>(1)?.into(),
        thread: row.get(2)?,
        turn: row.get(3)?,
        captured_event: row.get(4)?,
        lf_process_id: row.get(5)?,
        agent_process_id: row.get(6)?,
        task_id: row.get(7)?,
        wave_id: row.get(8)?,
        project_id: row.get(9)?,
        repository: row.get(10)?,
        skill: row.get(11)?,
        graph: row.get(12)?,
        step: row.get(13)?,
        started_at: row.get(14)?,
        ended_at: row.get(15)?,
        status: row.get(16)?,
        duration_ms: row.get(17)?,
        error,
        provider: row.get(19)?,
        usage,
        context,
    }))
}

/// The row of `turn`, inserted when it has none.
fn ensure_turn(
    tx: &Transaction<'_>,
    session: &str,
    thread: &AgentSessionId,
    turn: &str,
) -> StoreResult<i64> {
    tx.execute(
        "INSERT INTO turns(session_id,provider_thread,provider_turn) VALUES(?1,?2,?3)
         ON CONFLICT(session_id,provider_thread,provider_turn) DO NOTHING",
        params![session, thread, turn],
    )?;
    Ok(tx.query_row(
        "SELECT id FROM turns WHERE session_id=?1 AND provider_thread=?2 AND provider_turn=?3",
        params![session, thread, turn],
        |row| row.get(0),
    )?)
}

/// The error a provider's completion `detail` reports, under either name.
pub(crate) fn turn_error(detail: &Value) -> Option<&Value> {
    [&detail["errors"], &detail["error"]]
        .into_iter()
        .find(|error| !error.is_null())
}

fn conflict(what: &str, session: &str, turn: &str) -> StoreError {
    StoreError::InvalidData(format!(
        "a second, different {what} for turn {turn} of Session {session}; the first is kept"
    ))
}

fn write_reading_in(
    tx: &Transaction<'_>,
    id: i64,
    turn: &str,
    at: i64,
    reading: &Value,
) -> StoreResult<bool> {
    let usage = crate::session_record::resolve_usage(reading, None, at).ok_or_else(|| {
        StoreError::InvalidData(format!("unreadable usage reading for turn {turn}"))
    })?;
    write_usage_in(tx, id, &usage, reading["provider"].as_str())
}

/// Write changed usage from a later turn end, or fill a missing request peak
/// when the same usage is read again. Returns whether it wrote.
fn write_usage_in(
    tx: &Transaction<'_>,
    id: i64,
    usage: &RecordedUsage,
    provider: Option<&str>,
) -> StoreResult<bool> {
    let count = |count: Option<u64>| count.map(|count| count as i64);
    let turn = tx.query_row(
        &format!("SELECT {} FROM turns t WHERE t.id=?1", turn_columns("t")),
        [id],
        read_turn,
    )??;
    if let Some(kept) = &turn.usage {
        if usage.observed_at < kept.observed_at
            || (kept.usage == usage.usage
                && kept.partial == usage.partial
                && kept.final_reading == usage.final_reading)
        {
            return Ok(false);
        }
        if usage.observed_at == kept.observed_at {
            let mut enriched = kept.clone();
            let mut incoming = usage.clone();
            enriched.usage.peak_input_tokens = enriched
                .usage
                .peak_input_tokens
                .or(incoming.usage.peak_input_tokens);
            incoming.usage.peak_input_tokens = incoming
                .usage
                .peak_input_tokens
                .or(enriched.usage.peak_input_tokens);
            if enriched != incoming {
                return Err(conflict("usage reading", &turn.session_id, &turn.turn));
            }
            if &enriched == kept {
                return Ok(false);
            }
            tx.execute(
                "UPDATE turns SET peak_input_tokens=?2 WHERE id=?1",
                params![id, count(enriched.usage.peak_input_tokens)],
            )?;
            return Ok(true);
        }
    }
    let reading = &usage.usage;
    tx.execute(
        "UPDATE turns SET usage_at=?2,usage_final=?3,usage_partial=?4,input_tokens=?5,
            cached_input_tokens=?6,cache_write_tokens=?7,output_tokens=?8,reasoning_tokens=?9,
            total_input_tokens=?10,peak_input_tokens=?11,context_window_tokens=?12,cost_usd=?13,
            model=?14,provider=COALESCE(?15,provider)
         WHERE id=?1",
        params![
            id,
            usage.observed_at,
            usage.final_reading,
            usage.partial,
            count(reading.input_tokens),
            count(reading.cache_read_tokens),
            count(reading.cache_write_tokens),
            count(reading.output_tokens),
            count(reading.reasoning_tokens),
            count(reading.total_input_tokens),
            count(reading.peak_input_tokens),
            count(reading.context_window_tokens),
            reading.cost_usd,
            reading.model,
            provider,
        ],
    )?;
    Ok(true)
}

fn write_first_completion_in(
    tx: &Transaction<'_>,
    id: i64,
    at: i64,
    detail: &Value,
) -> StoreResult<()> {
    let context: Option<TurnContext> = match detail.get("context") {
        Some(context) if !context.is_null() => Some(serde_json::from_value(context.clone())?),
        _ => None,
    };
    let error = turn_error(detail).map(serde_json::to_string).transpose()?;
    let count = |count: Option<u64>| count.map(|count| count as i64);
    tx.execute(
        "UPDATE turns SET ended_at=?2,status=?3,duration_ms=?4,error=?5,first_request_tokens=?6,
            peak_request_tokens=?7,tool_results=?8,tool_output_tokens=?9,compactions=?10,
            compaction_tokens=?11
         WHERE id=?1 AND ended_at IS NULL",
        params![
            id,
            at,
            detail["status"].as_str(),
            detail["duration_ms"].as_i64(),
            error,
            context.as_ref().and_then(|c| count(c.first_request_tokens)),
            context.as_ref().and_then(|c| count(c.peak_request_tokens)),
            context.as_ref().map(|c| c.tool_results as i64),
            context.as_ref().map(|c| c.tool_output_tokens as i64),
            context.as_ref().map(|c| c.compactions as i64),
            context.as_ref().and_then(|c| count(c.compaction_tokens)),
        ],
    )?;
    Ok(())
}

fn write_final_message_in(tx: &Transaction<'_>, id: i64, message: &str) -> StoreResult<()> {
    tx.execute(
        "UPDATE turns SET final_message=?2 WHERE id=?1 AND final_message IS NOT ?2",
        params![id, message],
    )?;
    Ok(())
}

/// Facts from one transcript turn. Only a provider exit can supply an
/// observation time for a turn whose transcript leaves it open.
#[derive(Debug)]
pub struct TranscriptTurn<'a> {
    pub id: &'a str,
    pub started_at: Option<i64>,
    pub observed_at: i64,
    pub usage: Option<&'a Value>,
    pub completion: Option<&'a Value>,
    pub final_message: Option<&'a str>,
}

/// Fill missing attribution for transcript turns in the given rowid range.
/// An explicit bind takes effect at the turn's start. Old rows may only
/// have a usage or completion timestamp.
fn stamp_transcript_origins(tx: &Transaction<'_>, first: i64, last: i64) -> StoreResult<()> {
    tx.execute(
        "WITH owners AS (
            SELECT t.id,s.repo,s.skill,
                CASE WHEN s.bound_at IS NULL OR COALESCE(t.started_at,t.usage_at,t.ended_at)>=s.bound_at
                     THEN s.task_id END AS task_id,
                CASE WHEN s.bound_at IS NULL OR COALESCE(t.started_at,t.usage_at,t.ended_at)>=s.bound_at
                     THEN s.wave_id END AS wave_id
            FROM turns t CROSS JOIN store.agent_sessions s ON s.id=t.session_id
            WHERE t.id BETWEEN ?1 AND ?2 AND t.captured_event IS NULL AND t.lf_process_id IS NULL
         )
         UPDATE turns AS t SET
             repository=COALESCE(t.repository,o.repo),
             skill=COALESCE(t.skill,o.skill),
             task_id=COALESCE(t.task_id,o.task_id),
             wave_id=COALESCE(t.wave_id,o.wave_id),
             project_id=COALESCE(t.project_id,k.project_id)
         FROM owners o LEFT JOIN store.tasks k ON k.id=o.task_id
         WHERE t.id=o.id AND (
             (t.repository IS NULL AND o.repo IS NOT NULL)
             OR (t.skill IS NULL AND o.skill IS NOT NULL)
             OR (t.task_id IS NULL AND o.task_id IS NOT NULL)
             OR (t.wave_id IS NULL AND o.wave_id IS NOT NULL)
             OR (t.project_id IS NULL AND k.project_id IS NOT NULL))",
        params![first, last],
    )?;
    Ok(())
}

/// Keep the legacy fill in short transactions on the history writer.
pub(super) fn backfill_transcript_origins(
    history: &crate::history::HistoryFile,
) -> StoreResult<()> {
    let mut after = 0;
    loop {
        let last = history
            .maintain("transcript turn attribution", |tx| {
                let last: Option<i64> = tx.query_row(
                    "SELECT MAX(id) FROM (SELECT id FROM turns WHERE id>?1 ORDER BY id LIMIT ?2)",
                    params![after, CONVERT_BATCH],
                    |row| row.get(0),
                )?;
                if let Some(last) = last {
                    stamp_transcript_origins(tx, after + 1, last)?;
                }
                Ok(last)
            })?
            .flatten();
        let Some(last) = last else {
            return Ok(());
        };
        after = last;
    }
}

impl SqliteStore {
    /// Latest turn of the thread this input resumes, by provider time.
    /// Transcript backfill can insert an older turn after its successors.
    pub fn latest_input_thread_turn(&self, input: &str) -> StoreResult<Option<Turn>> {
        let conn = self.history_conn();
        let mut query = conn.prepare_cached(&format!(
            "SELECT {} FROM session_inputs i CROSS JOIN history.turns t
                 ON t.session_id=i.session_id AND t.provider_thread=i.provider_thread
             WHERE i.receipt_key=?1
             ORDER BY COALESCE(t.started_at,t.ended_at,t.usage_at) DESC,t.id DESC LIMIT 1",
            turn_columns("t")
        ))?;
        query.query_row([input], read_turn).optional()?.transpose()
    }

    /// Record a transcript turn atomically, keeping any captured origin and
    /// first completion.
    pub fn record_transcript_turn(
        &self,
        session: &str,
        thread: &AgentSessionId,
        turn: TranscriptTurn<'_>,
    ) {
        self.write_history("transcript turn", |tx| {
            let id = ensure_turn(tx, session, thread, turn.id)?;
            if let Some(started) = turn.started_at {
                tx.execute(
                    "UPDATE turns SET started_at=?2 WHERE id=?1 AND started_at IS NULL",
                    params![id, started],
                )?;
            }
            if let Some(message) = turn.final_message {
                write_final_message_in(tx, id, message)?;
            }
            if let Some(reading) = turn.usage {
                write_reading_in(tx, id, turn.id, turn.observed_at, reading)?;
            }
            if let Some(completion) = turn.completion {
                write_first_completion_in(tx, id, turn.observed_at, completion)?;
            }
            stamp_transcript_origins(tx, id, id)
        });
    }

    /// Record that `turn` of `thread` started at `at`.
    pub fn record_turn_start(&self, session: &str, thread: &AgentSessionId, turn: &str, at: i64) {
        self.write_history("turn start", |tx| {
            tx.execute(
                "INSERT INTO turns(session_id,provider_thread,provider_turn,started_at)
                 VALUES(?1,?2,?3,?4)
                 ON CONFLICT(session_id,provider_thread,provider_turn)
                 DO UPDATE SET started_at=excluded.started_at WHERE started_at IS NULL",
                params![session, thread, turn, at],
            )?;
            Ok(())
        });
    }

    /// Freeze what `turn` was dispatched for, and start it. A turn acquires
    /// its origin once; a second origin must match every field, including an
    /// absent bind, or it is a gap and the first stays.
    pub fn record_session_turn_origin(
        &self,
        thread: &AgentSessionId,
        turn: &str,
        origin: &SessionTurnOrigin,
    ) {
        let route = origin.route.as_ref();
        let routed_agent = route.map(|route| route.agent.as_str());
        let fallback_reason = route.and_then(|route| route.fallback_reason);
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        self.write_history("turn origin", |tx| {
            let id = ensure_turn(tx, &origin.session_id, thread, turn)?;
            tx.execute(
                "UPDATE turns SET started_at=?2 WHERE id=?1 AND started_at IS NULL",
                params![id, now],
            )?;
            let matches: Option<bool> = tx
                .query_row(
                    "SELECT lf_process_id IS ?2 AND agent_process_id IS ?3
                        AND task_id IS ?4 AND wave_id IS ?5 AND captured_event IS ?6
                        AND routed_agent IS ?7 AND fallback_reason IS ?8
                     FROM turns WHERE id=?1 AND lf_process_id IS NOT NULL",
                    params![
                        id,
                        origin.lf_process_id,
                        origin.agent_process_id,
                        origin.task_id,
                        origin.wave_id,
                        origin.captured_event,
                        routed_agent,
                        fallback_reason,
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            match matches {
                Some(true) => Ok(()),
                Some(false) => Err(StoreError::InvalidData(
                    "Native turn has different initiating evidence".into(),
                )),
                None => {
                    tx.execute(
                        "UPDATE turns SET lf_process_id=?2,agent_process_id=?3,task_id=?4,
                            wave_id=?5,captured_event=?6,project_id=?7,repository=?8,skill=?9,
                            graph=?10,step=?11,provider=COALESCE(provider,?12),
                            routed_agent=?13,fallback_reason=?14
                         WHERE id=?1",
                        params![
                            id,
                            origin.lf_process_id,
                            origin.agent_process_id,
                            origin.task_id,
                            origin.wave_id,
                            origin.captured_event,
                            origin.project_id,
                            origin.repository,
                            origin.skill,
                            origin.graph,
                            origin.step,
                            origin.provider,
                            routed_agent,
                            fallback_reason,
                        ],
                    )?;
                    Ok(())
                }
            }
        });
    }

    /// Record `turn`'s usage as its provider read it, dated `at`, resolved to
    /// the turn's own counts. Returns whether the reading advanced.
    pub fn record_turn_usage(
        &self,
        session: &str,
        thread: &AgentSessionId,
        turn: &str,
        at: i64,
        reading: &Value,
    ) -> bool {
        self.write_history("turn usage", |tx| {
            let id = ensure_turn(tx, session, thread, turn)?;
            write_reading_in(tx, id, turn, at, reading)
        })
        .unwrap_or(false)
    }

    /// Record that `turn` ended at `at`, with the provider's `detail`: its
    /// status, duration, errors and the context the turn filled.
    pub fn record_turn_completion(
        &self,
        session: &str,
        thread: &AgentSessionId,
        turn: &str,
        at: i64,
        detail: &Value,
    ) {
        self.write_history("turn completion", |tx| {
            let id = ensure_turn(tx, session, thread, turn)?;
            let kept: Option<Option<String>> = tx
                .query_row(
                    "SELECT status FROM turns WHERE id=?1 AND ended_at IS NOT NULL",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            match kept {
                None => write_first_completion_in(tx, id, at, detail),
                Some(status) if status.as_deref() == detail["status"].as_str() => Ok(()),
                Some(_) => Err(conflict("completion", session, turn)),
            }
        });
    }

    /// Keep what the agent said last in `turn`, for people reading it after
    /// the provider's transcript is gone. Re-reading a turn can revise its answer.
    pub fn record_turn_final_message(
        &self,
        session: &str,
        thread: &AgentSessionId,
        turn: &str,
        message: &str,
    ) {
        self.write_history("turn final message", |tx| {
            let id = ensure_turn(tx, session, thread, turn)?;
            write_final_message_in(tx, id, message)
        });
    }

    /// The final message history kept for the turn that answered `input`.
    pub fn input_recorded_answer(&self, input: &str) -> StoreResult<Option<String>> {
        let conn = self.history_conn();
        Ok(conn
            .query_row(
                "SELECT t.final_message FROM session_inputs c
                 JOIN history.turns t ON t.session_id=c.session_id
                   AND t.provider_thread=c.turn_thread AND t.provider_turn=c.turn_id
                 WHERE c.receipt_key=?1 AND c.turn_status='completed'",
                [input],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Every turn of `session`, in the order they were first recorded.
    pub fn session_turns(&self, session: &str) -> StoreResult<Vec<Turn>> {
        let conn = self.history_conn();
        let mut query = conn.prepare(&format!(
            "SELECT {} FROM history.turns t WHERE t.session_id=?1 ORDER BY t.id",
            turn_columns("t")
        ))?;
        let rows = query.query_map([session], read_turn)?;
        rows.map(|row| row?).collect()
    }
}

/// The latest question each step asked with nobody there to answer.
pub(crate) fn unanswered_questions_in(
    conn: &rusqlite::Connection,
    steps: &[&LfProcessId],
) -> StoreResult<HashMap<LfProcessId, String>> {
    let ids = super::children::ids_json(steps.iter().map(|id| id.as_str()));
    let mut query = conn.prepare_cached(
        "SELECT step.value, (
             SELECT json_extract(t.error,'$.message') FROM history.turns t
             WHERE t.lf_process_id=step.value AND json_extract(t.error,'$.code')=?2
             ORDER BY t.ended_at DESC, t.id DESC LIMIT 1
         ) FROM json_each(?1) step",
    )?;
    let mut questions = HashMap::new();
    let mut rows = query.query(params![
        ids,
        loopflow_model::chat::types::UNANSWERED_QUESTION
    ])?;
    while let Some(row) = rows.next()? {
        if let Some(question) = row.get::<_, Option<String>>(1)? {
            questions.insert(row.get(0)?, question);
        }
    }
    Ok(questions)
}

/// Threads converted per pass of [`convert_turn_rows`].
const CONVERT_BATCH: i64 = 1_000;

/// One `started`, `usage` or `completed` row an earlier lf kept in
/// `loopflow.db`.
#[derive(Debug)]
struct LegacyRow {
    turn: String,
    kind: String,
    observed_at: i64,
    lf_process_id: Option<String>,
    agent_process_id: Option<String>,
    task_id: Option<String>,
    wave_id: Option<String>,
    captured_event: Option<i64>,
    payload: Value,
}

/// Turn every `started`, `usage` and `completed` row an earlier lf kept in
/// `loopflow.db` into one `history.turns` row per turn, then delete the rows it
/// converted; returns how many turns it wrote. A turn that already has a row
/// keeps what it has. Safe to run again: a pass cut short converts the rest
/// next time.
///
/// # Errors
/// When the store or `history.db` cannot be opened, read or written.
pub fn convert_turn_rows(database: &std::path::Path) -> StoreResult<u64> {
    let conn = rusqlite::Connection::open(database)?;
    conn.busy_timeout(std::time::Duration::from_secs(15))?;
    let usage = crate::history::HistoryFile::beside(Some(database));
    let mut converted = 0;
    loop {
        let threads: Vec<(String, String)> = conn
            .prepare_cached(
                "SELECT DISTINCT session_id,provider_thread FROM session_events
                 WHERE kind IN ('started','usage','completed') AND provider_thread IS NOT NULL
                 LIMIT ?1",
            )?
            .query_map([CONVERT_BATCH], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        if threads.is_empty() {
            return Ok(converted);
        }
        for (session, thread) in &threads {
            converted += convert_thread(&conn, &usage, session, thread)?;
        }
        let tx =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
        for (session, thread) in &threads {
            tx.execute(
                "DELETE FROM session_events WHERE kind IN ('started','usage','completed')
                 AND session_id=?1 AND provider_thread=?2",
                params![session, thread],
            )?;
        }
        tx.commit()?;
    }
}

/// Write the turns of one Session thread from its legacy rows.
fn convert_thread(
    conn: &rusqlite::Connection,
    usage: &crate::history::HistoryFile,
    session: &str,
    thread: &str,
) -> StoreResult<u64> {
    let rows: Vec<LegacyRow> = conn
        .prepare_cached(
            "SELECT COALESCE(provider_turn,''),kind,observed_at,lf_process_id,agent_process_id,
                    task_id,wave_id,captured_event,payload
             FROM session_events WHERE session_id=?1 AND provider_thread=?2
               AND kind IN ('started','usage','completed') ORDER BY seq",
        )?
        .query_map(params![session, thread], |row| {
            Ok(LegacyRow {
                turn: row.get(0)?,
                kind: row.get(1)?,
                observed_at: row.get(2)?,
                lf_process_id: row.get(3)?,
                agent_process_id: row.get(4)?,
                task_id: row.get(5)?,
                wave_id: row.get(6)?,
                captured_event: row.get(7)?,
                payload: serde_json::from_str(&row.get::<_, String>(8)?).unwrap_or(Value::Null),
            })
        })?
        .collect::<Result<_, _>>()?;
    let mut turns: Vec<&str> = Vec::new();
    for row in &rows {
        if !row.turn.is_empty() && !turns.contains(&row.turn.as_str()) {
            turns.push(&row.turn);
        }
    }
    let thread_id: AgentSessionId = thread.into();
    let mut prior: Option<Value> = None;
    let mut written = 0;
    for turn in turns {
        let of = |kind: &'static str| {
            rows.iter()
                .filter(move |row| row.turn == turn && row.kind == kind)
        };
        let started = of("started").next();
        let completed = of("completed").next();
        let readings: Vec<&LegacyRow> = of("usage").collect();
        let recorded = resolve_readings(&readings, prior.as_ref());
        // A completed Codex turn's last total is where the next one begins.
        prior = readings
            .iter()
            .rev()
            .find(|row| row.payload["total"].is_object())
            .map(|row| row.payload["total"].clone())
            .filter(|_| completed.is_some());
        let grouping = match started.and_then(|row| row.captured_event.map(|c| (c, row))) {
            Some((captured, row)) => {
                dispatch_grouping(conn, session, captured, row.task_id.as_deref())?
            }
            None => Default::default(),
        };
        let wrote = usage.write("turn conversion", |tx| {
            let id = ensure_turn(tx, session, &thread_id, turn)?;
            if let Some(row) = started {
                tx.execute(
                    "UPDATE turns SET started_at=COALESCE(started_at,?2),
                        lf_process_id=COALESCE(lf_process_id,?3),
                        agent_process_id=COALESCE(agent_process_id,?4),
                        task_id=COALESCE(task_id,?5),wave_id=COALESCE(wave_id,?6),
                        captured_event=COALESCE(captured_event,?7),
                        project_id=COALESCE(project_id,?8),repository=COALESCE(repository,?9),
                        skill=COALESCE(skill,?10),provider=COALESCE(provider,?11),
                        graph=COALESCE(graph,?12),step=COALESCE(step,?13)
                     WHERE id=?1",
                    params![
                        id,
                        row.observed_at,
                        row.lf_process_id,
                        row.agent_process_id,
                        row.task_id,
                        row.wave_id,
                        row.captured_event,
                        grouping.project_id,
                        grouping.repository,
                        grouping.skill,
                        grouping.provider,
                        grouping.graph,
                        grouping.step,
                    ],
                )?;
            }
            let kept: (bool, bool) = tx.query_row(
                "SELECT usage_at IS NOT NULL,ended_at IS NOT NULL FROM turns WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if let (false, Some((usage, provider))) = (kept.0, &recorded) {
                write_usage_in(tx, id, usage, provider.as_deref())?;
            }
            if let (false, Some(row)) = (kept.1, completed) {
                write_first_completion_in(tx, id, row.observed_at, &row.payload)?;
            }
            Ok(())
        });
        if wrote.is_none() {
            return Err(StoreError::InvalidData("history.db is unavailable".into()));
        }
        // The input it answered keeps its newest ended turn, as live turns do.
        let input = started.or(completed).and_then(|row| row.captured_event);
        if let (Some(input), Some(row)) = (input, completed) {
            conn.execute(
                "UPDATE session_inputs SET turn_thread=?2,turn_id=?3,turn_ended_at=?4,
                    turn_status=?5
                 WHERE seq=?1 AND (turn_ended_at IS NULL OR turn_ended_at<=?4)",
                params![
                    input,
                    thread,
                    turn,
                    row.observed_at,
                    row.payload["status"].as_str()
                ],
            )?;
        }
        written += 1;
    }
    Ok(written)
}

/// One turn's usage from the readings an earlier lf kept of it. Codex's are
/// cumulative, so the last stands; OpenCode's are one per model call, so each
/// call's last is summed.
fn resolve_readings(
    readings: &[&LegacyRow],
    prior: Option<&Value>,
) -> Option<(RecordedUsage, Option<String>)> {
    let last = readings.last()?;
    let provider = last.payload["provider"].as_str().map(str::to_owned);
    if !last.payload["message"]["tokens"].is_object() {
        let usage = crate::session_record::resolve_usage(&last.payload, prior, last.observed_at)?;
        return Some((usage, provider));
    }
    let mut calls: Vec<(&str, RecordedUsage)> = Vec::new();
    for row in readings {
        let Some(message) = row.payload["message"]["id"].as_str() else {
            continue;
        };
        let Some(usage) = crate::session_record::resolve_usage(&row.payload, None, row.observed_at)
        else {
            continue;
        };
        calls.retain(|(known, _)| *known != message);
        calls.push((message, usage));
    }
    let (_, first) = calls.first()?;
    let mut total = first.clone();
    let add = |a: Option<u64>, b: Option<u64>| match (a, b) {
        (Some(a), Some(b)) => a.checked_add(b),
        (a, b) => a.or(b),
    };
    for (_, call) in &calls[1..] {
        let (sum, next) = (&mut total.usage, &call.usage);
        sum.input_tokens = add(sum.input_tokens, next.input_tokens);
        sum.output_tokens = add(sum.output_tokens, next.output_tokens);
        sum.total_input_tokens = add(sum.total_input_tokens, next.total_input_tokens);
        sum.peak_input_tokens = sum.peak_input_tokens.max(next.peak_input_tokens);
        sum.reasoning_tokens = add(sum.reasoning_tokens, next.reasoning_tokens);
        sum.cache_read_tokens = add(sum.cache_read_tokens, next.cache_read_tokens);
        sum.cache_write_tokens = add(sum.cache_write_tokens, next.cache_write_tokens);
        sum.cost_usd = match (sum.cost_usd, next.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        sum.model = next.model.clone().or(sum.model.take());
        total.observed_at = call.observed_at;
    }
    Some((total, provider))
}

/// What a converted turn's input was dispatched for, read from the store.
#[derive(Debug, Default)]
struct Grouping {
    project_id: Option<String>,
    repository: Option<String>,
    skill: Option<String>,
    provider: Option<String>,
    graph: Option<String>,
    step: Option<String>,
}

fn dispatch_grouping(
    conn: &rusqlite::Connection,
    session: &str,
    captured: i64,
    task: Option<&str>,
) -> StoreResult<Grouping> {
    Ok(conn
        .query_row(
            "SELECT (SELECT project_id FROM tasks WHERE id=?3),s.repo,
                    COALESCE(json_extract(c.payload,'$.skill'),s.skill),
                    COALESCE(json_extract(c.payload,'$.provider'),s.provider),g.graph,
                    (SELECT json_extract(step.value,'$.label') FROM json_each(g.compiled,'$.steps') step
                     WHERE json_extract(step.value,'$.key')=gs.node)
             FROM agent_sessions s
             LEFT JOIN session_inputs c ON c.seq=?2
             LEFT JOIN run_steps gs ON gs.lf_process_id=c.lf_process_id
             LEFT JOIN run_attempts g ON g.lf_process_id=gs.graph_lf_process_id
             WHERE s.id=?1",
            params![session, captured, task],
            |row| {
                Ok(Grouping {
                    project_id: row.get(0)?,
                    repository: row.get(1)?,
                    skill: row.get(2)?,
                    provider: row.get(3)?,
                    graph: row.get(4)?,
                    step: row.get(5)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use serde_json::json;

    use super::TranscriptTurn;
    use crate::session::WorkSource::{Bound, Checkout, Declared};
    use crate::sqlite::sessions::HistorySelection;
    use crate::sqlite::SqliteStore;

    fn store() -> (tempfile::TempDir, SqliteStore) {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        store.test_session("conversation", &crate::session_record::new_artifact_key());
        (home, store)
    }

    #[test]
    fn transcript_attribution_respects_task_launches_and_prospective_binds() {
        let (_home, store, task_id) = crate::test_fixture::store_with_task();
        let task = store.task(&task_id).unwrap().unwrap();
        let thread = "thread".into();
        let reading =
            json!({"provider":"claude","final":true,"usage":{"input_tokens":3,"output_tokens":4}});
        let complete = json!({"status":"completed"});
        let repo = store.work_history_scope("/repo", None).unwrap();
        let work = store
            .work_history_scope("/repo", Some(task.id.as_str()))
            .unwrap();
        let record = |session: &str, id, started_at| {
            store.record_transcript_turn(
                session,
                &thread,
                TranscriptTurn {
                    id,
                    started_at: Some(started_at),
                    observed_at: started_at + 2,
                    usage: Some(&reading),
                    completion: Some(&complete),
                    final_message: None,
                },
            );
        };
        let task_wave = task.wave_id.as_ref();
        let task_owner = Some(&task.id);
        for (source, session_task, wave, bound_at, turns) in [
            (
                Some(Declared),
                task_owner,
                task_wave,
                None,
                &[("declared", 100)][..],
            ),
            (
                Some(Checkout),
                task_owner,
                task_wave,
                None,
                &[("checkout", 100)][..],
            ),
            (
                Some(Bound),
                task_owner,
                task_wave,
                Some(101),
                &[("before", 100), ("at", 101)][..],
            ),
            (None, None, task_wave, None, &[("wave", 100)][..]),
            (None, None, None, None, &[("repo", 100)][..]),
        ] {
            let mut session =
                crate::test_fixture::conversation(None, session_task.cloned(), wave.cloned());
            session.repo = Some("/repo".into());
            session.work_source = source;
            session.bound_at = bound_at;
            let session = store.create_session_prepared(session, None).unwrap();
            for &(id, started_at) in turns {
                record(&session.id, id, started_at);
                let row = store
                    .session_turns(&session.id)
                    .unwrap()
                    .into_iter()
                    .find(|row| row.turn == id)
                    .unwrap();
                let belongs = bound_at.is_none_or(|at| started_at >= at);
                assert_eq!(row.repository.as_deref(), Some("/repo"));
                assert_eq!(row.skill.as_deref(), Some("implement"));
                assert_eq!(
                    row.task_id.as_deref(),
                    session_task.filter(|_| belongs).map(|id| id.as_str())
                );
                assert_eq!(
                    row.wave_id.as_deref(),
                    wave.filter(|_| belongs).map(|id| id.as_str())
                );
                assert_eq!(
                    row.project_id.as_deref(),
                    task.project_id
                        .as_ref()
                        .filter(|_| belongs && session_task.is_some())
                        .map(|id| id.as_str())
                );
            }
        }

        let list = |selection| {
            let pending = store
                .pending_inputs(None, None, None, None, (100, false, None), selection)
                .unwrap();
            let mut turns: Vec<_> = pending
                .inputs
                .iter()
                .flat_map(|input| store.read_history_input(&pending, input).unwrap().turns)
                .map(|turn| turn.turn)
                .collect();
            turns.sort();
            turns
        };
        assert_eq!(
            list(HistorySelection::LocalWork(&work)),
            ["at", "checkout", "declared"]
        );
        assert_eq!(
            list(HistorySelection::LocalWork(&repo)),
            ["at", "before", "checkout", "declared", "repo", "wave"]
        );
    }

    #[test]
    fn legacy_transcript_usage_survives_scoped_reads_prune_and_rollups() {
        let (_home, store, task_id) = crate::test_fixture::store_with_task();
        let mut session = crate::test_fixture::conversation(None, Some(task_id.clone()), None);
        session.repo = Some("/repo".into());
        let session = store.create_session_prepared(session, None).unwrap();
        let thread = "thread".into();
        assert!(store.record_turn_usage(
            &session.id,
            &thread,
            "legacy",
            103,
            &json!({"provider":"claude","final":true,"usage":{"input_tokens":3,"output_tokens":4}}),
        ));
        crate::test_fixture::record_captured_start(&store, &session.id, "captured");
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET agent_started_at=101 WHERE id=?1",
                params![session.id],
            )
            .unwrap();
        let path = store.path().unwrap();
        super::super::retention::prune(
            &path,
            &[],
            110,
            crate::sqlite::retention::HistoryRetention::Forever,
        )
        .unwrap();
        let cursor = store.export_cursor().unwrap().history;
        super::super::retention::prune(
            &path,
            &[],
            110,
            crate::sqlite::retention::HistoryRetention::Forever,
        )
        .unwrap();
        assert_eq!(store.export_cursor().unwrap().history, cursor);

        let read = |task, window| {
            let pending = store
                .pending_inputs(None, None, task, None, window, HistorySelection::Local)
                .unwrap();
            pending
                .inputs
                .iter()
                .flat_map(|input| store.read_history_input(&pending, input).unwrap().turns)
                .collect::<Vec<_>>()
        };
        let turns = read(Some(task_id.as_str()), (100, false, None));
        assert_eq!(turns.len(), 2);
        let legacy = turns.iter().find(|turn| turn.turn == "legacy").unwrap();
        assert_eq!(legacy.task_id.as_deref(), Some(task_id.as_str()));
        assert_eq!(legacy.repository.as_deref(), Some("/repo"));
        assert_eq!(legacy.usage.as_ref().unwrap().usage.output_tokens, Some(4));
        assert!(turns
            .iter()
            .any(|turn| turn.turn == "captured" && turn.captured_event.is_some()));
        let includes_legacy = |window| read(None, window).iter().any(|turn| turn.turn == "legacy");
        assert!(includes_legacy((0, false, None)));
        assert!(includes_legacy((100, false, Some(0))));
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET agent_ended_at=104 WHERE id=?1",
                params![session.id],
            )
            .unwrap();
        assert!(!includes_legacy((100, false, Some(0))));
        assert!(includes_legacy((104, true, None)));

        store.refresh_local_usage_rollups().unwrap();
        let output: i64 = store.conn.lock().unwrap().query_row(
            "SELECT SUM(output_tokens) FROM usage_hourly_rollups WHERE work_id=?1 AND hour='1970-01-01T00:00:00Z'",
            [task_id.as_str()],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(output, 4);
    }

    #[test]
    fn a_running_turn_is_read_from_its_one_row() {
        let (_home, store) = store();
        let thread = "thread".into();
        store.record_turn_start("conversation", &thread, "turn", 10);
        let running = store.session_turns("conversation").unwrap();
        assert_eq!(running.len(), 1);
        assert_eq!(
            (running[0].started_at, running[0].ended_at),
            (Some(10), None)
        );
        assert_eq!(running[0].peak_context(), None);
        assert_eq!(
            store
                .recorded_turn_end("conversation", &thread, "turn")
                .unwrap(),
            None
        );

        store
            .record_turn_usage(
                "conversation",
                &thread,
                "turn",
                12,
                &json!({"provider":"claude","final":true,"usage":{"input_tokens":3,"output_tokens":4,"model":"opus"}}),
            );
        store.record_turn_completion(
            "conversation",
            &thread,
            "turn",
            12,
            &json!({"status":"completed","context":{"first_request_tokens":3,
                    "peak_request_tokens":210000,"tool_results":1,"tool_output_tokens":5,
                    "compactions":0,"compaction_tokens":null}}),
        );
        let ended = store.session_turns("conversation").unwrap();
        assert_eq!(ended.len(), 1, "start, usage and end are one row");
        let turn = &ended[0];
        assert_eq!(
            (turn.ended_at, turn.status.as_deref()),
            (Some(12), Some("completed"))
        );
        let usage = turn.usage.as_ref().unwrap();
        assert_eq!(
            (usage.usage.input_tokens, usage.usage.output_tokens),
            (Some(3), Some(4))
        );
        assert_eq!(usage.usage.model.as_deref(), Some("opus"));
        assert_eq!(turn.provider.as_deref(), Some("claude"));
        assert_eq!(turn.context.as_ref().unwrap().tool_output_tokens, 5);
        let providers =
            crate::session_record::project_provider_history(None, None, &[], &ended, &[]).unwrap();
        assert_eq!(providers[0].usage.peak_input_tokens, Some(210_000));
        // Nothing of the turn is in Session history.
        let history: i64 = store
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM history.session_history", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(history, 0);
    }

    #[test]
    fn a_codex_reading_of_the_thread_is_kept_as_the_turns_own_counts() {
        let (_home, store) = store();
        let thread = "thread".into();
        store.record_turn_start("conversation", &thread, "second", 10);
        store
            .record_turn_usage(
                "conversation",
                &thread,
                "second",
                12,
                &json!({
                    "baseline":{"inputTokens":100,"cachedInputTokens":40,"outputTokens":10,"reasoningOutputTokens":2},
                    "total":{"inputTokens":160,"cachedInputTokens":70,"outputTokens":25,"reasoningOutputTokens":5},
                    "last":{"inputTokens":60,"cachedInputTokens":30,"outputTokens":15,"reasoningOutputTokens":3},
                    "modelContextWindow":1000,"peakInputTokens":60
                }),
            );
        let turns = store.session_turns("conversation").unwrap();
        let turn = &turns[0];
        let usage = turn.usage.as_ref().unwrap();
        assert_eq!(usage.usage.total_input_tokens, Some(60));
        assert_eq!(usage.usage.cache_read_tokens, Some(30));
        assert_eq!(usage.usage.input_tokens, Some(30));
        assert_eq!(usage.usage.output_tokens, Some(15));
        assert_eq!(usage.usage.reasoning_tokens, Some(3));
        assert_eq!(usage.usage.context_window_tokens, Some(1000));
        assert!(!usage.partial);
        assert_eq!(turn.peak_context(), Some(60));
    }

    #[test]
    fn transcript_reread_fills_a_missing_peak_without_changing_other_usage() {
        let (_home, store) = store();
        let thread = "thread".into();
        let completion = json!({"status":"completed"});
        let write = |usage| {
            let reading = json!({"provider":"agy","final":true,"usage":usage});
            store.record_transcript_turn(
                "conversation",
                &thread,
                TranscriptTurn {
                    id: "turn",
                    started_at: Some(10),
                    observed_at: 12,
                    usage: Some(&reading),
                    completion: Some(&completion),
                    final_message: None,
                },
            )
        };
        let without_peak = json!({"total_input_tokens":15,"output_tokens":5});
        let with_peak =
            |peak| json!({"total_input_tokens":15,"output_tokens":5,"peak_input_tokens":peak});
        write(without_peak.clone());
        assert_eq!(
            store.session_turns("conversation").unwrap()[0].peak_context(),
            None
        );
        write(with_peak(8));
        let cursor = store.export_cursor().unwrap().history;
        write(without_peak);
        write(with_peak(8));
        assert_eq!(store.export_cursor().unwrap().history, cursor);
        assert_eq!(store.history.gap(), None);
        write(with_peak(9));
        assert!(store.history.gap().is_some());
        let turns = store.session_turns("conversation").unwrap();
        assert_eq!(turns[0].peak_context(), Some(8));
        assert_eq!(
            turns[0].usage.as_ref().unwrap().usage.total_input_tokens,
            Some(15)
        );
    }

    #[test]
    fn usage_advances_to_a_later_end_and_conflicts_at_the_same_end() {
        let (_home, store) = store();
        let thread = "thread".into();
        let reading = |tokens: u64| json!({"final":true,"usage":{"output_tokens":tokens}});
        let write = |at, tokens| {
            store.record_turn_usage("conversation", &thread, "turn", at, &reading(tokens))
        };
        assert!(write(1, 5));
        assert!(write(2, 9));
        assert!(!write(1, 5));
        assert!(!write(2, 9));
        assert!(!write(3, 9));
        assert_eq!(store.history.gap(), None);
        assert!(!write(2, 5));
        assert!(store.history.gap().is_some());
        let kept = store.session_turns("conversation").unwrap()[0]
            .usage
            .clone()
            .unwrap();
        assert_eq!(kept.observed_at, 2);
        assert_eq!(kept.usage.output_tokens, Some(9));
    }

    #[test]
    fn a_failed_turn_keeps_the_stream_error_and_a_completed_retry_clears_it() {
        let home = tempfile::tempdir().unwrap();
        let store = crate::test_fixture::open(&home.path().join("loopflow.db")).unwrap();
        let input = crate::session_record::new_artifact_key();
        let captured = store.test_session("conversation", &input).captured.unwrap();
        let thread = "thread".into();
        let end = |turn, at, detail: serde_json::Value| {
            store
                .record_answered_turn_end(captured, &thread, turn, at, &detail)
                .unwrap();
            store.input_turn_end(&input).unwrap().unwrap().error
        };
        store
            .record_input_error(&input, "overloaded: try again")
            .unwrap();
        assert_eq!(
            end("first", 1, json!({"status":"failed"})),
            Some("overloaded: try again".into())
        );
        assert_eq!(
            end("second", 2, json!({"status":"failed","error":"quota"})),
            Some("quota".into())
        );
        assert_eq!(end("third", 3, json!({"status":"completed"})), None);
    }

    #[test]
    fn a_locked_history_file_is_a_gap_and_the_turn_end_stays_exact() {
        let (home, store) = store();
        let thread = "thread".into();
        store.record_turn_start("conversation", &thread, "first", 1);
        let mut other = rusqlite::Connection::open(crate::history::history_path(
            &home.path().join("loopflow.db"),
        ))
        .unwrap();
        let held = other
            .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
            .unwrap();
        store.record_turn_start("conversation", &thread, "missed", 2);
        store.record_turn_completion(
            "conversation",
            &thread,
            "first",
            3,
            &json!({"status":"completed"}),
        );
        assert!(store.history.gap().is_some());
        // The input's row keeps the turn's end while history is locked.
        let captured = store
            .session("conversation")
            .unwrap()
            .unwrap()
            .captured
            .unwrap();
        store
            .record_answered_turn_end(
                captured,
                &thread,
                "first",
                3,
                &json!({"status":"completed"}),
            )
            .unwrap();
        assert_eq!(
            store
                .recorded_turn_end("conversation", &thread, "first")
                .unwrap(),
            Some((3, Some("completed".into())))
        );
        // The store itself keeps answering writes while history is gapped.
        store
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE store_revisions SET revision=revision+1", [])
            .unwrap();
        held.rollback().unwrap();

        store.record_turn_start("conversation", &thread, "after", 4);
        assert_eq!(store.history.gap(), None);
        let turns: Vec<String> = store
            .session_turns("conversation")
            .unwrap()
            .into_iter()
            .map(|turn| turn.turn)
            .collect();
        assert_eq!(turns, ["first", "after"]);
    }

    /// A released lf kept a turn as `started`, `usage` and `completed` rows
    /// in `loopflow.db`. Conversion makes each one turn and reads what the
    /// three rows said.
    #[test]
    fn earlier_turn_rows_become_one_turn_each() {
        let home = tempfile::tempdir().unwrap();
        let database = home.path().join("loopflow.db");
        let store = crate::test_fixture::open(&database).unwrap();
        let input = crate::session_record::new_artifact_key();
        let session = store.test_session("conversation", &input);
        let at: i64 = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT observed_at FROM session_inputs WHERE seq=?1",
                [session.captured],
                |row| row.get(0),
            )
            .unwrap();
        let codex = |base: u64, total: u64| {
            json!({"total":{"inputTokens":total,"cachedInputTokens":0,"outputTokens":total/10,
                "reasoningOutputTokens":0},"last":{"inputTokens":total-base,"cachedInputTokens":0,
                "outputTokens":(total-base)/10,"reasoningOutputTokens":0}})
            .to_string()
        };
        let rows = [
            ("first", "started", at + 10, "{}".to_owned()),
            ("first", "usage", at + 20, codex(0, 100)),
            (
                "first",
                "completed",
                at + 30,
                r#"{"status":"completed"}"#.to_owned(),
            ),
            ("second", "started", at + 40, "{}".to_owned()),
            ("second", "usage", at + 50, codex(100, 160)),
            (
                "second",
                "completed",
                at + 60,
                r#"{"status":"failed"}"#.to_owned(),
            ),
        ];
        {
            let conn = store.conn.lock().unwrap();
            for (turn, kind, observed, payload) in &rows {
                conn.execute(
                    "INSERT INTO session_events(session_id,provider_thread,provider_turn,kind,
                        receipt_key,captured_event,observed_at,payload)
                     VALUES('conversation','thread',?1,?2,'',?3,?4,?5)",
                    rusqlite::params![
                        turn,
                        kind,
                        (*kind == "started").then_some(session.captured),
                        observed,
                        payload
                    ],
                )
                .unwrap();
            }
        }

        assert_eq!(super::convert_turn_rows(&database).unwrap(), 2);
        assert_eq!(super::convert_turn_rows(&database).unwrap(), 0);

        let turns = store.session_turns("conversation").unwrap();
        let read: Vec<_> = turns
            .iter()
            .map(|turn| {
                let usage = &turn.usage.as_ref().unwrap();
                (
                    turn.turn.as_str(),
                    turn.started_at,
                    turn.ended_at,
                    turn.status.as_deref(),
                    turn.captured_event,
                    usage.usage.total_input_tokens,
                    usage.usage.output_tokens,
                    usage.partial,
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                (
                    "first",
                    Some(at + 10),
                    Some(at + 30),
                    Some("completed"),
                    session.captured,
                    Some(100),
                    Some(10),
                    false
                ),
                // The second counts from where the first left the thread.
                (
                    "second",
                    Some(at + 40),
                    Some(at + 60),
                    Some("failed"),
                    session.captured,
                    Some(60),
                    Some(6),
                    false
                ),
            ]
        );
        // The input reads its turns as the rows said: it ended with the last.
        let pending = store
            .pending_inputs(
                None,
                None,
                None,
                None,
                (0, true, None),
                crate::sqlite::sessions::HistorySelection::Input(&input),
            )
            .unwrap();
        assert_eq!(pending.inputs.len(), 1);
        assert_eq!(pending.inputs[0].latest, at + 60);
        assert_eq!(
            store
                .recorded_turn_end("conversation", &"thread".into(), "second")
                .unwrap(),
            Some((at + 60, Some("failed".to_owned())))
        );
        // What was converted is gone.
        let left: i64 = store
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM session_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }
}
