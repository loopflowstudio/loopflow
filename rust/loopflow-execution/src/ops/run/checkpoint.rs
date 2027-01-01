//! Answer a waiting checkpoint by its step and generation. The answer
//! and the Run's next cursor commit together, so of two devices replying at
//! once exactly one advances the Run and the other reads the winning answer.

use loopflow_model::contract::{CheckpointReplyRequest, CheckpointReplyResult};
use loopflow_model::durable::MachineId;
use loopflow_model::id::{LfSessionId, WorkId};
use loopflow_storage::sqlite::run_admission::{ArrivalAnswer, InitialRun};
use loopflow_storage::sqlite::runs::CheckpointReading;
use loopflow_storage::work::task::Task;

use crate::engine::{Error, ErrorCode};
use crate::graph::transitions::GraphDecision;
use crate::ops::task::{self, TaskProcessOptions};
use crate::store::SharedStore;

pub use loopflow_storage::sqlite::runs::CONTINUE;

/// What a reply did, and the Run this process drives when it advanced one.
#[derive(Debug)]
pub struct CheckpointReply {
    pub result: CheckpointReplyResult,
    /// The Work, label and interrupt cursor when this process must start the Graph.
    pub start: Option<(Task, String, i64)>,
}

/// `continue` takes the step's own proposal; a loop decision overrides it.
pub fn decision(value: &str) -> Result<Option<GraphDecision>, Error> {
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

pub fn validate_reason(reason: Option<&str>) -> Result<(), Error> {
    if reason.is_some_and(|text| text.trim().is_empty() || text.contains('\0')) {
        return Err(Error::new(
            ErrorCode::Invalid,
            "Checkpoint reason cannot be empty or contain NUL",
        ));
    }
    Ok(())
}

pub(in crate::ops) async fn reply(
    store: &SharedStore,
    request: &CheckpointReplyRequest,
    work: Option<&WorkId>,
    from: Option<MachineId>,
    by: Option<&LfSessionId>,
    merges: fn(&[String]) -> bool,
) -> anyhow::Result<CheckpointReply> {
    validate_reason(request.reason.as_deref())?;
    let sqlite = &store.sqlite;
    let answered = |answer| CheckpointReply {
        result: CheckpointReplyResult::AlreadyAnswered { answer },
        start: None,
    };
    let read = |generation| {
        sqlite
            .checkpoint(&request.run_step_id, generation, work)
            .map_err(|error| {
                if work.is_none() && matches!(error, crate::store::StoreError::NotFound) {
                    return Error::new(
                        ErrorCode::NotFound,
                        format!(
                            "Checkpoint {} was not found on this Machine. Pass --work to route it.",
                            request.run_step_id
                        ),
                    );
                }
                written(error)
            })
    };
    let (task, arrival, generation) = match read(request.generation)? {
        CheckpointReading::Answered(answer) => return Ok(answered(answer)),
        CheckpointReading::Waiting {
            task,
            arrival,
            generation,
            ..
        } => (task, arrival, generation),
    };
    // A concurrent winner may already be carrying the Run this reply would
    // start, which refuses preparation: its answer is then the reply.
    let (mut task, selection, next) = match prepare(store, &task, request, by, merges) {
        Ok(prepared) => prepared,
        Err(error) => match read(Some(generation))? {
            CheckpointReading::Answered(answer) => return Ok(answered(answer)),
            CheckpointReading::Waiting { .. } => return Err(error),
        },
    };
    let from = match from {
        Some(id) => id,
        None => crate::store::machines::local_machine(sqlite)?.id,
    };
    let comment = request
        .reason
        .as_deref()
        .map(|text| task::breakpoint_reply_comment(text, &arrival, by))
        .transpose()?;
    let answer = ArrivalAnswer {
        value: &request.value,
        from: &from,
        by,
        comment: comment.as_ref(),
    };
    // Fence the prepared cursor to the stop we read, even for an unfenced request.
    let result = sqlite
        .answer_checkpoint(&request.run_step_id, Some(generation), answer, &next)
        .map_err(written)?;
    let start = match (&result, &next) {
        (CheckpointReplyResult::Accepted { .. }, InitialRun::Attempt { .. }) => {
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
        (CheckpointReplyResult::Accepted { .. }, InitialRun::At(step))
            if step == crate::task_graph::END =>
        {
            task::settle_pending_completion(store, &mut task).await?;
            None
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
    task: &WorkId,
    request: &CheckpointReplyRequest,
    by: Option<&LfSessionId>,
    merges: fn(&[String]) -> bool,
) -> anyhow::Result<(Task, task::TaskRunSelection, InitialRun)> {
    let sqlite = &store.sqlite;
    let task = sqlite
        .task(task)?
        .ok_or_else(|| Error::new(ErrorCode::NotFound, "the checkpoint's Work was removed"))?;
    let repo = crate::repository::location::require_checkout(sqlite, &task.repository_id)?;
    let _admission = task::pause::admit_run(sqlite, &task)?;
    let options = TaskProcessOptions {
        reason: request.reason.clone(),
        decision: decision(&request.value)?,
        ..TaskProcessOptions::default()
    };
    let row = crate::store::task_work::task_graph_row(sqlite, &task.id)?;
    let definitions = || Err(task::task_error("the checkpoint has no captured Flow"));
    let selection = task::select_task_run_at(
        store,
        &task,
        definitions,
        &options,
        merges,
        row,
        Some(loopflow_storage::sqlite::runs::party(by.cloned())),
    )
    .map_err(|error| Error::refused(&error.into(), ErrorCode::Invalid))?;
    let auto = sqlite.task_auto(&task.id)?;
    let next = super::admission::initial_run(
        &selection,
        auto.as_ref(),
        merges,
        repo.as_path(),
        &task,
        None,
    )?;
    super::admission::validate_agents(&selection, &next, repo.as_path(), &task, None, None)?;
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
