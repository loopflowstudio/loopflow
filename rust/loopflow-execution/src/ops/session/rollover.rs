use anyhow::Result;
use loopflow_storage::sqlite::SqliteStore;

use crate::session::LfSession;

use super::conversation_log;

const TOKENS: u64 = 150_000;
const IDLE_SECONDS: i64 = 3600;

#[derive(Debug)]
pub struct ColdThread {
    tokens: u64,
    idle: i64,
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
    let idle = now.saturating_sub(ended);
    if tokens < TOKENS || idle < IDLE_SECONDS {
        return Ok(None);
    }
    Ok(Some(ColdThread { tokens, idle }))
}

impl ColdThread {
    /// Prepare the continuation before ending a live client.
    pub fn opening(&self, store: &SqliteStore, session: &LfSession) -> Result<String> {
        let provider = session.provider.as_deref().unwrap_or("provider");
        let lead = format!(
            "This is a restart of the same Session. The earlier {provider} thread was set aside after {}h{}m idle. Its largest request used {} tokens.",
            self.idle / 3600,
            self.idle % 3600 / 60,
            self.tokens,
        );
        conversation_log::opening(
            session,
            &conversation_log::read(store, session)?,
            &lead,
            "Review the work already done in the log and workspace when acting on a new request. If there is no new request, say what context you recovered and wait for the next message.",
        )
    }
}
