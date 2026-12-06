//! Answer a waiting checkpoint by its exact step and generation. The answer
//! and the Run's next cursor commit together, so of two devices replying at
//! once exactly one advances the Run and the other reads the winning answer.

use loopflow_model::contract::{CheckpointReplyRequest, CheckpointReplyResult};
use loopflow_model::id::LfSessionId;
use loopflow_storage::sqlite::run_admission::InitialRun;
use loopflow_storage::sqlite::runs::CheckpointReading;
use loopflow_storage::work::task::Task;

use crate::engine::{Error, ErrorCode};
use crate::graph::transitions::GraphDecision;
use crate::ops::task::{self, TaskProcessOptions};
use crate::store::SharedStore;

pub use loopflow_storage::sqlite::runs::CONTINUE;

/// What a reply did, and the run this process carries when it advanced one.
#[derive(Debug)]
pub struct CheckpointReply {
    pub result: CheckpointReplyResult,
    /// The Work, label and interrupt cursor when this process must start the Graph.
    pub start: Option<(Task, String, i64)>,
}

/// `continue` takes the step's own proposal; a loop decision overrides it.
fn decision(value: &str) -> Result<Option<GraphDecision>, Error> {
    if value == CONTINUE {
        return Ok(None);
    }
    serde_json::from_value(serde_json::Value::String(value.to_owned()))
        .map(Some)
        .map_err(|_| {
            Error::new(
                ErrorCode::Invalid,
                format!("{value:?} is not an answer to this checkpoint; use {CONTINUE}, advance, iterate or blocked"),
            )
        })
}

pub(in crate::ops) async fn reply(
    store: &SharedStore,
    request: &CheckpointReplyRequest,
    by: Option<&LfSessionId>,
    merges: fn(&[String]) -> bool,
) -> anyhow::Result<CheckpointReply> {
    let sqlite = &store.sqlite;
    let answered = |answer| CheckpointReply {
        result: CheckpointReplyResult::AlreadyAnswered { answer },
        start: None,
    };
    let (task, arrival) = match sqlite.checkpoint(request).map_err(written)? {
        CheckpointReading::Answered(answer) => return Ok(answered(answer)),
        CheckpointReading::Waiting { task, arrival, .. } => (task, arrival),
    };
    // Refused before preparing; the answering transaction asks again.
    if let Some(session) = by {
        sqlite.require_addressed(&task, session).map_err(written)?;
    }
    // A concurrent winner may already be carrying the Run this reply would
    // start, which refuses preparation: its answer is then the reply.
    let (task, selection, next) = match prepare(store, &task, arrival, request, merges) {
        Ok(prepared) => prepared,
        Err(error) => match sqlite.checkpoint(request).map_err(written)? {
            CheckpointReading::Answered(answer) => return Ok(answered(answer)),
            CheckpointReading::Waiting { .. } => return Err(error),
        },
    };
    let from = crate::store::machines::local_machine(sqlite)?.id;
    let result = sqlite
        .answer_checkpoint(request, &from, by, &next)
        .map_err(written)?;
    let start = match (&result, &next) {
        (CheckpointReplyResult::Accepted { .. }, InitialRun::Carried { .. }) => {
            let graph = selection.graph.graph();
            let at = selection
                .start
                .as_ref()
                .map_or_else(|| graph.name.clone(), |start| graph.step_name(&start.place));
            let cursor = sqlite
                .latest_task_event(&task.id)?
                .map_or(0, |event| event.id);
            Some((task, format!("{} from {at}", graph.name), cursor))
        }
        _ => None,
    };
    Ok(CheckpointReply { result, start })
}

fn written(error: crate::store::StoreError) -> Error {
    Error::written(&error.into())
}

/// The cursor this answer advances to, prepared outside the write lock.
fn prepare(
    store: &SharedStore,
    task: &loopflow_model::durable::TaskId,
    arrival: loopflow_model::id::LfProcessId,
    request: &CheckpointReplyRequest,
    merges: fn(&[String]) -> bool,
) -> anyhow::Result<(Task, task::TaskRunSelection, InitialRun)> {
    let sqlite = &store.sqlite;
    let task = sqlite
        .task(task)?
        .ok_or_else(|| Error::new(ErrorCode::NotFound, "the checkpoint's Work was removed"))?;
    let _admission = task::pause::admit_run(sqlite, &task)?;
    let options = TaskProcessOptions {
        at_arrival: Some(arrival),
        decision: decision(&request.value)?,
        ..TaskProcessOptions::default()
    };
    let row = crate::store::task_work::task_graph_row(sqlite, &task.id)?;
    let checkout = match task
        .worktree
        .as_deref()
        .filter(|path| path.join(".git").exists())
    {
        Some(path) => path.to_path_buf(),
        None => crate::git::worktrees::main_repo_root(&task::repository_for_task(store, &task)?)?,
    };
    let selection = task::select_task_run_at(store, &task, &checkout, &options, merges, row)
        .map_err(|error| Error::refused(&error.into(), ErrorCode::Invalid))?;
    let auto = sqlite.task_auto(&task.id)?.map(|mark| mark.state);
    let next = super::admission::initial_run(&selection, auto, merges)?;
    Ok((task, selection, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_value_is_continue_or_a_loop_decision() {
        assert_eq!(decision(CONTINUE).unwrap(), None);
        assert_eq!(decision("iterate").unwrap(), Some(GraphDecision::Iterate));
        assert_eq!(decision("advance").unwrap(), Some(GraphDecision::Advance));
        assert_eq!(decision("ship").unwrap_err().code, ErrorCode::Invalid);
    }
}
