//! Conversation activity shared by roadmap rows in a repository.
use std::collections::{BTreeSet, HashMap};

use crate::session::SessionFilter;
use crate::store::{session_projection, StoreResult};
use loopflow_model::durable::TaskId;
use loopflow_model::program_status::State;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::work::selection::SelectionState;

pub type TaskActivity = HashMap<TaskId, BTreeSet<SelectionState>>;

pub fn task_activity(store: &SqliteStore, repo: &str) -> StoreResult<TaskActivity> {
    let filter = SessionFilter {
        repo: Some(repo.to_owned()),
        limit: 0,
        after: Some(String::new()),
        ..Default::default()
    };
    let sessions =
        session_projection::session_summaries(store, &filter, loopflow_storage::rows::now_unix())?;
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
