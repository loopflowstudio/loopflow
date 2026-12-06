//! Continuing a standing Run uses the same commit as a fresh admission, but
//! there's no receipt and a different Graph takes up a new Run identity.
use std::path::Path;

use loopflow_storage::sqlite::run_admission::{InitialRun, PreparedRunAdmission, StandingRun};
use loopflow_storage::sqlite::{Auto, AutoState};
use loopflow_storage::work::task::Task;

use crate::ops::task::{self, auto, TaskProcessOptions, TaskRunMode, TaskRunStart};
use crate::ops::{workspace::TaskPlacement, OpsError, OpsResult};
use crate::store::task_work::{carrier_may_run, decode_row};
use crate::store::SharedStore;

#[allow(clippy::too_many_arguments)]
pub(in crate::ops) async fn continue_run(
    store: &SharedStore,
    main: &Path,
    task: Task,
    placement: Option<&TaskPlacement>,
    opts: &TaskProcessOptions,
    mode: TaskRunMode,
    merges: fn(&[String]) -> bool,
) -> OpsResult<(Task, TaskRunStart)> {
    let message = |error: crate::store::StoreError| OpsError::Message(error.to_string());
    let sqlite = &store.sqlite;
    let mut expected = sqlite.task_graph_row(&task.id).map_err(message)?;
    let mut row = expected
        .clone()
        .map(decode_row)
        .transpose()
        .map_err(message)?;
    if let Some(standing) = row.as_ref().filter(|row| {
        opts.auto_on
            && opts
                .graph
                .as_deref()
                .is_none_or(|name| name == row.graph.name)
    }) {
        if let Some((cursor, carrier)) = standing
            .run
            .as_ref()
            .filter(|(_, carrier)| carrier_may_run(carrier))
        {
            auto::turn_on(store, &task)?;
            if let Some(graph_process) = auto::running_graph(store, &task, &carrier.id).await? {
                let place = standing.graph.place_of(cursor);
                let at = place.as_ref().map(|place| standing.graph.step_name(place));
                let run = format!(
                    "{} at {}",
                    standing.graph.name,
                    at.as_deref().unwrap_or(&standing.step)
                );
                let merges =
                    place.is_some_and(|place| standing.graph.reaches_landing(&place, true, merges));
                return Ok((
                    task,
                    TaskRunStart::Live {
                        run,
                        merges,
                        graph_process,
                    },
                ));
            }
            // The carrier can stop while an auto request waits for its
            // registration. Select again from the position it left.
            expected = sqlite.task_graph_row(&task.id).map_err(message)?;
            row = expected
                .clone()
                .map(decode_row)
                .transpose()
                .map_err(message)?;
        }
    }
    if row.as_ref().is_some_and(|row| {
        opts.auto_on
            && opts
                .graph
                .as_deref()
                .is_none_or(|name| name == row.graph.name)
            && row.run.is_none()
            && row.step == crate::task_graph::END
            && opts.from.is_none()
    }) {
        return Ok((task, TaskRunStart::Ended));
    }
    let checkout = placement
        .filter(|p| {
            p.plan
                .worktree_path
                .join(".git")
                .try_exists()
                .unwrap_or(false)
        })
        .map(|p| p.plan.worktree_path.as_path())
        .or_else(|| {
            task.worktree
                .as_deref()
                .filter(|path| path.join(".git").is_file())
        })
        .unwrap_or(main);
    let selection = task::select_task_run_at(
        store,
        &task,
        checkout,
        opts.graph.as_deref(),
        opts.from.as_deref(),
        opts.auto_on,
        merges,
        row,
    )?;
    let saved_auto = sqlite
        .task_auto(&task.id)
        .map_err(message)?
        .map(|mark| mark.state);
    let mark = if opts.auto_on {
        Some((
            Auto {
                state: AutoState::On,
                at: loopflow_storage::rows::now_unix(),
                by: auto::caller(store, &task)?,
            },
            false,
        ))
    } else if selection.take_up {
        auto::configured_mark(store, &task)?.map(|mark| (mark, true))
    } else {
        None
    };
    let auto = if opts.auto_on {
        Some(AutoState::On)
    } else {
        saved_auto.or(mark.as_ref().map(|(auto, _)| auto.state))
    };
    let stop = match &selection.start {
        None => Some(crate::task_graph::END.to_string()),
        Some(start) => {
            super::admission::stop_at(&selection.graph, start, mode.runs_through(), auto, merges)
        }
    };
    let (id, started, cursor);
    let initial = if let Some(stop) = &stop {
        InitialRun::At(stop)
    } else {
        (id, started) =
            super::admission::carrier().map_err(|err| OpsError::Message(err.to_string()))?;
        cursor = serde_json::to_string(
            &selection
                .start
                .as_ref()
                .expect("a Run with work remaining")
                .cursor,
        )
        .map_err(|err| OpsError::Message(err.to_string()))?;
        InitialRun::Carried {
            cursor: &cursor,
            id: &id,
            started: &started,
        }
    };
    let graph = serde_json::to_string(&selection.graph)
        .map_err(|err| OpsError::Message(err.to_string()))?;
    let ownership =
        crate::store::ownership::acquire(sqlite, sqlite.task_scope(&task.id).map_err(message)?)
            .map_err(message)?;
    let pr = placement.map(|p| p.pr(&task.id));
    sqlite
        .admit_workspace_and_run(PreparedRunAdmission {
            task: &task.id,
            standing: StandingRun::Continue {
                expected: expected.as_ref(),
                replace: selection.take_up && expected.is_some(),
            },
            ownership: &ownership,
            placement: placement.zip(pr.as_ref()).map(|(p, pr)| {
                (
                    p.plan.worktree_path.as_path(),
                    p.workspace_slug.as_str(),
                    pr,
                )
            }),
            graph: &graph,
            initial,
            expected_auto: saved_auto,
            auto: mark.as_ref().map(|(mark, unset)| (mark, *unset)),
        })
        .map_err(|error| crate::engine::Error::written(&error.into()))?;

    let start = match (selection.start, stop) {
        (None, _) => TaskRunStart::Ended,
        (_, Some(step)) => TaskRunStart::Waiting(step),
        (Some(start), None) => {
            let graph = &selection.graph;
            let step = if start.place == crate::task_graph::Place::default() {
                format!("{} from start", graph.name)
            } else {
                format!("{} from {}", graph.name, graph.step_name(&start.place))
            };
            let through = mode.runs_through() || auto == Some(AutoState::On);
            TaskRunStart::Run {
                step,
                interrupt_cursor: sqlite
                    .latest_task_event(&task.id)
                    .map_err(message)?
                    .map_or(0, |event| event.id),
                merges: auto != Some(AutoState::Off)
                    && graph.reaches_landing(&start.place, through, merges),
                stands_in: graph
                    .interactive_at(&start.place)
                    .filter(|_| opts.auto_on)
                    .map(str::to_owned),
            }
        }
    };
    let placed = if task.worktree.is_some() {
        task
    } else {
        sqlite
            .task(&task.id)
            .map_err(message)?
            .ok_or_else(|| OpsError::TaskNotFound(task.identifier.clone()))?
    };
    Ok((placed, start))
}
