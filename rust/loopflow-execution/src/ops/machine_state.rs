//! This Machine's execution readings, derived from its store in one snapshot
//! and never kept as a separate queue.

use std::collections::HashMap;

use loopflow_model::contract::{
    CheckpointAddressee, FlowSource, ReadyItem, ReadyItemKind, ReadyList, Run, RunState, RunStatus,
    RunStep, RunStepState,
};
use loopflow_model::durable::MachineRef;
use loopflow_model::id::{RunId, WorkId};
use loopflow_storage::graph::GraphNode;
use loopflow_storage::sqlite::SqliteStore;

use crate::engine::{Error, ErrorCode};
use crate::store::task_work::{decode_row, BreakpointArrival};
use crate::task_graph::CapturedGraph;

/// What waits for the person on this Machine, from its store.
pub fn ready() -> anyhow::Result<ReadyList> {
    let path = crate::store::database_path_from_env()?;
    ready_list(&crate::store::opening::open_read_only_validated(&path)?)
}

/// What waits for the person here. A checkpoint addressed to an open
/// parent's Session stays with that Session and off this list.
pub fn ready_list(store: &SqliteStore) -> anyhow::Result<ReadyList> {
    let machine = crate::store::machines::local_machine(store)?;
    let items = store
        .waiting_checkpoints()?
        .into_iter()
        .filter(|waiting| waiting.checkpoint.addressee == CheckpointAddressee::Person)
        .map(|waiting| {
            let checkpoint = waiting.checkpoint;
            Ok(ReadyItem {
                key: format!(
                    "checkpoint:{}:{}",
                    checkpoint.stop_id, checkpoint.generation
                ),
                work_id: Some(WorkId::parse(waiting.work.as_str())?),
                sentence: format!("{} is waiting for your answer.", checkpoint.question),
                kind: ReadyItemKind::Checkpoint { checkpoint },
            })
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(ReadyList {
        machine: MachineRef {
            id: Some(machine.id),
            label: machine.label,
        },
        observed_at: loopflow_storage::rows::now_unix(),
        items,
    })
}

/// `run_id` as this Machine recorded it.
pub fn run(run_id: &RunId) -> anyhow::Result<Run> {
    let path = crate::store::database_path_from_env()?;
    run_in(
        &crate::store::opening::open_read_only_validated(&path)?,
        run_id,
    )?
    .ok_or_else(|| Error::new(ErrorCode::NotFound, format!("Run {run_id} was not found")).into())
}

/// A Run with its steps named from the Flow it froze at admission. Only
/// the Work's standing primary may still move; any other Run has ended.
pub fn run_in(store: &SqliteStore, run_id: &RunId) -> anyhow::Result<Option<Run>> {
    let Some(record) = store.run(run_id)? else {
        return Ok(None);
    };
    let captured: CapturedGraph = serde_json::from_str(&record.graph)?;
    let (state, sentence) = match record.standing {
        Some(standing) => {
            let row = decode_row(standing.saved)?;
            super::run::standing_state(&row, standing.latest_attempt.as_ref())
        }
        None => (
            RunState::Ended,
            format!("A later Run replaced {}.", captured.name),
        ),
    };
    let compiled = crate::graph::compiled::compile(&captured.name, &captured.steps);
    let mut labels = HashMap::new();
    label_nodes(&compiled.steps, &mut labels);
    let steps = record
        .steps
        .into_iter()
        .enumerate()
        .map(|(index, step)| {
            let (name, stop) = match &step.stop {
                Some(stop) => {
                    let arrival: Option<BreakpointArrival> =
                        serde_json::from_str(&stop.payload).ok();
                    let name = arrival
                        .and_then(|arrival| captured.step_name_of(&arrival.cursor))
                        .unwrap_or_else(|| "checkpoint".into());
                    (name.clone(), Some(stop.checkpoint(&step.id, name)))
                }
                None => (
                    step.node
                        .and_then(|node| labels.get(&node).cloned())
                        .unwrap_or_else(|| "step".into()),
                    None,
                ),
            };
            let step_state = match (&stop, step.ended, step.exit_code) {
                (Some(_), false, _) => RunStepState::Waiting,
                (Some(_), true, _) | (None, true, Some(0)) => RunStepState::Succeeded,
                (None, true, Some(_)) => RunStepState::Failed,
                (None, true, None) if step.error.is_some() => RunStepState::Failed,
                (None, true, None) => RunStepState::Interrupted,
                (None, false, _) if state == RunState::Running => RunStepState::Running,
                (None, false, _) => RunStepState::Interrupted,
            };
            RunStep {
                id: step.id,
                execution_ordinal: index as u64 + 1,
                name,
                state: step_state,
                session_id: step.session_id,
                stop,
            }
        })
        .collect::<Vec<_>>();
    let current_step_id = steps
        .iter()
        .rev()
        .find(|step| matches!(step.state, RunStepState::Running | RunStepState::Waiting))
        .map(|step| step.id.clone());
    Ok(Some(Run {
        position: RunStatus {
            id: record.run_id,
            state,
            current_step_id,
        },
        work_id: record
            .work
            .map(|work| WorkId::parse(work.as_str()))
            .transpose()?,
        workspace_id: record.workspace_id,
        is_primary: record.is_primary,
        flow: FlowSource::Named {
            name: captured.name,
        },
        steps,
        sentence,
    }))
}

fn label_nodes(nodes: &[GraphNode], labels: &mut HashMap<u32, String>) {
    for node in nodes {
        labels.insert(node.key, node.label.clone());
        for path in &node.paths {
            label_nodes(&path.steps, labels);
        }
    }
}
