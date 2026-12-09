//! Bulk moves over the Session selector: `lf session restart --on --all`. Interactive
//! Sessions only. Report the same switch outcomes for one Session or a selection.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use super::{list, switch, SessionRecord};
use crate::config::Agent;
use crate::session::SessionFilter;
use crate::store::SharedStore;
use loopflow_model::contract::{SessionSwitchOutcome, SessionSwitchResult};
use loopflow_model::id::LfSessionId;

/// The `harness[:model]` a move continues the selected Sessions on.
pub fn parse_target(agent: Option<&str>) -> Result<Agent> {
    let Some(agent) = agent else {
        bail!("a Session switch needs a target: -a harness[:model]");
    };
    switch::parse_agent(agent)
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
pub fn move_sessions(
    store: &SharedStore,
    filter: &SessionFilter,
    mut apply: impl FnMut(&LfSessionId) -> Result<SessionSwitchResult>,
) -> Result<MoveReport> {
    if filter.on.is_none() {
        bail!("a Session switch needs a selector: --on <harness[:model]>");
    }
    let mut selection = filter.clone();
    selection.headless = false;
    selection.limit = 0;
    selection.after = None;
    let mut report = MoveReport::default();
    for session in &crate::runtime::block_on(list(store, &selection))? {
        record(&mut report, session, apply(&session.id));
    }
    Ok(report)
}

/// Switch one recorded interactive Session using the same idle/busy decision as bulk switching.
pub fn move_session(
    store: &SharedStore,
    id: &str,
    apply: impl FnOnce(&LfSessionId) -> Result<SessionSwitchResult>,
) -> Result<MoveReport> {
    let saved = crate::runtime::block_on(super::session_by_id(store, id))?
        .ok_or_else(|| super::session_not_found(id))?;
    anyhow::ensure!(saved.interactive, "Session {id} is headless");
    let session =
        super::listed(store, saved.id.as_str())?.ok_or_else(|| super::session_not_found(id))?;
    let mut report = MoveReport::default();
    record(&mut report, &session, apply(&session.id));
    Ok(report)
}

fn record(report: &mut MoveReport, session: &SessionRecord, result: Result<SessionSwitchResult>) {
    match result {
        Ok(result) => {
            let how = result.receipt.unwrap_or_default();
            match result.outcome {
                SessionSwitchOutcome::AlreadyActive => report.skip(session, how),
                SessionSwitchOutcome::AfterTurn => report.pending.push(Moved::new(session, how)),
                _ => report.moved.push(Moved::new(session, how)),
            }
        }
        Err(error) => report.skip(session, format!("{error:#}")),
    }
}
