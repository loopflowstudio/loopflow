use anyhow::Result;
use loopflow_storage::sqlite::SqliteStore;

use crate::session::{LfSession, SessionSummary};

use super::conversation_log;

#[derive(Debug)]
pub struct ColdThread {
    tokens: u64,
    idle: u64,
}

pub fn due(store: &SqliteStore, session: &LfSession, now: i64) -> Result<Option<ColdThread>> {
    let Some(input) = &session.artifact_key else {
        return Ok(None);
    };
    let Some(turn) = store.latest_input_thread_turn(input)? else {
        return Ok(None);
    };
    let (Some(tokens), Some(ended)) = (
        turn.peak_context(),
        turn.ended_at
            .or_else(|| turn.usage.as_ref().map(|usage| usage.observed_at)),
    ) else {
        return Ok(None);
    };
    let Ok(idle) = u64::try_from(now.saturating_sub(ended)) else {
        return Ok(None);
    };
    let settings = crate::config::for_session(store, session)?;
    let config = &settings.config;
    if config.rollover_tokens == 0
        || tokens < config.rollover_tokens
        || idle < config.rollover_idle_seconds
    {
        return Ok(None);
    }
    // A queued agent switch already owns the next launch.
    if store.pending_session_move(&session.id)?.is_some() {
        return Ok(None);
    }
    Ok(Some(ColdThread { tokens, idle }))
}

/// Opening a running held terminal adds a view. Its wake path owns replacement.
pub(super) fn on_open(
    store: &SqliteStore,
    session: &LfSession,
    summary: &SessionSummary,
    now: i64,
) -> Result<Option<ColdThread>> {
    if summary.held || !summary.has_provider_history || super::handoff_agent(session).is_some() {
        return Ok(None);
    }
    due(store, session, now)
}

impl ColdThread {
    fn idle_text(&self) -> String {
        if self.idle < 3600 {
            format!("{}m", self.idle / 60)
        } else {
            format!("{}h{}m", self.idle / 3600, self.idle % 3600 / 60)
        }
    }

    pub(super) fn evidence(&self, session: &LfSession) -> String {
        let provider = session.provider.as_deref().unwrap_or("provider");
        format!(
            "The earlier {provider} thread was idle for {} and its largest request used {} tokens.",
            self.idle_text(),
            self.tokens,
        )
    }

    /// What a person sees before the client opens on a fresh thread.
    pub(super) fn notice(&self, session: &LfSession) -> String {
        format!(
            "Earlier {} thread set aside: {}k tokens at its largest, idle {}.\nStarting a fresh thread from the conversation log.",
            session.provider.as_deref().unwrap_or("provider"),
            self.tokens / 1000,
            self.idle_text(),
        )
    }

    /// A missing log leaves the native thread available to the caller.
    pub fn prepare(&self, store: &SqliteStore, session: &LfSession) -> Option<String> {
        self.opening(store, session)
            .inspect_err(|error| tracing::warn!(%error, session = %session.id, "could not prepare the cold thread's conversation log"))
            .ok()
    }

    fn opening(&self, store: &SqliteStore, session: &LfSession) -> Result<String> {
        conversation_log::opening(
            session,
            &conversation_log::read(store, session)?,
            &format!(
                "This is a restart of the same Session. The earlier thread was set aside. {}",
                self.evidence(session)
            ),
            "Review the work already done in the log and workspace when acting on a new request. If there is no new request, tell the person why the thread was set aside, where to find its log and what context you recovered, then wait for the next message.",
        )
    }
}
