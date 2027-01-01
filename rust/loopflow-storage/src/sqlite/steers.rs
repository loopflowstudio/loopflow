//! Context callbacks carry provider authority, independently of the attached client.
use std::path::Path;

use loopflow_model::id::{AgentProcessId, SteerId, WorkId};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::sessions::SESSION_GRAPH;
use super::work_local::work_wakes_itself_sql;
use super::SqliteStore;
use crate::process::SessionAttachment;
use crate::steer::{
    ConversationCandidate, Endpoints, Inbox, NativeBoundary, NativeTurn, PendingSteer, SavedSteer,
    ScopeAddress, SessionSteerPage, SessionSteerStatus, Steer, SteerAdapter, SteerDeliveryMode,
    SteerMessage, SteerOwner, SteerRecipient, SteerRecipients, SteerRetraction, SteerTask,
    SteerWake,
};
use crate::{StoreError, StoreResult};

// Keep JSON parsing off the other harnesses' idle and turn reads.
const AGY_SERVER_ATTACHED: &str = "CASE
    WHEN s.provider='agy' AND s.provider_thread IS NOT NULL AND json_valid(s.agent_command)
    THEN json_extract(s.agent_command,'$[1]') IS '--server' ELSE 0 END";

impl SqliteStore {
    /// A daemon tool names only its root conversation. Never guess between
    /// two live launches attached to the same conversation.
    pub fn antigravity_server_agent(&self, thread: &str) -> StoreResult<Option<AgentProcessId>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(&format!(
            "SELECT CASE WHEN count(*)=1 THEN min(s.agent_process_id) END
             FROM agent_sessions s WHERE s.provider_thread=?1 AND s.agent_process_id IS NOT NULL
               AND s.agent_ended_at IS NULL AND {AGY_SERVER_ATTACHED}"
        ))?;
        Ok(query.query_row([thread], |row| row.get(0))?)
    }

    /// The recorded launch argv of the Session's current agent process.
    pub fn agent_command(&self, adapter: &SteerAdapter) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT s.agent_command FROM agent_sessions s WHERE s.id=?1 AND s.agent_process_id=?2",
        )?;
        Ok(query
            .query_row(params![adapter.session, adapter.agent_process_id], |row| {
                row.get(0)
            })
            .optional()?
            .flatten())
    }

    pub fn reserve_steer_adapter(
        &self,
        session: &str,
        expected: &SessionAttachment,
    ) -> StoreResult<SteerAdapter> {
        self.with_session_attachment(session, expected, || {
            let conn = self.conn.lock().expect("store mutex poisoned");
            conn.execute(
                "INSERT INTO steer_adapters(agent_process_id,capability,created_at)
                 VALUES(?1,?2,unixepoch()) ON CONFLICT DO NOTHING",
                params![expected.agent_process_id, uuid::Uuid::new_v4().to_string()],
            )?;
            Ok(SteerAdapter {
                session: session.into(),
                agent_process_id: expected.agent_process_id.clone(),
                capability: conn.query_row(
                    "SELECT capability FROM steer_adapters WHERE agent_process_id=?1",
                    [&expected.agent_process_id],
                    |row| row.get(0),
                )?,
            })
        })
    }

    /// The Session's selected native conversation is the one record callbacks
    /// follow. A provider start in the owned process selects; activation sets
    /// only a missing selection; every other boundary must match it.
    pub fn with_provider_context<T>(
        &self,
        adapter: &SteerAdapter,
        thread: &str,
        boundary: NativeBoundary<'_>,
        write: impl FnOnce() -> StoreResult<T>,
    ) -> StoreResult<T> {
        let _fence = self.lock_session_dispatch(&adapter.session)?;
        // A turn in the selected, activated, already observed conversation
        // changes nothing; it takes no write lock. Any other answer goes
        // through the transaction, which checks again.
        if matches!(boundary, NativeBoundary::Turn | NativeBoundary::SavedTurn)
            && !thread.is_empty()
        {
            let conn = self.conn.lock().expect("store mutex poisoned");
            let current: Option<bool> = conn
                .query_row(
                    "SELECT s.provider_thread IS ?4 AND (NOT ?5 OR c.provider_thread IS ?4)
                 AND a.activated_at IS NOT NULL FROM steer_adapters a
                 JOIN agent_sessions s ON s.agent_process_id=a.agent_process_id
                 JOIN session_inputs c ON c.seq=s.current_capture
                 WHERE s.id=?1 AND a.agent_process_id=?2 AND a.capability=?3
                 AND s.agent_ended_at IS NULL",
                    params![
                        adapter.session,
                        adapter.agent_process_id,
                        adapter.capability,
                        thread,
                        matches!(boundary, NativeBoundary::SavedTurn)
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if current == Some(true)
                && super::provider_transitions::observed_in(&conn, &adapter.session, thread)?
            {
                drop(conn);
                return write();
            }
        }
        // Startup and /clear select a live conversation before it has history.
        let resume = match boundary {
            NativeBoundary::SavedTurn
            | NativeBoundary::Select {
                source: "resume" | "fork",
            } => self.resume_input(&adapter.session)?,
            _ => None,
        };
        {
            let mut conn = self.conn.lock().expect("store mutex poisoned");
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let selected: Option<Option<String>> = tx
                .query_row(
                    "SELECT s.provider_thread FROM steer_adapters a
                 JOIN agent_sessions s ON s.agent_process_id=a.agent_process_id
                 WHERE s.id=?1 AND a.agent_process_id=?2 AND a.capability=?3
                 AND s.agent_ended_at IS NULL",
                    params![
                        adapter.session,
                        adapter.agent_process_id,
                        adapter.capability
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            let selected = selected.ok_or_else(|| {
                StoreError::InvalidAuthority("Context adapter no longer owns this provider".into())
            })?;
            if thread.is_empty() {
                return Err(StoreError::InvalidAuthority(
                    "Context callback names no native conversation".into(),
                ));
            }
            match (boundary, selected.as_deref()) {
                (_, Some(current)) if current == thread => {}
                (NativeBoundary::Select { .. }, _) | (NativeBoundary::Activate { .. }, None) => {
                    tx.execute(
                        "UPDATE agent_sessions SET provider_thread=?2 WHERE id=?1",
                        params![adapter.session, thread],
                    )?;
                }
                (_, Some(current)) => {
                    return Err(StoreError::InvalidAuthority(format!(
                        "Context callback names native conversation {thread}; this Session selects {current}"
                    )));
                }
                (NativeBoundary::Turn | NativeBoundary::SavedTurn, None) => {
                    return Err(StoreError::InvalidAuthority(format!(
                        "Context callback names native conversation {thread}; this Session selects none yet"
                    )));
                }
            }
            let source = match boundary {
                NativeBoundary::Select { source } | NativeBoundary::Activate { source } => source,
                _ => "observed",
            };
            let mut history = Vec::from_iter(super::provider_transitions::observe_in(
                &tx,
                &adapter.session,
                thread,
                source,
            )?);
            if let Some((session, input, reference)) = resume.filter(|(_, _, reference)| {
                reference
                    .as_ref()
                    .is_none_or(|reference| reference.agent_session.as_str() != thread)
            }) {
                history.extend(super::sessions::retain_history_in(
                    &tx,
                    &session,
                    &[crate::session_record::provider_session_observation(
                        &session,
                        &input,
                        &thread.into(),
                        reference.and_then(|reference| reference.account_id),
                    )],
                )?);
            }
            tx.execute(
                "UPDATE steer_adapters SET activated_at=COALESCE(activated_at,unixepoch()) WHERE agent_process_id=?1",
                [&adapter.agent_process_id],
            )?;
            tx.commit()?;
            drop(conn);
            self.append_history("provider transition", &history);
        }
        write()
    }

    /// Native hooks report turn boundaries and work that outlives a reply.
    /// A retained provider capability cannot report for a replacement
    /// provider or a different native conversation.
    pub fn record_native_turn(
        &self,
        adapter: &SteerAdapter,
        thread: &str,
        yielded: bool,
        open_tools: Option<usize>,
    ) -> StoreResult<NativeTurn> {
        self.with_provider_context(adapter, thread, NativeBoundary::SavedTurn, || {
            let sql = format!(
                "SELECT s.interactive, COALESCE(act.open_tools,0),
                        s.starts_since_turn>0 OR s.last_started_at IS NOT NULL OR s.start_failure IS NOT NULL,
                        {AGY_SERVER_ATTACHED}, COALESCE(act.observed_at<>0 AND act.yielded=0,0)
                 FROM agent_sessions s {READER_ACTIVITY}
                 WHERE s.id=?1 AND s.agent_process_id=?2"
            );
            let (native, previous_work, reset_recovery, turn): (bool, usize, bool, NativeTurn) =
                self.conn.lock().expect("store mutex poisoned").query_row(
                    &sql,
                    params![adapter.session, adapter.agent_process_id],
                    |row| {
                        let turn = NativeTurn {
                            shared: row.get(3)?,
                            was_active: row.get(4)?,
                        };
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, turn))
                    },
                )?;
            // A headless run reports through the stream lf owns. A person's
            // conversation reports here, Codex's included: its AgentProcess is
            // an app-server lf spawned, but a native client takes the turns.
            if !native {
                return Ok(turn);
            }
            let attachment = self.session_attachment(&adapter.session)?.ok_or_else(|| {
                StoreError::InvalidAuthority("Native provider has no attachment".into())
            })?;
            if yielded && reset_recovery {
                // A finished turn is a conversation that runs: the recovery
                // pass counts its starts again from none, and starts the
                // first death after it at once.
                self.conn.lock().expect("store mutex poisoned").execute(
                    "UPDATE agent_sessions SET starts_since_turn=0,last_started_at=NULL,start_failure=NULL
                     WHERE id=?1 AND agent_process_id=?2",
                    params![adapter.session, adapter.agent_process_id],
                )?;
            }
            self.record_session_activity(
                &adapter.session,
                &attachment,
                &crate::session::SessionActivity {
                    preview: None,
                    observed_at: time::OffsetDateTime::now_utc().unix_timestamp(),
                    // An unavailable task registry cannot settle known work.
                    open_tools: open_tools.unwrap_or(previous_work),
                    pending_input: 0,
                    yielded,
                },
            )?;
            Ok(turn)
        })
    }

    /// Record a person's conversation as idle at its provider process's first
    /// boundary, whatever the process before it on this Session was doing: a
    /// new provider runs no turn until one starts. True when this boundary was
    /// the first. A held terminal's status stream may already have moved the
    /// reading to this process; with no turn read yet it is still 0. A
    /// headless run reports through the stream lf owns.
    pub fn record_first_boundary(&self, adapter: &SteerAdapter) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Only a boundary that will write takes the Machine's write lock: a
        // later boundary, a worker or a process with no steer capability reads.
        let first: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_sessions s
                WHERE s.id=?1 AND s.agent_process_id=?2 AND s.interactive=1
                  AND EXISTS(SELECT 1 FROM steer_adapters a
                    WHERE a.agent_process_id=?2 AND a.capability=?3)
                  AND NOT EXISTS(SELECT 1 FROM session_activity
                    WHERE session_id=?1 AND agent_process_id=?2 AND observed_at<>0))",
            params![
                adapter.session,
                adapter.agent_process_id,
                adapter.capability
            ],
            |row| row.get(0),
        )?;
        if !first {
            return Ok(false);
        }
        // The write repeats only what another connection can change between
        // the read and it: which process is current, and its own reading.
        let changed = conn.execute(
            "INSERT INTO session_activity(session_id,attachment_token,observed_at,open_tools,pending_input,yielded,agent_process_id)
             SELECT s.id,s.attachment_token,unixepoch(),0,0,1,s.agent_process_id FROM agent_sessions s
             WHERE s.id=?1 AND s.agent_process_id=?2
             ON CONFLICT(session_id) DO UPDATE SET agent_process_id=excluded.agent_process_id,
                yielded=1,open_tools=0,pending_input=0,observed_at=excluded.observed_at,
                program_status=CASE WHEN session_activity.agent_process_id IS excluded.agent_process_id THEN session_activity.program_status END,
                cpu_sampled_at=NULL,cpu_quiet_since=NULL,
                attachment_token=COALESCE(excluded.attachment_token,session_activity.attachment_token)
             WHERE session_activity.agent_process_id IS NOT excluded.agent_process_id OR session_activity.observed_at=0",
            params![adapter.session, adapter.agent_process_id],
        )?;
        Ok(changed > 0)
    }

    /// Save where an idle conversation takes messages: Claude's inbox key in
    /// `agent_inbox`, a wake socket in `agent_socket`. Written only
    /// when it changes, which is the answer.
    pub fn record_agent_inbox(&self, adapter: &SteerAdapter, inbox: &Inbox) -> StoreResult<bool> {
        let (column, path) = match inbox {
            Inbox::Claude(path) => ("agent_inbox", path),
            Inbox::Socket(path) => ("agent_socket", path),
        };
        let conn = self.conn.lock().expect("store mutex poisoned");
        // Hooks repeat the same address. Even a no-op UPDATE would wait
        // for the writer. Recheck the full predicate when taking the lock.
        let target = format!(
            "id=?1 AND agent_process_id=?2 AND {column} IS NOT ?3 AND EXISTS(
                SELECT 1 FROM steer_adapters WHERE agent_process_id=?2 AND capability=?4)"
        );
        let values = params![
            adapter.session,
            adapter.agent_process_id,
            path.to_string_lossy(),
            adapter.capability
        ];
        let needed: bool = conn
            .prepare_cached(&format!(
                "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE {target})"
            ))?
            .query_row(values, |row| row.get(0))?;
        if !needed {
            return Ok(false);
        }
        let mut update = conn.prepare_cached(&format!(
            "UPDATE agent_sessions SET {column}=?3 WHERE {target}"
        ))?;
        Ok(update.execute(values)? > 0)
    }

    /// Idle conversations, restricted to unfinished agents and, when
    /// given, one Session. The harness chooses which endpoint it can use.
    pub fn idle_conversation_candidates(
        &self,
        session: Option<&str>,
    ) -> StoreResult<Vec<ConversationCandidate>> {
        self.conversation_candidates(session, &idle_activity())
    }

    /// Every open interactive conversation, busy or idle, restricted to
    /// unfinished agents.
    pub fn open_conversation_candidates(&self) -> StoreResult<Vec<ConversationCandidate>> {
        self.conversation_candidates(None, "1")
    }

    fn conversation_candidates(
        &self,
        session: Option<&str>,
        activity: &str,
    ) -> StoreResult<Vec<ConversationCandidate>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let (index, filter) = match session {
            Some(_) => ("", "AND s.id=?1"),
            None => ("INDEXED BY agent_sessions_unended_agent", ""),
        };
        let mut statement = conn.prepare_cached(&format!(
            "SELECT s.id,s.agent_process_id,a.capability,s.provider_thread,s.cwd,
                s.provider,s.agent_endpoint,s.agent_inbox,s.agent_socket,t.id,
                s.agent_pid,s.agent_os_started_at,s.attached_pid,
                {AGY_SERVER_ATTACHED}
             FROM agent_sessions s {index}
             JOIN steer_adapters a ON a.agent_process_id=s.agent_process_id
             JOIN session_activity act ON act.session_id=s.id AND act.agent_process_id=s.agent_process_id
             {LIVE_TERMINAL}
             WHERE s.agent_process_id IS NOT NULL AND s.agent_ended_at IS NULL
               AND {activity} AND s.interactive=1
               AND (s.provider_thread IS NOT NULL OR t.id IS NOT NULL
                    OR (s.provider='agy' AND s.agent_socket IS NOT NULL))
               {filter}",
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(session), |row| {
            let path = |column| {
                row.get::<_, Option<String>>(column)
                    .map(|path| path.map(Into::into))
            };
            Ok(ConversationCandidate {
                adapter: SteerAdapter {
                    session: row.get(0)?,
                    agent_process_id: row.get(1)?,
                    capability: row.get(2)?,
                },
                thread: row.get(3)?,
                cwd: row.get::<_, String>(4)?.into(),
                provider: row.get(5)?,
                endpoints: Endpoints {
                    agy_server: row.get(13)?,
                    endpoint: path(6)?,
                    inbox: path(7)?,
                    socket: path(8)?,
                    held_terminal: row.get(9)?,
                },
                identity: row.get::<_, Option<u32>>(10)?.zip(row.get(11)?),
                attached_pid: row.get(12)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A woken conversation is in a turn until its next Stop says otherwise.
    pub fn record_woken(&self, adapter: &SteerAdapter) -> StoreResult<()> {
        self.record_wake_state(adapter, None)
    }

    /// The client failed after reserving the turn. Preserve open tools and
    /// never undo a replacement launch's activity.
    pub fn undo_wake(&self, adapter: &SteerAdapter, failure: &str) -> StoreResult<()> {
        self.record_wake_state(adapter, Some(failure))
    }

    fn record_wake_state(&self, adapter: &SteerAdapter, failure: Option<&str>) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE session_activity SET yielded=?3,observed_at=unixepoch()
             WHERE session_id=?1 AND agent_process_id=?2",
            params![adapter.session, adapter.agent_process_id, failure.is_some()],
        )?;
        set_wake_failure(&tx, adapter, failure)?;
        tx.commit()?;
        Ok(())
    }

    /// A Stop may arrive before the client that submitted the turn detaches.
    pub fn has_yielded(&self, adapter: &SteerAdapter) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM session_activity
             WHERE session_id=?1 AND agent_process_id=?2 AND yielded=1)",
        )?;
        Ok(
            query.query_row(params![adapter.session, adapter.agent_process_id], |row| {
                row.get(0)
            })?,
        )
    }

    /// Save a wake failure while its outgoing agent still owns the Session.
    pub fn record_wake_failure(&self, adapter: &SteerAdapter, failure: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        set_wake_failure(&conn, adapter, Some(failure))
    }

    /// The Session's current input with the resume reference published for
    /// it, if any.
    fn resume_input(
        &self,
        session: &str,
    ) -> StoreResult<
        Option<(
            crate::session::LfSession,
            String,
            Option<crate::session_record::ProviderSessionRef>,
        )>,
    > {
        let Some(session) = self.session(session)? else {
            return Ok(None);
        };
        let Some(input) = session.artifact_key.clone() else {
            return Ok(None);
        };
        let reference = self.input_provider_session(&input)?;
        Ok(Some((session, input, reference)))
    }
}

fn set_wake_failure(
    conn: &Connection,
    adapter: &SteerAdapter,
    failure: Option<&str>,
) -> StoreResult<()> {
    conn.execute(
        "UPDATE agent_sessions SET start_failure=?3
         WHERE id=?1 AND agent_process_id=?2 AND start_failure IS NOT ?3",
        params![adapter.session, adapter.agent_process_id, failure],
    )?;
    Ok(())
}

fn invalid(message: impl ToString) -> StoreError {
    StoreError::InvalidData(message.to_string())
}

pub(super) fn read_steer(row: &rusqlite::Row<'_>) -> rusqlite::Result<Steer> {
    Ok(Steer {
        id: row.get(0)?,
        sequence: row.get(1)?,
        source: row.get(2)?,
        revision: row.get(3)?,
        author: serde_json::from_str(&row.get::<_, String>(4)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                4,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        text: row.get(5)?,
    })
}

impl SteerOwner {
    fn scope(&self) -> (&'static str, &str) {
        match self {
            Self::Task(task) => ("task", task.as_str()),
            Self::Wave(wave) => ("wave", wave.as_str()),
            Self::Repository(repo) => ("repository", repo),
        }
    }

    /// Only a new direct Task steer adds an event, even on a retried arrival.
    pub(super) fn save(
        &self,
        tx: &Connection,
        source: &str,
        revision: &str,
        author: &loopflow_model::durable::Author,
        message: SteerMessage<'_>,
    ) -> StoreResult<Steer> {
        let save = || save_in(tx, self.scope(), source, revision, author, message);
        let Self::Task(task) = self else {
            return save();
        };
        let saved: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM steers WHERE source=?1 AND revision=?2)",
            params![source, revision],
            |row| row.get(0),
        )?;
        let steer = save()?;
        if !saved {
            super::children::insert_task_event_in(
                tx,
                task,
                &crate::work::task::TaskEventKind::Steer {
                    steer_id: steer.id.clone(),
                },
            )?;
        }
        Ok(steer)
    }
}

pub(super) const COLUMNS: &str = "p.id,p.seq,p.source,p.revision,p.author,p.text";

fn owner_column(scope: &str) -> StoreResult<&'static str> {
    match scope {
        "task" => Ok("task_id"),
        "wave" => Ok("wave_id"),
        "repository" => Ok("repo"),
        "session" => Ok("session_id"),
        _ => Err(invalid("Unsupported steer owner")),
    }
}

/// Callers supply exactly one existing source owner; these columns are private,
/// never a wire target or a second Work hierarchy.
pub(super) fn save_in(
    conn: &Connection,
    owner: (&str, &str),
    source: &str,
    revision: &str,
    author: &loopflow_model::durable::Author,
    message: SteerMessage<'_>,
) -> StoreResult<Steer> {
    let SteerMessage {
        text,
        delivery,
        sender_session,
        ..
    } = message;
    if text.trim().is_empty() {
        return Err(invalid("Steer text cannot be empty"));
    }
    let column = owner_column(owner.0)?;
    conn.execute(
        &format!(
            "INSERT INTO steers(id,{column},source,revision,author,text,created_at,delivery_mode,sender_session_id)
        VALUES(?1,?2,?3,?4,?5,?6,unixepoch(),?7,?8) ON CONFLICT(source,revision) DO NOTHING"
        ),
        params![
            uuid::Uuid::new_v4().to_string(),
            owner.1,
            source,
            revision,
            serde_json::to_string(author)?,
            text,
            delivery.as_str(),
            sender_session
        ],
    )?;
    // This transaction holds the write lock, so a hook that checks after this
    // touch waits for the commit before claiming pending steers.
    if let Some(home) = conn
        .path()
        .filter(|path| !path.is_empty())
        .and_then(|path| Path::new(path).parent())
    {
        let marker = match owner.0 {
            "task" => crate::steer_markers::task_marker(home, owner.1),
            "session" => crate::steer_markers::session_marker(home, owner.1),
            _ => crate::steer_markers::latest_marker(home),
        };
        crate::steer_markers::touch(&marker)
            .map_err(|error| invalid(format!("Mark saved steer for hooks: {error}")))?;
    }
    let (result, same_owner) = conn.query_row(
        &format!(
            "SELECT {COLUMNS},p.{column} IS ?3 AND p.delivery_mode=?4
                  FROM steers p WHERE p.source=?1 AND p.revision=?2"
        ),
        params![source, revision, owner.1, delivery.as_str()],
        |row| Ok((read_steer(row)?, row.get::<_, bool>(6)?)),
    )?;
    if !same_owner || result.text != text || result.author != *author {
        return Err(invalid(
            "Steer revision already has different contents or ownership",
        ));
    }
    Ok(result)
}

// UNION terminates even if a malformed parent chain has a cycle.
const PARENTS: &str = "UNION SELECT t.parent_task_id FROM work_ancestors a
    CROSS JOIN tasks t ON t.id=a.id WHERE t.parent_task_id IS NOT NULL";
const LATEST: &str = "NOT EXISTS(SELECT 1 FROM steers newer
    WHERE newer.source=p.source AND newer.seq>p.seq)";

/// Recorded replies to this Work or its Sessions, oldest first, including
/// delivered replies. A Task Session's Wave does not own its replies.
pub fn read_work_replies_at(database: &Path, work: &WorkId) -> StoreResult<Vec<String>> {
    if !database.try_exists().map_err(invalid)? {
        return Ok(Vec::new());
    }
    let mut conn = super::open_unmigrated(database)?;
    let snapshot = conn.savepoint()?;
    if !snapshot.table_exists(Some("main"), "steers")?
        || !snapshot.table_exists(Some("main"), "agent_sessions")?
    {
        return Ok(Vec::new());
    }
    // Breakpoint replies reach the next step by handoff, so they have no
    // steer. Use comment times on both sides to order same-second edits.
    let (time, join, comments) = if snapshot.table_exists(Some("main"), "task_comments")? {
        (
            "coalesce(unixepoch(c.created_at,'subsec'),p.created_at)",
            "LEFT JOIN task_comments c ON p.source LIKE 'comment:%' AND c.id=substr(p.source,9)",
            "UNION ALL
             SELECT c.body,unixepoch(c.created_at,'subsec'),0,c.id FROM task_comments c
             WHERE c.task_id=?1
               AND instr(c.body,'<!-- loopflow-breakpoint:')>0
               AND instr(c.body,'<!-- loopflow-progress:')=0
               AND json_extract(c.author,'$.kind')!='integration'
               AND NOT EXISTS(SELECT 1 FROM steers s WHERE s.source='comment:'||c.id)",
        )
    } else {
        ("p.created_at", "", "")
    };
    // Unary + keeps SQLite on agent_sessions_wave instead of scanning every
    // Session without a Task.
    let mut query = snapshot.prepare(&format!(
        "SELECT p.text,{time} AS recorded,p.seq,p.id FROM steers p {join}
         WHERE (p.task_id=?1 OR p.wave_id=?1 OR p.session_id IN (
             SELECT id FROM agent_sessions WHERE task_id=?1
             UNION ALL SELECT id FROM agent_sessions WHERE wave_id=?1 AND +task_id IS NULL
         )) AND p.retracted_at IS NULL AND {LATEST} AND {SHARED_SOURCE}
         AND p.source NOT LIKE 'task-definition:%' AND p.source NOT LIKE 'ownership:%'
         AND p.source NOT LIKE 'checkpoint:%' AND p.source NOT LIKE 'ci-fix:%'
         {comments} ORDER BY recorded,seq,id"
    ))?;
    let rows = query.query_map([work], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// A sibling's receipt counts only for Tasks created after the direction.
// Direct Task steers and readers outside a Task retain their shared history.
const READ_FOR_TASK: &str = "(p.task_id IS NOT NULL OR t.id IS NULL
    OR p.created_at<t.created_at OR (o.task_id=t.id AND o.primary_scope IS NULL))";
const DELIVERED: &str = "SELECT 1 FROM steer_delivered d JOIN agent_sessions o ON o.id=d.session_id
    WHERE d.steer_id=p.id AND d.delivered_at IS NOT NULL";

/// The steers that apply to Session `?1`, as CTE `applicable`.
fn scopes(filter: &str) -> String {
    // Membership is derived here; receipts alone retain delivery state.
    // Reuse Task inventory's association rule: the Session's recorded Task.
    format!(
        "WITH RECURSIVE member_tasks(id) AS MATERIALIZED (
        SELECT s.task_id FROM agent_sessions s WHERE s.id=?1 AND s.task_id IS NOT NULL AND {}
        ), conducted_tasks(id) AS MATERIALIZED (
        SELECT c.id FROM agent_sessions s CROSS JOIN tasks c ON c.parent_task_id=({conducted_parent})
        WHERE s.id=?1
        ), work_ancestors(id) AS (
        SELECT id FROM member_tasks
        UNION SELECT coalesce(task_id,wave_id) FROM agent_sessions
              WHERE id=?1 AND primary_scope='wave'
        UNION SELECT wave_id FROM agent_sessions WHERE id=?1 AND wave_id IS NOT NULL
              AND primary_scope IS NOT 'wave' AND NOT EXISTS(SELECT 1 FROM member_tasks)
        {PARENTS}
        ), applicable(id) AS (
        SELECT p.id FROM agent_sessions me
        LEFT JOIN tasks t ON t.id=(SELECT id FROM member_tasks)
        CROSS JOIN steers p
        WHERE me.id=?1 AND {filter} p.retracted_at IS NULL AND
        -- A notice (`notice:<Task>:<key>`) is owned by the Task it is about
        -- and read by the conversations that conduct it, never by its own.
        (p.session_id=?1 OR (p.task_id IN member_tasks AND p.source NOT LIKE 'notice:%')
         OR (p.task_id IN conducted_tasks AND p.source LIKE 'notice:%')
         OR p.wave_id IN work_ancestors
         OR (me.primary_scope='wave' AND p.task_id=me.task_id AND {SHARED_SOURCE})
         OR p.repo=me.repo)
        AND p.sender_session_id IS NOT ?1
        AND {LATEST}
        -- A Task update (`update:<writer Session or ->:<key>`) is for the
        -- Task's interactive conversations, never the Session that caused it.
        AND ({SHARED_SOURCE} OR (me.interactive AND p.source NOT LIKE 'update:'||?1||':%'))
        AND (p.source NOT LIKE 'breakpoint:%' OR ({conductor} IS NULL AND p.revision=(
            SELECT json_extract(g.checkpoint,'$.id') FROM task_primary_sessions tp
            JOIN primary_runs g ON g.task_id=tp.task_id
            JOIN tasks t ON t.id=tp.task_id
            JOIN agent_sessions s ON s.id=tp.session_id
            WHERE tp.task_id=p.task_id AND tp.session_id=?1 AND s.interactive=1
            AND s.completed_at IS NULL AND s.moved_to_machine_id IS NULL AND {open})))
        -- A conversation leaves the next worker its own copy and vice versa.
        AND (p.session_id=?1 OR p.created_at>=me.created_at
         OR NOT EXISTS({DELIVERED} AND o.id!=me.id
             AND o.interactive=me.interactive AND {READ_FOR_TASK}))
        )",
        super::task_work::counts_for_task("s"),
        conducted_parent = super::task_work::conducted_parent("s"),
        open = super::durable::task_open_sql("t"),
        conductor = super::runs::checkpoint_session_sql("p.task_id"),
    )
}

/// A claim whose hook never stamped it lapses after this long, and the steer
/// is printed again: a hook has ten seconds to run.
const CLAIM_SECS: i64 = 15;

/// The applicable steers Session `?1` has not read: no row, or a claim that
/// lapsed unstamped.
fn unread() -> String {
    format!(
        "{} SELECT {COLUMNS} FROM applicable a JOIN steers p ON p.id=a.id
        WHERE NOT EXISTS(SELECT 1 FROM steer_delivered d WHERE d.session_id=?1 AND d.steer_id=a.id
            AND (d.delivered_at IS NOT NULL OR d.claimed_at>unixepoch()-{CLAIM_SECS}))",
        scopes("")
    )
}

/// The unread steers that name Session `?1`: its own, direction to a Work
/// it is primary for, or a child notice to its conductor.
/// An opening takes its unread steers when one names it.
fn naming() -> String {
    format!("{} AND {}", unread(), names_session())
}

// A held Task keeps its review unread until its primary's next turn.
const WAKE_DELIVERABLE: &str = "(p.source NOT LIKE 'breakpoint:%' OR NOT EXISTS(
    SELECT 1 FROM work_local hold WHERE hold.work_id=p.task_id AND hold.paused_at IS NOT NULL))";
const PASSIVE_UPDATE: &str = "p.source LIKE 'update:%'";

pub(super) fn waking(named: bool) -> String {
    let pending = if named { naming() } else { unread() };
    format!("{pending} AND {}", can_wake())
}

fn can_wake() -> String {
    // Directions and the Task's own checkpoint can interrupt an idle
    // conversation only while attended. Parent notices stay actionable.
    format!(
        "({WAKE_DELIVERABLE} AND NOT ({PASSIVE_UPDATE})
          AND (p.task_id IS NULL OR p.source LIKE 'notice:%' OR {attended}))",
        attended = work_wakes_itself_sql("p.task_id"),
    )
}

// A broadcast addresses its live primary directly. Other readers take it
// at a boundary. Named Work can be recorded under either Work key.
const ADDRESSES_SESSION: &str = "(p.session_id=?1 OR EXISTS(
    SELECT 1 FROM agent_sessions me WHERE me.id=?1 AND me.completed_at IS NULL
      AND me.agent_process_id IS NOT NULL AND me.agent_ended_at IS NULL
      AND ((me.primary_scope='repository' AND p.repo=me.repo)
        OR (me.primary_scope='wave' AND (p.wave_id=coalesce(me.task_id,me.wave_id)
                                        OR p.task_id=me.task_id)))))";
const TASK_CONVERSATION: &str = "(
    (p.source NOT LIKE 'update:%' AND p.source NOT LIKE 'notice:%'
        AND p.task_id IN (SELECT task_id FROM task_primary_sessions WHERE session_id=?1))
    OR (p.source LIKE 'notice:%' AND p.task_id IN conducted_tasks AND (
        (SELECT primary_scope FROM agent_sessions WHERE id=?1)='wave'
        OR EXISTS(SELECT 1 FROM tasks c JOIN task_primary_sessions t ON t.task_id=c.parent_task_id
                  WHERE c.id=p.task_id AND t.session_id=?1))))";

// Find the addressed Session, Work primary, or conductor from the steer side.
// Include passive updates for receipts; `can_start` excludes them for wakes.
// Keep the Wave lookups separate so each joins by its recorded Work key.
const NAMED_SESSIONS: &str = "named_sessions(steer_id,session_id) AS (
    SELECT incoming.id,incoming.session_id FROM saved incoming WHERE incoming.session_id IS NOT NULL
    UNION
    SELECT incoming.id,t.session_id FROM saved incoming
    LEFT JOIN tasks c ON incoming.source LIKE 'notice:%' AND c.id=incoming.task_id
    CROSS JOIN task_primary_sessions t ON t.task_id=(
        CASE WHEN incoming.source LIKE 'notice:%' THEN c.parent_task_id ELSE incoming.task_id END)
    UNION
    SELECT incoming.id,s.id FROM saved incoming CROSS JOIN tasks c ON c.id=incoming.task_id
    CROSS JOIN agent_sessions s ON s.task_id=c.parent_task_id
    WHERE incoming.source LIKE 'notice:%' AND s.primary_scope='wave' AND s.completed_at IS NULL
    UNION
    SELECT incoming.id,s.id FROM saved incoming CROSS JOIN tasks c ON c.id=incoming.task_id
    CROSS JOIN agent_sessions s ON s.wave_id=c.parent_task_id
    WHERE incoming.source LIKE 'notice:%' AND s.primary_scope='wave' AND s.completed_at IS NULL
      AND s.task_id IS NULL
)";

fn names_session() -> String {
    format!("({ADDRESSES_SESSION} OR {TASK_CONVERSATION})")
}

/// The steer is shared with workers as well as interactive conversations.
const SHARED_SOURCE: &str = "(p.source NOT LIKE 'update:%' AND p.source NOT LIKE 'notice:%'
    AND p.source NOT LIKE 'breakpoint:%')";
// A Task direction may open a watched manual primary only when no Run is
// running in its checkout.
// Checkpoint reviews and child conductor notices reopen previously started
// conversations (including dormant conductors). A Task primary hears its
// children only while its own Work is attended; a Wave primary always does.
fn can_start() -> String {
    format!(
        "(s.interactive=1 AND s.moved_to_machine_id IS NULL
          AND {can_wake}
          AND (p.session_id=s.id
            OR (s.completed_at IS NULL
                AND ((p.source LIKE 'notice:%' AND s.agent_process_id IS NOT NULL
                      AND (s.primary_scope='wave'
                           OR EXISTS(SELECT 1 FROM tasks c JOIN task_primary_sessions t ON t.task_id=c.parent_task_id
                                     WHERE c.id=p.task_id AND t.session_id=s.id AND {parent_attended})))
                     OR (p.task_id=(SELECT task_id FROM task_primary_sessions WHERE session_id=s.id)
                         AND (({SHARED_SOURCE}
                               AND NOT EXISTS({open_graphs}))
                              OR (p.source LIKE 'breakpoint:%' AND s.agent_process_id IS NOT NULL)))))))",
        can_wake = can_wake(),
        open_graphs = super::task_work::task_open_graph_pairs("p.task_id"),
        parent_attended = work_wakes_itself_sql("t.task_id"),
    )
}

// MAX ignores ineligible steers (NULL) and favors a start still in the queue.
fn queued_start() -> String {
    format!("CASE WHEN {} THEN {NEW_TO_WATCHER} END", can_start())
}

// A direct resume can still name the last holder. Receipts and delivery
// must agree on whether that terminal is still open.
const LIVE_TERMINAL: &str =
    "LEFT JOIN held_terminals t ON t.id=s.held_terminal_id AND t.ended_at IS NULL";

fn recipient_can_wake() -> String {
    format!(
        "({} AND (t.id IS NOT NULL OR COALESCE({},0)))",
        can_wake(),
        names_session(),
    )
}

const NEW_TO_WATCHER: &str = "p.seq>(SELECT seq FROM steer_wake_reading WHERE id=1)";

// Only a restart would kill Antigravity's timers and background tools.
fn idle_activity() -> String {
    format!("act.yielded=1 AND (s.provider IS NOT 'agy' OR act.open_tools=0 OR ({AGY_SERVER_ATTACHED}))")
}

const READER_ACTIVITY: &str = "LEFT JOIN session_activity act
    ON act.session_id=s.id AND act.agent_process_id=s.agent_process_id";
const PENDING_RECEIPTS: &str = "FROM applicable a
    LEFT JOIN steer_delivered d ON d.session_id=?1 AND d.steer_id=a.id";

fn reader_columns() -> String {
    format!(
        "s.id,s.interactive,
        CASE WHEN s.agent_ended_at IS NULL THEN s.agent_pid END AS pid,s.agent_os_started_at,
        s.start_failure,t.id IS NULL AS chat,s.title,s.skill,
        COALESCE({},0) AS idle,{SESSION_GRAPH} IS NOT NULL AS graph_step,
        (s.completed_at IS NOT NULL OR s.agent_ended_at IS NOT NULL) AS ended",
        idle_activity()
    )
}

fn read_recipient(row: &rusqlite::Row<'_>) -> rusqlite::Result<SteerRecipient> {
    let interactive = row.get("interactive")?;
    let graph_step = row.get("graph_step")?;
    Ok(SteerRecipient {
        session: row.get("id")?,
        interactive,
        identity: row
            .get::<_, Option<u32>>("pid")?
            .zip(row.get("agent_os_started_at")?),
        start_failure: row.get("start_failure")?,
        chat: row.get("chat")?,
        title: row.get("title")?,
        skill: row.get("skill")?,
        idle: row.get("idle")?,
        graph_step,
        finished_batch: !interactive && !graph_step && row.get("ended")?,
        addressed: row.get("addressed")?,
        task_conversation: row.get("task_conversation")?,
        claimed: row.get("claimed")?,
        delivered: row.get("delivered")?,
        queued_start: row.get("queued_start")?,
        can_wake: row.get("can_wake")?,
        starting_step: None,
    })
}

/// A Task's next worker gets its own copy until a worker reads the steer.
fn steer_task(conn: &Connection, steer: &SteerId) -> StoreResult<Option<SteerTask>> {
    let forecast = conn
        .prepare_cached(&format!(
            "SELECT p.task_id, CASE WHEN {SHARED_SOURCE} AND g.step!='end'
               AND NOT EXISTS({DELIVERED} AND o.interactive=0)
               THEN json_extract(g.graph,'$.name') END
             FROM steers p LEFT JOIN primary_runs g ON g.task_id=p.task_id
             WHERE p.id=?1 AND p.task_id IS NOT NULL"
        ))?
        .query_row([steer], |row| Ok((row.get::<_, WorkId>(0)?, row.get(1)?)))
        .optional()?;
    let Some((id, next_graph)) = forecast else {
        return Ok(None);
    };
    Ok(Some(SteerTask {
        identifier: super::children::short_task_id(conn, &id)?.ok_or(StoreError::NotFound)?,
        state: super::durable::task_state_in(conn, &id)?,
        next_graph,
    }))
}

impl SqliteStore {
    pub fn save_wave_steer(
        &self,
        wave: &loopflow_model::id::WaveId,
        author: &str,
        text: &str,
        delivery: SteerDeliveryMode,
    ) -> StoreResult<Steer> {
        self.save_scope_steer(
            ScopeAddress::Wave(wave),
            author,
            SteerMessage::unkeyed(text, delivery),
        )
    }

    pub fn save_repository_steer(
        &self,
        repo: &crate::address::CanonicalRepo,
        author: &str,
        text: &str,
        delivery: SteerDeliveryMode,
    ) -> StoreResult<Steer> {
        self.save_scope_steer(
            ScopeAddress::Repository(repo),
            author,
            SteerMessage::unkeyed(text, delivery),
        )
    }

    pub fn save_session_steer(
        &self,
        session: &str,
        author: &str,
        text: &str,
        delivery: SteerDeliveryMode,
    ) -> StoreResult<Steer> {
        self.save_scope_steer(
            ScopeAddress::Session(session),
            author,
            SteerMessage::unkeyed(text, delivery),
        )
    }

    /// Unread Task and ancestor direction, oldest first. Receipts stay here.
    pub fn pending_task_steers(&self, task: &WorkId) -> StoreResult<Vec<PendingSteer>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut query = conn.prepare(&format!(
            "WITH RECURSIVE work_ancestors(id) AS (SELECT ?1 {PARENTS})
             SELECT COALESCE(p.task_id,p.wave_id,r.id),p.source,p.revision,p.author,p.text,p.delivery_mode,p.sender_session_id
             FROM tasks t LEFT JOIN repository_plans r ON r.id=t.repository_id AND r.selected=1
             CROSS JOIN steers p
             WHERE t.id=?1 AND (p.task_id=t.id OR p.wave_id IN work_ancestors OR p.repo=r.repo)
               AND p.retracted_at IS NULL AND {SHARED_SOURCE} AND {LATEST}
               AND NOT EXISTS({DELIVERED} AND {READ_FOR_TASK})
             ORDER BY p.seq"
        ))?;
        let mut rows = query.query([task.as_str()])?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next()? {
            pending.push(PendingSteer {
                sender_session_id: row.get(6)?,
                work_id: row.get(0)?,
                source: row.get(1)?,
                revision: row.get(2)?,
                author: serde_json::from_str(&row.get::<_, String>(3)?)?,
                text: row.get(4)?,
                delivery: serde_json::from_value(serde_json::Value::String(row.get(5)?))?,
            });
        }
        Ok(pending)
    }

    /// Resolve the portable owner against this Machine's hierarchy before
    /// placement. A missing Wave must never turn into a wakeable Task steer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn place_moved_task_steers(
        &self,
        task: &WorkId,
        steers: &[PendingSteer],
    ) -> StoreResult<()> {
        if steers.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        place_moved_steers_in(&tx, task, steers)?;
        tx.commit()?;
        Ok(())
    }

    /// Withdraw a steer no Session has claimed, so none ever reads it.
    /// `None` when no such steer exists here.
    pub fn retract_steer(&self, steer: &SteerId) -> StoreResult<Option<SteerRetraction>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: Option<(Option<i64>, bool)> = tx
            .query_row(
                "SELECT retracted_at, EXISTS(SELECT 1 FROM steer_delivered WHERE steer_id=?1)
                 FROM steers WHERE id=?1",
                [steer],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let retraction = match found {
            None => return Ok(None),
            Some((Some(at), _)) => SteerRetraction::AlreadyRetracted { at },
            Some((None, true)) => SteerRetraction::Claimed,
            Some((None, false)) => SteerRetraction::Retracted {
                at: tx.query_row(
                    "UPDATE steers SET retracted_at=unixepoch() WHERE id=?1 RETURNING retracted_at",
                    [steer],
                    |row| row.get(0),
                )?,
            },
        };
        tx.commit()?;
        Ok(Some(retraction))
    }

    /// `steer` with its owner and claim, as retraction judges it. `None`
    /// when it was never saved here.
    pub fn saved_steer(&self, steer: &SteerId) -> StoreResult<Option<SavedSteer>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {COLUMNS},p.session_id,COALESCE(p.task_id,p.wave_id,p.project_id,r.id),
                    p.retracted_at,EXISTS(SELECT 1 FROM steer_delivered WHERE steer_id=p.id)
             FROM steers p
             LEFT JOIN repository_plans r ON r.repo=p.repo AND r.selected=1
             WHERE p.id=?1"
        ))?;
        Ok(stmt
            .query_row([steer], |row| {
                Ok(SavedSteer {
                    steer: read_steer(row)?,
                    session: row.get(6)?,
                    work: row.get(7)?,
                    retracted_at: row.get(8)?,
                    claimed: row.get(9)?,
                })
            })
            .optional()?)
    }

    pub fn save_task_update_steer(
        &self,
        task: &WorkId,
        source: &str,
        revision: &str,
        text: &str,
    ) -> StoreResult<Steer> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let steer = SteerOwner::Task(task.clone()).save(
            &tx,
            source,
            revision,
            &loopflow_model::durable::Author::Named("loopflow".into()),
            SteerMessage::unkeyed(text, SteerDeliveryMode::Immediate),
        )?;
        tx.commit()?;
        Ok(steer)
    }

    /// The steer `source` at `revision` derived, whichever scope owns it.
    pub fn steer_by_source(&self, source: &str, revision: &str) -> StoreResult<Option<Steer>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM steers p WHERE p.source=?1 AND p.revision=?2"
        ))?;
        let steer = stmt
            .query_row(params![source, revision], read_steer)
            .optional()?;
        Ok(steer)
    }

    pub fn save_scope_steer(
        &self,
        scope: ScopeAddress<'_>,
        author: &str,
        message: SteerMessage<'_>,
    ) -> StoreResult<Steer> {
        let repo;
        let owner = match scope {
            ScopeAddress::Session(id) => ("session", id),
            ScopeAddress::Wave(wave) => ("wave", wave.as_str()),
            ScopeAddress::Repository(address) => {
                repo = address.to_string();
                ("repository", repo.as_str())
            }
        };
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(request) = message.request {
            request.require_new(&tx)?;
        }
        let steer = save_in(
            &tx,
            owner,
            &uuid::Uuid::new_v4().to_string(),
            "1",
            &loopflow_model::durable::Author::Named(author.into()),
            SteerMessage {
                sender_session: None,
                ..message
            },
        )?;
        if let Some(request) = message.request {
            request.saved(&tx, &steer.id, None)?;
        }
        // Reads and callbacks reconcile their own Session, including steers
        // saved before it existed. Publishing need not scan unrelated Sessions.
        tx.commit()?;
        Ok(steer)
    }

    /// Whether `session` has a steer to read. Hooks and the server ask often;
    /// nearly always the answer is no, and it takes no write lock.
    pub fn has_undelivered_steers(&self, session: &str) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(
            conn.query_row(&format!("SELECT EXISTS({})", unread()), [session], |row| {
                row.get(0)
            })?,
        )
    }

    /// Whether an idle conversation has a steer that can open a turn.
    /// Task updates wait for a turn opened for another reason. A chat wakes
    /// only for steers naming it.
    pub fn has_steers_to_wake(&self, session: &str, chat: bool) -> StoreResult<bool> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn.query_row(
            &format!("SELECT EXISTS({})", waking(chat)),
            [session],
            |row| row.get(0),
        )?)
    }

    /// Readers of this steer among unfinished agents, plus the Session it
    /// names and any Session that already has a delivery record for it.
    pub fn steer_recipients(&self, steer: &SteerId) -> StoreResult<SteerRecipients> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let read = conn.savepoint()?;
        recipients_in(&read, steer)
    }

    /// What a steer to `work` is saved on; preview and delivery share it.
    /// A move preserves this owner for unread Task and ancestor direction.
    pub fn steer_owner(&self, work: &WorkId) -> StoreResult<Option<SteerOwner>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        work_steer_owner(&conn, work, None)
    }

    /// Who would read a steer saved now to `target`: the steer is saved,
    /// read by the resolver delivery uses, and rolled back, so preview and
    /// delivery cannot disagree. `None` when the target is not here.
    pub fn preview_steer_recipients(
        &self,
        target: &loopflow_model::contract::SteerTarget,
    ) -> StoreResult<Option<SteerRecipients>> {
        use loopflow_model::contract::SteerTarget;
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // A deferred read snapshot cannot upgrade after another writer commits.
        let preview = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owner = match target {
            SteerTarget::Session { session_id } => preview
                .query_row(
                    "SELECT id FROM agent_sessions WHERE id=?1",
                    [session_id.as_str()],
                    |row| Ok(("session", row.get::<_, String>(0)?)),
                )
                .optional()?,
            SteerTarget::Work { work_id } => {
                work_steer_owner(&preview, work_id, None)?.map(|owner| {
                    let (scope, id) = owner.scope();
                    (scope, id.to_owned())
                })
            }
            _ => return Err(invalid("Unsupported steer target")),
        };
        let Some((scope, owner)) = owner else {
            return Ok(None);
        };
        let column = owner_column(scope)?;
        // No hook marker: nothing is saved once the transaction rolls back.
        let steer: SteerId = preview.query_row(
            &format!(
                "INSERT INTO steers(id,{column},source,revision,author,text,created_at,delivery_mode)
                 VALUES(?1,?2,?1,'1',?3,'preview',unixepoch(),'immediate') RETURNING id"
            ),
            params![
                uuid::Uuid::new_v4().to_string(),
                owner,
                serde_json::to_string(&loopflow_model::durable::Author::User)?
            ],
            |row| row.get(0),
        )?;
        let recipients = recipients_in(&preview, &steer)?;
        preview.rollback()?;
        Ok(Some(recipients))
    }
}

/// A Wave also has a tasks row. Its steer belongs to the wider Wave scope.
/// During a move only owners in the arriving Task's local scope qualify.
pub(super) fn place_moved_steers_in(
    tx: &rusqlite::Transaction<'_>,
    task: &WorkId,
    steers: &[PendingSteer],
) -> StoreResult<()> {
    for steer in steers {
        let Some(owner) = work_steer_owner(tx, &steer.work_id, Some(task))? else {
            tracing::warn!(source = %steer.source, work = %steer.work_id, %task,
                "Skipping moved steer outside the Task's local ancestry");
            continue;
        };
        owner.save(
            tx,
            &steer.source,
            &steer.revision,
            &steer.author,
            SteerMessage {
                sender_session: steer.sender_session_id.as_ref(),
                ..SteerMessage::unkeyed(&steer.text, steer.delivery)
            },
        )?;
    }
    Ok(())
}

fn work_steer_owner(
    conn: &Connection,
    work: &WorkId,
    moving: Option<&WorkId>,
) -> StoreResult<Option<SteerOwner>> {
    Ok(conn
        .prepare_cached(&format!(
            "WITH RECURSIVE work_ancestors(id) AS (SELECT ?2 {PARENTS})
             SELECT repo,NULL,NULL FROM repository_plans WHERE id=?1 AND selected=1
                AND (?2 IS NULL OR id=(SELECT repository_id FROM tasks WHERE id=?2))
             UNION ALL SELECT NULL,id,NULL FROM waves WHERE id=?1
                AND (?2 IS NULL OR id IN work_ancestors)
             UNION ALL SELECT NULL,NULL,id FROM tasks WHERE id=?1 AND (?2 IS NULL OR id=?2)
             LIMIT 1"
        ))?
        .query_row(params![work, moving.map(WorkId::as_str)], |row| {
            if let Some(repo) = row.get(0)? {
                Ok(SteerOwner::Repository(repo))
            } else if let Some(wave) = row.get(1)? {
                Ok(SteerOwner::Wave(wave))
            } else {
                Ok(SteerOwner::Task(row.get::<_, WorkId>(2)?))
            }
        })
        .optional()?)
}

/// Readers of saved steer `steer` among unfinished agents, plus the Session
/// it names and any Session that already has a delivery record for it.
fn recipients_in(read: &Connection, steer: &SteerId) -> StoreResult<SteerRecipients> {
    // A step's capture can be saved before its AgentProcess is attached.
    // Read the latest step and its Session through their indexed owners.
    let sessions = read.prepare_cached(&format!(
            "WITH saved AS MATERIALIZED (
                 SELECT id,session_id,task_id,source FROM steers WHERE id=?1
             ), {NAMED_SESSIONS}, starting_workers AS MATERIALIZED (
                 SELECT s.id,gs.pid,gs.os_started_at
                 FROM saved p
                 CROSS JOIN run_attempts g INDEXED BY run_attempts_unended ON g.task_id=p.task_id
                 CROSS JOIN run_steps gs ON gs.seq=(
                     SELECT MAX(seq) FROM run_steps WHERE graph_lf_process_id=g.lf_process_id)
                 CROSS JOIN session_inputs c ON c.lf_process_id=gs.lf_process_id
                 CROSS JOIN agent_sessions s ON s.id=c.session_id AND s.current_capture=c.seq
                 WHERE g.ended_at IS NULL AND gs.ended_at IS NULL
                   AND gs.pid IS NOT NULL AND gs.os_started_at IS NOT NULL
                   AND s.interactive=0 AND s.completed_at IS NULL
                   AND s.agent_pid IS NULL AND s.agent_ended_at IS NULL
             ), candidates(id) AS (
                 SELECT s.id FROM saved p JOIN agent_sessions s INDEXED BY agent_sessions_unended_agent
                   ON p.session_id IS NULL AND s.agent_process_id IS NOT NULL AND s.agent_ended_at IS NULL
                 UNION SELECT session_id FROM named_sessions
                 UNION SELECT session_id FROM steer_delivered WHERE steer_id=?1
                 UNION SELECT id FROM starting_workers
             )
             SELECT candidate.id,w.pid,w.os_started_at FROM candidates candidate
             LEFT JOIN starting_workers w ON w.id=candidate.id
             ORDER BY candidate.id",
        ))?
        .query_map([steer], |row| {
            let session: String = row.get(0)?;
            let launcher = row.get::<_, Option<u32>>(1)?.zip(row.get::<_, Option<i64>>(2)?);
            Ok((session, launcher))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut recipient = read.prepare_cached(&format!(
        "{} SELECT {columns}, COALESCE({ADDRESSES_SESSION},0) AS addressed,
                COALESCE({TASK_CONVERSATION},0) AS task_conversation,
                COALESCE(d.claimed_at>unixepoch()-{CLAIM_SECS},0) AS claimed,
                d.delivered_at IS NOT NULL AS delivered,
                {queued_start} AS queued_start, {can_wake} AS can_wake
             FROM agent_sessions s JOIN steers p ON p.id=?2
             {READER_ACTIVITY} {LIVE_TERMINAL}
             LEFT JOIN steer_delivered d ON d.session_id=s.id AND d.steer_id=p.id
             WHERE s.id=?1 AND (EXISTS(SELECT 1 FROM applicable) OR d.delivered_at IS NOT NULL)",
        scopes("p.id=?2 AND"),
        columns = reader_columns(),
        queued_start = queued_start(),
        can_wake = recipient_can_wake(),
    ))?;
    let mut readers = Vec::new();
    for (session, starting_step) in sessions {
        if let Some(mut reader) = recipient
            .query_row(params![session, steer], read_recipient)
            .optional()?
        {
            reader.starting_step = starting_step;
            readers.push(reader);
        }
    }
    let task = steer_task(read, steer)?;
    Ok(SteerRecipients { readers, task })
}

enum SteerClaim {
    Boundary,
    Launch,
    Wake { named: bool },
}

impl SqliteStore {
    /// The recipient of a Session's pending steers, including active claims.
    pub fn session_steer_waiter(&self, session: &str) -> StoreResult<SteerRecipient> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare_cached(&format!(
            "{}, waiting AS (
                SELECT COALESCE(MAX({ADDRESSES_SESSION}),0) AS addressed,
                       COALESCE(MAX({TASK_CONVERSATION}),0) AS task_conversation,
                       COALESCE(MAX(d.claimed_at>unixepoch()-{CLAIM_SECS}),0) AS claimed,
                       MAX({queued_start}) AS queued_start,
                       COALESCE(MAX({can_wake}),0) AS can_wake
                {PENDING_RECEIPTS} JOIN steers p ON p.id=a.id
                JOIN agent_sessions s ON s.id=?1 {LIVE_TERMINAL} WHERE d.delivered_at IS NULL
             )
             SELECT {columns}, waiting.*, 0 AS delivered
             FROM agent_sessions s {READER_ACTIVITY} {LIVE_TERMINAL} CROSS JOIN waiting WHERE s.id=?1",
            scopes(""),
            queued_start = queued_start(),
            can_wake = recipient_can_wake(),
            columns = reader_columns()
        ))?;
        Ok(stmt.query_row([session], read_recipient)?)
    }

    /// Every steer that applies to the Session or that it read, oldest first,
    /// with when it read each.
    pub fn session_steers(
        &self,
        session: &str,
        after: i64,
        limit: usize,
    ) -> StoreResult<SessionSteerPage> {
        let limit = limit.clamp(1, 100);
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.savepoint()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE id=?1)",
            [session],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::NotFound);
        }
        let mut items = tx
            .prepare(&format!(
                "{} SELECT {COLUMNS},d.delivered_at FROM (
                    SELECT id FROM applicable
                    UNION SELECT steer_id FROM steer_delivered
                        WHERE session_id=?1 AND delivered_at IS NOT NULL) known
                JOIN steers p ON p.id=known.id
                LEFT JOIN steer_delivered d ON d.session_id=?1 AND d.steer_id=p.id
                WHERE p.seq>?2 ORDER BY p.seq LIMIT ?3",
                scopes("")
            ))?
            .query_map(params![session, after, (limit + 1) as i64], |row| {
                Ok(SessionSteerStatus {
                    steer: read_steer(row)?,
                    delivered_at: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next_after = if items.len() > limit {
            items.truncate(limit);
            items.last().map(|item| item.steer.sequence)
        } else {
            None
        };
        Ok(SessionSteerPage {
            items,
            next_after,
            pending: tx.query_row(
                &format!(
                    "{} SELECT count(*) {PENDING_RECEIPTS} WHERE d.delivered_at IS NULL",
                    scopes("")
                ),
                [session],
                |row| row.get(0),
            )?,
            waiting: None,
        })
    }

    pub fn session_steer_source(&self, session: &str, id: &SteerId) -> StoreResult<Steer> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            &format!(
                "{} SELECT {COLUMNS} FROM steers p WHERE p.id=?2 AND (p.id IN applicable
                OR EXISTS(SELECT 1 FROM steer_delivered d WHERE d.session_id=?1 AND d.steer_id=p.id))",
                scopes("")
            ),
            params![session, id],
            read_steer,
        )
        .optional()?
        .ok_or(StoreError::NotFound)
    }

    /// What the Task looked like when its updates were last written.
    pub fn task_update_reading(&self, task: &WorkId) -> StoreResult<Option<String>> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Ok(conn
            .query_row(
                "SELECT observation FROM task_update_readings WHERE task_id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Save the Task's new reading and the steers that report what moved
    /// since `expected`, each as `(source, text)`: updates for its own
    /// conversations and a notice for the ones that conduct it. Nothing when another
    /// reader wrote first: its steers already say it.
    pub fn save_task_update(
        &self,
        task: &WorkId,
        expected: Option<&str>,
        observation: &str,
        updates: &[(String, String)],
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<String> = tx
            .query_row(
                "SELECT observation FROM task_update_readings WHERE task_id=?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if current.as_deref() != expected {
            return Ok(());
        }
        tx.execute(
            "INSERT INTO task_update_readings(task_id,observation) VALUES(?1,?2)
            ON CONFLICT(task_id) DO UPDATE SET observation=excluded.observation",
            params![task.as_str(), observation],
        )?;
        for (source, text) in updates {
            save_in(
                &tx,
                ("task", task.as_str()),
                source,
                "1",
                &loopflow_model::durable::Author::Named("Loopflow".into()),
                SteerMessage::unkeyed(text, SteerDeliveryMode::Immediate),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A conversation that just started has its Tasks' history in its prompt
    /// and reads its children's standing itself: the updates and notices
    /// written so far are not news to it.
    pub fn baseline_task_updates(&self, session: &str) -> StoreResult<()> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let pending = format!(
            "{} AND (p.source LIKE 'update:%' OR p.source LIKE 'notice:%')",
            unread()
        );
        let any: bool = conn.query_row(&format!("SELECT EXISTS({pending})"), [session], |row| {
            row.get(0)
        })?;
        if any {
            conn.execute(
                &format!(
                    "INSERT INTO steer_delivered(session_id,steer_id,claimed_at,delivered_at)
                    SELECT ?1,id,unixepoch(),unixepoch() FROM ({pending}) WHERE true
                    ON CONFLICT(session_id,steer_id) DO UPDATE SET delivered_at=unixepoch()"
                ),
                [session],
            )?;
        }
        Ok(())
    }

    /// Claim up to eight of the Session's unread steers for the caller to
    /// print, with directions and reviews ahead of passive updates and how
    /// many more wait behind them. A hook fires
    /// mid-turn, so after-turn steers wait for the idle wake. A second hook
    /// at the same moment finds them claimed. The caller stamps them with
    /// [`Self::deliver_session_steers`] once printed; an unstamped claim
    /// lapses.
    pub fn claim_session_steers(
        &self,
        adapter: &SteerAdapter,
        provider_thread: &str,
    ) -> StoreResult<(Vec<Steer>, usize)> {
        self.claim_steers(adapter, Some(provider_thread), SteerClaim::Boundary)
            .map(|(steers, remaining, _)| (steers, remaining))
    }

    /// A launch owns its input before the first callback selects a thread.
    /// An idle replacement also requires the outgoing process to still be idle.
    pub fn claim_launch_steers(
        &self,
        adapter: &SteerAdapter,
        require_idle: bool,
    ) -> StoreResult<(Vec<Steer>, usize, i64)> {
        let claim = if require_idle {
            SteerClaim::Wake { named: false }
        } else {
            SteerClaim::Launch
        };
        self.claim_steers(adapter, None, claim)
    }

    /// Put a skipped launch's own claims back so the next hook can take them.
    pub fn release_launch_steers(
        &self,
        session: &str,
        steers: &[SteerId],
        claimed_at: i64,
    ) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for steer in steers {
            tx.execute(
                "DELETE FROM steer_delivered
                 WHERE session_id=?1 AND steer_id=?2 AND claimed_at=?3 AND delivered_at IS NULL",
                params![session, steer, claimed_at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Claim steers opening an idle turn. Held work sessions can take passive
    /// updates with the steers that wake them.
    /// A provider that starts with no conversation yet supplies no thread.
    pub fn claim_wake_steers(
        &self,
        adapter: &SteerAdapter,
        provider_thread: Option<&str>,
        chat: bool,
    ) -> StoreResult<(Vec<Steer>, usize, i64)> {
        self.claim_steers(adapter, provider_thread, SteerClaim::Wake { named: chat })
    }

    fn claim_steers(
        &self,
        adapter: &SteerAdapter,
        provider_thread: Option<&str>,
        claim: SteerClaim,
    ) -> StoreResult<(Vec<Steer>, usize, i64)> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owned: Option<bool> = tx
            .query_row(
                &format!(
                    "SELECT NOT ?5 OR EXISTS(SELECT 1 FROM session_activity act
                        WHERE act.session_id=s.id AND act.agent_process_id=s.agent_process_id
                          AND {})
                     FROM agent_sessions s
                     JOIN steer_adapters a ON a.agent_process_id=s.agent_process_id
                     WHERE s.id=?1 AND s.agent_process_id=?2 AND a.capability=?3
                       AND (?4 IS NULL OR s.provider_thread=?4) AND s.agent_ended_at IS NULL",
                    idle_activity()
                ),
                params![
                    adapter.session,
                    adapter.agent_process_id,
                    adapter.capability,
                    provider_thread,
                    matches!(claim, SteerClaim::Wake { .. }),
                ],
                |row| row.get(0),
            )
            .optional()?;
        match owned {
            Some(true) => {}
            Some(false) => return Ok((Vec::new(), 0, 0)),
            None => {
                return Err(StoreError::InvalidAuthority(
                    "Context adapter no longer owns this provider conversation".into(),
                ))
            }
        }
        let pending = match claim {
            SteerClaim::Boundary => format!("{} AND p.delivery_mode='immediate'", unread()),
            SteerClaim::Launch => unread(),
            SteerClaim::Wake { named: true } => waking(true),
            SteerClaim::Wake { named: false } => {
                // Recheck inside the claim: a hook or retraction may have
                // removed the trigger since the server decided to wake.
                let has_trigger: bool = tx.query_row(
                    &format!("SELECT EXISTS({})", waking(false)),
                    [&adapter.session],
                    |row| row.get(0),
                )?;
                if !has_trigger {
                    return Ok((Vec::new(), 0, 0));
                }
                format!("{} AND {WAKE_DELIVERABLE}", unread())
            }
        };
        // A backlog of updates cannot crowd out the steers opening a turn.
        // Keep each group in its original order.
        let steers = tx
            .prepare(&format!(
                "{pending} ORDER BY {PASSIVE_UPDATE}, p.seq LIMIT 8"
            ))?
            .query_map([&adapter.session], read_steer)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let claimed_at = time::OffsetDateTime::now_utc().unix_timestamp();
        for steer in &steers {
            tx.execute(
                "INSERT INTO steer_delivered(session_id,steer_id,claimed_at) VALUES(?1,?2,?3)
                ON CONFLICT(session_id,steer_id) DO UPDATE SET claimed_at=excluded.claimed_at",
                params![adapter.session, steer.id, claimed_at],
            )?;
        }
        let remaining: i64 = tx.query_row(
            &format!("SELECT count(*) FROM ({})", unread()),
            [&adapter.session],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok((steers, remaining as usize, claimed_at))
    }

    /// Save `text` as a steer for `session` and take every steer it has not
    /// read, oldest first and the new one last, as read by the caller's own
    /// turn. One write, so no hook or wake sees them as news in between.
    pub fn take_session_steers(
        &self,
        session: &str,
        author: &str,
        text: &str,
    ) -> StoreResult<Vec<Steer>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        save_in(
            &tx,
            ("session", session),
            &uuid::Uuid::new_v4().to_string(),
            "1",
            &loopflow_model::durable::Author::Named(author.into()),
            SteerMessage::unkeyed(text, SteerDeliveryMode::Immediate),
        )?;
        let steers = take_unread_in(&tx, session)?;
        tx.commit()?;
        Ok(steers)
    }

    /// The first input of a stopped conversation starting again: every steer
    /// it has not read, oldest first, taken as read, when one of them names
    /// it (its own, Task direction to its primary, or a conductor notice).
    /// Otherwise nothing, and its hooks hear the rest at its boundaries.
    pub fn take_steers_to_start(&self, session: &str) -> StoreResult<Vec<Steer>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        // Nearly every start has none; asking takes no write lock.
        let named: bool =
            conn.query_row(&format!("SELECT EXISTS({})", naming()), [session], |row| {
                row.get(0)
            })?;
        if !named {
            return Ok(Vec::new());
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let steers = take_unread_in(&tx, session)?;
        tx.commit()?;
        Ok(steers)
    }

    /// New steers that can start the interactive Session they name, with
    /// its AgentProcess identity. Advancing the cursor leaves delivery
    /// pending until the Session itself reads the steer.
    pub fn read_steer_wakes(&self) -> StoreResult<Vec<SteerWake>> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let (after, newest): (i64, i64) = conn.query_row(
            "SELECT r.seq,COALESCE((SELECT MAX(seq) FROM steers),r.seq)
             FROM steer_wake_reading r WHERE r.id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if newest <= after {
            return Ok(Vec::new());
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Start from the new steer range, check eligibility for each named
        // Session (including conductors of child notices), then verify unread
        // steers against the same rule used to take its launch input.
        let candidates = tx
            .prepare_cached(&format!(
                "WITH saved AS MATERIALIZED (
                    SELECT id,session_id,task_id,source FROM steers
                    WHERE seq>?1 AND seq<=?2 AND source NOT LIKE 'update:%'
                 ),
                 {NAMED_SESSIONS}
                 SELECT p.id,s.id,s.agent_pid,s.agent_os_started_at FROM named_sessions n
                 CROSS JOIN steers p ON p.id=n.steer_id
                 CROSS JOIN agent_sessions s ON s.id=n.session_id
                 WHERE {}
                 ORDER BY p.seq",
                can_start()
            ))?
            .query_map(params![after, newest], |row| {
                Ok(SteerWake {
                    steer: row.get(0)?,
                    session: row.get(1)?,
                    identity: row
                        .get::<_, Option<u32>>(2)?
                        .zip(row.get::<_, Option<i64>>(3)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut pending = tx.prepare(&format!("SELECT EXISTS({} AND p.id=?2)", unread()))?;
        let mut wakes = Vec::new();
        for wake in candidates {
            if pending.query_row(params![wake.session, wake.steer], |row| row.get(0))? {
                wakes.push(wake);
            }
        }
        drop(pending);
        tx.execute("UPDATE steer_wake_reading SET seq=?1 WHERE id=1", [newest])?;
        tx.commit()?;
        Ok(wakes)
    }

    /// The caller printed these claimed steers: the Session has read them.
    pub fn deliver_session_steers(&self, session: &str, steers: &[SteerId]) -> StoreResult<()> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for steer in steers {
            tx.execute(
                "INSERT INTO steer_delivered(session_id,steer_id,claimed_at,delivered_at)
                 VALUES(?1,?2,unixepoch(),unixepoch())
                 ON CONFLICT(session_id,steer_id) DO UPDATE SET delivered_at=excluded.delivered_at
                 WHERE steer_delivered.delivered_at IS NULL",
                params![session, steer],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// Take every steer `session` has not read as read by the caller, oldest first.
fn take_unread_in(tx: &Connection, session: &str) -> StoreResult<Vec<Steer>> {
    let steers = tx
        .prepare(&format!("{} ORDER BY p.seq", unread()))?
        .query_map([session], read_steer)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for read in &steers {
        tx.execute(
            "INSERT INTO steer_delivered(session_id,steer_id,claimed_at,delivered_at)
            VALUES(?1,?2,unixepoch(),unixepoch())
            ON CONFLICT(session_id,steer_id) DO UPDATE
            SET claimed_at=unixepoch(),delivered_at=unixepoch()",
            params![session, read.id],
        )?;
    }
    Ok(steers)
}

#[cfg(test)]
#[path = "steers_tests.rs"]
mod tests;
