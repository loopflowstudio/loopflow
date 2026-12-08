//! Bulk moves over the Session selector: `lf session switch`. Interactive
//! Sessions only. Each selected Session continues on another agent through a
//! fresh seeded thread, now when idle, after its turn when busy.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use super::{is_running, list, new_thread, switch, SessionRecord};
use crate::session::SessionFilter;
use crate::store::SharedStore;
use loopflow_model::id::LfSessionId;

/// The `harness[:model]` a move continues the selected Sessions on.
pub fn parse_target(agent: Option<&str>) -> Result<String> {
    let Some(agent) = agent else {
        bail!("a Session switch needs a target: -a harness[:model]");
    };
    Ok(switch::parse_agent(agent)?.to_string())
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MoveReport {
    pub moved: Vec<Moved>,
    /// Busy Sessions; each moves when its turn ends.
    pub pending: Vec<Moved>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Moved {
    pub id: LfSessionId,
    pub title: String,
    pub how: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Skipped {
    pub id: LfSessionId,
    pub title: String,
    pub reason: String,
}

impl MoveReport {
    pub fn print(&self) {
        for moved in self.moved.iter().chain(&self.pending) {
            println!("{}  {}: {}", moved.id, moved.title, moved.how);
        }
        for skipped in &self.skipped {
            println!(
                "{}  {}: skipped, {}",
                skipped.id, skipped.title, skipped.reason
            );
        }
        if self.moved.is_empty() && self.pending.is_empty() && self.skipped.is_empty() {
            println!("No Sessions selected.");
        }
    }

    fn moved(&mut self, session: &SessionRecord, how: String) {
        self.moved.push(Moved::new(session, how));
    }

    fn pending(&mut self, session: &SessionRecord, how: String) {
        self.pending.push(Moved::new(session, how));
    }

    fn skip(&mut self, session: &SessionRecord, reason: impl Into<String>) {
        self.skipped.push(Skipped {
            id: session.id.clone(),
            title: session.title.clone(),
            reason: reason.into(),
        });
    }
}

impl Moved {
    fn new(session: &SessionRecord, how: String) -> Self {
        Self {
            id: session.id.clone(),
            title: session.title.clone(),
            how,
        }
    }
}

/// Move the interactive Sessions `filter` selects to `agent`. The filter
/// must select by `on`.
pub async fn move_sessions(
    store: &SharedStore,
    filter: &SessionFilter,
    agent: &str,
) -> Result<MoveReport> {
    if filter.on.is_none() {
        bail!("a Session switch needs a selector: --on <harness[:model]>");
    }
    let mut selection = filter.clone();
    selection.headless = false;
    selection.limit = 0;
    selection.after = None;
    let mut report = MoveReport::default();
    for session in &list(store, &selection).await? {
        move_agent(store, session, agent, &mut report).await;
    }
    Ok(report)
}

/// Switch one recorded interactive Session using the same idle/busy decision as bulk switching.
pub async fn move_session(store: &SharedStore, id: &str, agent: &str) -> Result<MoveReport> {
    let saved = super::session_by_id(store, id)
        .await?
        .ok_or_else(|| super::session_not_found(id))?;
    anyhow::ensure!(saved.interactive, "Session {id} is headless");
    let session =
        super::listed(store, saved.id.as_str())?.ok_or_else(|| super::session_not_found(id))?;
    let mut report = MoveReport::default();
    move_agent(store, &session, agent, &mut report).await;
    Ok(report)
}

/// An idle Session continues on `agent` at its next open; a busy one after
/// its turn, through its Stop hook.
async fn move_agent(
    store: &SharedStore,
    session: &SessionRecord,
    agent: &str,
    report: &mut MoveReport,
) {
    let id = session.id.clone();
    let sqlite = store.sqlite.clone();
    let live = async {
        let target = switch::parse_agent(agent)?;
        crate::journal::request::spawn_blocking(move || {
            let _launch = super::lock_session_process(&id)?;
            switch::switch_live(&sqlite, &id, &target)
        })
        .await?
    }
    .await;
    match live {
        Ok(Some(switch::LiveSwitch::Switched)) => {
            report.moved(session, "switched live, same process".to_owned());
            return;
        }
        Ok(Some(switch::LiveSwitch::AlreadyActive)) => {
            report.skip(session, format!("already on {agent}"));
            return;
        }
        Err(error) => {
            report.skip(session, format!("{error:#}"));
            return;
        }
        Ok(None) => {}
    }
    let busy = session.availability.is_none() && is_running(session.state);
    if busy {
        match store.sqlite.record_session_move(session.id.as_str(), agent) {
            Ok(()) => report.pending(session, format!("continues on {agent} after its turn")),
            Err(error) => report.skip(session, format!("{error:#}")),
        }
        return;
    }
    match new_thread(
        store,
        session.id.as_str(),
        Some(agent),
        false,
        Default::default(),
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    {
        Ok(_) => report.moved(session, format!("continues on {agent} at its next open")),
        Err(error) => report.skip(session, format!("{error:#}")),
    }
}

/// Continue `session` on its pending move's agent; the server calls this once a
/// Stop it answered has ended the turn. The request is cleared only after the
/// new input is appended, so a failed or killed apply is retried at the
/// Session's next Stop instead of lost.
pub async fn apply_pending_move(store: &SharedStore, session: &str) -> Result<()> {
    let Some(agent) = store.sqlite.pending_session_move(session)? else {
        return Ok(());
    };
    new_thread(
        store,
        session,
        Some(&agent),
        false,
        Default::default(),
        &uuid::Uuid::new_v4().to_string(),
    )
    .await?;
    store.sqlite.clear_session_move(session, &agent)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::apply_pending_move;

    #[test]
    fn a_failed_apply_leaves_the_move_for_the_next_stop() {
        let _lock = crate::journal::test_env_lock();
        let home = super::super::tests::SessionHome::new();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let store = home.store().await;
            store
                .sqlite
                .record_session_move("session_missing", "codex")
                .unwrap();
            assert!(apply_pending_move(&store, "session_missing").await.is_err());
            assert_eq!(
                store
                    .sqlite
                    .pending_session_move("session_missing")
                    .unwrap(),
                Some("codex".into())
            );
            store
                .sqlite
                .clear_session_move("session_missing", "claude:opus")
                .unwrap();
            assert!(store
                .sqlite
                .pending_session_move("session_missing")
                .unwrap()
                .is_some());
        });
    }
}
