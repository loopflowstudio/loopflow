//! Continuing a primary Run uses the same commit as a fresh admission, but
//! there's no receipt and a different Graph takes up a new Run identity.
use std::path::Path;

use loopflow_storage::sqlite::run_admission::{
    ArrivalAnswer, InitialRun, PreparedRunAdmission, PrimaryRun,
};
use loopflow_storage::sqlite::AutoState;
use loopflow_storage::work::task::Task;

use crate::ops::task::{
    self, definitions::DefinitionRoot, SelectedGraph, TaskProcessOptions, TaskRunMode, TaskRunStart,
};
use crate::ops::{workspace::TaskPlacement, OpsError, OpsResult};
use crate::store::task_work::decode_row;
use crate::store::SharedStore;

#[allow(clippy::too_many_arguments)]
pub(in crate::ops) async fn continue_run(
    store: &SharedStore,
    main: &Path,
    task: Task,
    ownership: &loopflow_storage::sqlite::task_ownership::OwnershipFacts,
    placement: Option<&TaskPlacement>,
    revision: Option<&str>,
    opts: &TaskProcessOptions,
    mode: TaskRunMode,
    merges: fn(&[String]) -> bool,
) -> OpsResult<(Task, TaskRunStart, Option<loopflow_model::id::LfProcessId>)> {
    let sqlite = &store.sqlite;
    let expected = sqlite.task_graph_row(&task.id).map_err(task::task_error)?;
    let row = expected
        .clone()
        .map(decode_row)
        .transpose()
        .map_err(task::task_error)?;
    let definitions = || DefinitionRoot::for_task(main, &task, placement, revision);
    let by = crate::journal::caller_session_id();
    let selection = task::select_task_run_at(
        store,
        &task,
        definitions,
        opts,
        merges,
        row,
        (!mode.runs_through()).then(|| loopflow_storage::sqlite::runs::party(by.clone())),
    )?;
    let (take_up, arrival) = match &selection.graph {
        SelectedGraph::TakeUp(..) => (true, None),
        SelectedGraph::Continue(row) => {
            (false, row.breakpoint.as_ref().map(|stop| stop.id.clone()))
        }
    };
    let saved_auto = sqlite.task_auto(&task.id).map_err(task::task_error)?;
    let mark = selection.graph.configured_auto();
    let auto = saved_auto.as_ref().or(mark.as_ref());
    let initial = super::admission::initial_run(&selection, auto, merges, main, &task, placement)
        .map_err(task::task_error)?;
    super::admission::validate_agents(&selection, &initial, main, &task, placement, revision)
        .map_err(OpsError::Refused)?;
    let graph = serde_json::to_string(selection.graph.graph()).map_err(task::task_error)?;
    // Continuing a parked checkpoint answers it; `--from` jumps instead.
    let (from, comment);
    let answer = if let Some(stop) = arrival.as_ref().filter(|_| opts.from.is_none()) {
        from = crate::store::machines::local_machine(sqlite)
            .map_err(task::task_error)?
            .id;
        comment = opts
            .reason()
            .map(|text| task::breakpoint_reply_comment(text, stop, by.as_ref()))
            .transpose()?;
        Some(ArrivalAnswer {
            value: opts
                .decision
                .map_or(super::checkpoint::CONTINUE, |decision| decision.as_str()),
            from: &from,
            by: by.as_ref(),
            comment: comment.as_ref(),
        })
    } else {
        None
    };
    sqlite
        .admit_workspace_and_run(PreparedRunAdmission {
            task: &task.id,
            primary: PrimaryRun::Continue {
                expected: expected.as_ref(),
                replace: take_up && expected.is_some(),
                arrival: arrival.as_ref(),
                answer,
            },
            ownership,
            placement: placement.map(|p| (p.plan.worktree_path.as_path(), p.pr(&task.id))),
            graph: &graph,
            initial: &initial,
            expected_auto: saved_auto.as_ref().map(|mark| mark.state),
            auto: mark.as_ref().map(|mark| (mark, true)),
        })
        .map_err(|error| crate::engine::Error::written(&error.into()))?;

    let start = match (selection.start, initial) {
        (None, _) => TaskRunStart::Ended,
        (_, InitialRun::At(step)) => TaskRunStart::Waiting(step),
        (Some(start), InitialRun::Attempt { .. }) => {
            let graph = selection.graph.graph();
            let step = if arrival.is_none() && start.place == crate::task_graph::Place::default() {
                format!("{} from start", graph.name)
            } else {
                format!("{} from {}", graph.name, graph.step_name(&start.place))
            };
            let through =
                mode.runs_through() || auto.is_some_and(|mark| mark.state == AutoState::On);
            TaskRunStart::Run {
                step,
                interrupt_cursor: sqlite
                    .latest_task_event(&task.id)
                    .map_err(task::task_error)?
                    .map_or(0, |event| event.id),
                merges: !start.cursor.stops_at_landing(auto)
                    && graph.reaches_landing(&start.place, through, merges),
            }
        }
    };
    let placed = if task.worktree.is_some() {
        task
    } else {
        sqlite
            .task(&task.id)
            .map_err(task::task_error)?
            .ok_or_else(|| OpsError::TaskNotFound(task.identifier.clone()))?
    };
    Ok((placed, start, arrival))
}
