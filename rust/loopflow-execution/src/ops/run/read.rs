use std::{collections::HashMap, path::Path};

use crate::process::{os_process::run_evidence, GraphHeld};
use crate::store::ProcessIdentityEvidence;
use loopflow_model::contract::{
    ExternalWait, FlowSource, ListedRun, Run, RunList, RunState, RunStatus, RunStep, RunStepState,
    Stop,
};
use loopflow_model::id::{LfProcessId, RunId, WorkId};
use loopflow_storage::graph::{CompiledGraph, GraphNode};
use loopflow_storage::graph_process::{Execution, ExecutionResult};
use loopflow_storage::sqlite::runs::{RecordedStop, RunHeader, RunPosition};
use loopflow_storage::sqlite::SqliteStore;

use crate::engine::{Error, ErrorCode};
use crate::store::task_work::BreakpointArrival;
use crate::task_graph::CapturedGraph;

/// The CLI lists a bounded page of positions without reading any step history.
pub fn list(
    directory: Option<&Path>,
    work: Option<&str>,
    after: Option<&RunId>,
    limit: u32,
    current: bool,
) -> anyhow::Result<RunList> {
    let store = super::super::machine_state::local_store()?;
    let repo = match directory {
        Some(directory) => crate::repository::containing(directory)?.map(|repo| repo.to_string()),
        None => None,
    };
    let checkout = directory.and_then(|directory| crate::git::worktree_root(directory).ok());
    let mut entries: Vec<ListedRun> = Vec::new();
    let mut cursor = after.cloned();
    let next = 'pages: loop {
        let (headers, next) = store.run_headers(
            repo.as_deref(),
            checkout.as_deref(),
            work,
            cursor.as_ref(),
            limit,
        )?;
        for header in headers {
            let (state, sentence) = reading(&header)?;
            if current && !matches!(state, RunState::Running | RunState::Waiting) {
                continue;
            }
            if entries.len() == limit as usize {
                break 'pages entries.last().map(|run| run.run_id.clone());
            }
            entries.push(ListedRun {
                run_id: header.run_id,
                state,
                sentence,
            });
        }
        match next {
            Some(next) => cursor = Some(next),
            None => break None,
        }
    };
    Ok(RunList { entries, next })
}

pub fn reading(header: &RunHeader) -> anyhow::Result<(RunState, String)> {
    if let RunPosition::Primary(primary) = &header.position {
        return super::primary_state(primary);
    }
    #[derive(serde::Deserialize)]
    struct Name {
        name: String,
    }
    let Name { name } = serde_json::from_str(&header.graph)?;
    Ok(match &header.position {
        RunPosition::Primary(_) => unreachable!("primary Run returned its saved position"),
        RunPosition::Ended => (RunState::Ended, format!("{name} ended.")),
        RunPosition::Replaced(_) => (RunState::Ended, format!("A later Run replaced {name}.")),
        RunPosition::Standalone {
            attempt,
            steps,
            waiting,
            saved_position,
            ..
        } => match run_evidence(Some(attempt), steps) {
            ProcessIdentityEvidence::Live => (RunState::Running, format!("Running {name}.")),
            ProcessIdentityEvidence::Unknown => (
                RunState::Running,
                format!("Cannot confirm whether {name} is still running."),
            ),
            ProcessIdentityEvidence::Dead if *waiting => (
                RunState::Waiting,
                format!("Waiting at a checkpoint on {name}."),
            ),
            ProcessIdentityEvidence::Dead if attempt.result() == ExecutionResult::Succeeded => {
                (RunState::Ended, format!("Reached the end of {name}."))
            }
            ProcessIdentityEvidence::Dead => {
                #[derive(serde::Deserialize)]
                struct Saved {
                    position: Option<loopflow_storage::graph::GraphPosition>,
                }
                let position = saved_position
                    .as_deref()
                    .map(serde_json::from_str::<Saved>)
                    .transpose()?
                    .and_then(|s| s.position);
                let compiled: CompiledGraph = serde_json::from_str(&header.graph)?;
                let step =
                    position.and_then(|p| compiled.node_at(p.key).map(|node| node.label.clone()));
                stopped(&name, step.as_deref(), Some(attempt))
            }
        },
    })
}

pub(super) fn stopped(
    name: &str,
    step: Option<&str>,
    attempt: Option<&Execution>,
) -> (RunState, String) {
    let at = step.map(|step| format!(" at {step}")).unwrap_or_default();
    if let Some(attempt) = attempt {
        if attempt.exit_code == Some(GraphHeld::EXIT.into()) {
            let reason = attempt.error.as_deref().unwrap_or("").trim_end_matches('.');
            if let Some(block) = reason.strip_prefix(GraphHeld::BLOCKED_PREFIX) {
                return (
                    RunState::Failed,
                    format!("{name} blocked{at}: {}.", block.trim()),
                );
            }
            let detail = if reason.is_empty() {
                String::new()
            } else {
                format!(": {reason}")
            };
            return (RunState::Interrupted, format!("{name} held{at}{detail}."));
        }
        if attempt.result() == ExecutionResult::Failed {
            return (RunState::Failed, format!("{name} failed{at}."));
        }
    }
    (RunState::Interrupted, format!("{name} stopped{at}."))
}

/// `run_id` as this Machine recorded it.
pub fn status(run_id: &RunId) -> anyhow::Result<Run> {
    run_in(&super::super::machine_state::local_store()?, run_id)?
        .ok_or_else(|| not_found(run_id.as_str()))
}

/// `run.pause`: hold `work_id` through its current Run, or end that Run with
/// `stop`. A Run that has ended or been replaced holds nothing, so naming it
/// is refused instead of reaching a later Run.
pub fn pause(work_id: &WorkId, run_id: &RunId, stop: bool) -> anyhow::Result<Run> {
    let run = status(run_id)?;
    let refused =
        |message: String| -> anyhow::Error { Error::new(ErrorCode::Conflict, message).into() };
    if run.work_id.as_ref() != Some(work_id) {
        return Err(refused(format!(
            "Run {run_id} does not belong to {work_id}"
        )));
    }
    if !run.is_primary || run.status.state == RunState::Ended {
        return Err(refused(format!(
            "Run {run_id} is not {work_id}'s current Run"
        )));
    }
    match stop {
        true => drop(crate::engine::task::interrupt(work_id.as_str())?),
        false => drop(crate::ops::task::pause::pause(work_id.as_str())?),
    }
    status(run_id)
}

/// Briefly accept the attempt ID printed by released standalone Runs.
pub fn status_for_selector(selector: &str) -> anyhow::Result<Run> {
    let store = super::super::machine_state::local_store()?;
    let id = match RunId::parse(selector) {
        Ok(id) => Some(id),
        Err(_) => match LfProcessId::parse(selector) {
            Ok(attempt) => store.run_id_for_attempt(&attempt)?,
            Err(_) => None,
        },
    };
    match id {
        Some(id) => run_in(&store, &id)?,
        None => None,
    }
    .ok_or_else(|| not_found(selector))
}

fn not_found(selector: &str) -> anyhow::Error {
    Error::new(ErrorCode::NotFound, format!("Run {selector} was not found")).into()
}

/// One Run, with the steps named by its frozen Flow.
fn run_in(store: &SqliteStore, run_id: &RunId) -> anyhow::Result<Option<Run>> {
    let Some(record) = store.run(run_id)? else {
        return Ok(None);
    };
    let header = record.header;
    let (state, sentence) = reading(&header)?;
    let work_id = header
        .work
        .as_ref()
        .map(|work| WorkId::parse(work.as_str()))
        .transpose()?;
    let captured = header
        .is_primary
        .then(|| serde_json::from_str::<CapturedGraph>(&header.graph))
        .transpose()?;
    let compiled = match &captured {
        Some(graph) => crate::graph::compiled::compile(&graph.name, &graph.steps),
        None => serde_json::from_str::<CompiledGraph>(&header.graph)?,
    };
    let mut labels = HashMap::new();
    label_nodes(&compiled.steps, &mut labels);
    let steps = record
        .steps
        .into_iter()
        .enumerate()
        .map(|(index, step)| {
            let (mut name, stop) = match step.stop {
                Some(RecordedStop::Checkpoint {
                    payload,
                    checkpoint,
                }) => {
                    let arrival: Option<BreakpointArrival> = serde_json::from_str(&payload).ok();
                    let name = arrival
                        .and_then(|arrival| captured.as_ref()?.step_name_of(&arrival.cursor))
                        .unwrap_or_else(|| "checkpoint".into());
                    let checkpoint = checkpoint.into_checkpoint(
                        step.id.clone(),
                        header.run_id.clone(),
                        work_id.clone(),
                        name.clone(),
                    );
                    (name, Some(Stop::Checkpoint(Box::new(checkpoint))))
                }
                Some(RecordedStop::ExternalWait) => (
                    "External wait".into(),
                    Some(Stop::ExternalWait(ExternalWait {
                        run_step_id: step.id.clone(),
                        run_id: header.run_id.clone(),
                        work_id: work_id.clone(),
                    })),
                ),
                None => (
                    step.node
                        .and_then(|node| labels.get(&node).cloned())
                        .unwrap_or_else(|| "step".into()),
                    None,
                ),
            };
            if let Some(pass) = loopflow_storage::graph::loop_passes(&step.iterations) {
                name.push_str(&format!(" · {pass}"));
            }
            let step_state = match (&stop, step.ended_at.is_some(), step.exit_code) {
                (Some(_), false, _) if state == RunState::Ended => RunStepState::Interrupted,
                (Some(_), false, _) => RunStepState::Waiting,
                (Some(Stop::Checkpoint(checkpoint)), true, _) if checkpoint.answer.is_some() => {
                    RunStepState::Succeeded
                }
                (Some(Stop::ExternalWait(_)), true, Some(0)) => RunStepState::Succeeded,
                (Some(_), true, _) => RunStepState::Interrupted,
                (None, true, Some(code))
                    if code == i32::from(GraphHeld::EXIT)
                        && !step
                            .error
                            .as_deref()
                            .is_some_and(|e| e.starts_with(GraphHeld::BLOCKED_PREFIX)) =>
                {
                    RunStepState::Interrupted
                }
                (None, true, code) => {
                    match ExecutionResult::of(step.ended_at, code, step.error.as_deref()) {
                        ExecutionResult::Succeeded => RunStepState::Succeeded,
                        ExecutionResult::Failed => RunStepState::Failed,
                        ExecutionResult::Unknown if step.error.is_some() => RunStepState::Failed,
                        _ => RunStepState::Interrupted,
                    }
                }
                (None, false, _) if state == RunState::Running => RunStepState::Running,
                (None, false, _) => RunStepState::Interrupted,
            };
            RunStep {
                id: step.id,
                execution_ordinal: index as u64 + 1,
                name,
                state: step_state,
                session_id: step.session_id,
                exit_code: step.exit_code,
                error: step.error,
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
        status: RunStatus {
            id: header.run_id,
            state,
            current_step_id,
        },
        work_id,
        workspace_id: header.workspace_id,
        is_primary: header.is_primary,
        flow: if captured.is_some_and(|graph| graph.ephemeral) {
            FlowSource::Ephemeral {
                compiled: serde_json::from_str(&header.graph)?,
            }
        } else {
            FlowSource::Named {
                name: compiled.name,
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::task_work::{place_moved_task_graph, TaskGraphRecord};

    #[test]
    fn surviving_step_blocks_retry_until_its_identity_is_known_dead() {
        use crate::ops::task_execution::{
            open_graph_execution, task_execution_blockers, TaskExecutionState,
        };
        use loopflow_storage::graph::GraphPosition;
        use loopflow_storage::graph_process::{ExecutionStart, RunOwner};
        let (home, store, work) = loopflow_storage::test_fixture::unowned_task();
        let flow = CapturedGraph::load("feature", home.path())
            .unwrap()
            .unwrap();
        let compiled = crate::graph::compiled::compile("feature", &flow.steps);
        let attempt = LfProcessId::new();
        let step = LfProcessId::new();
        let start = ExecutionStart::reserved(1);
        store
            .record_graph(
                &attempt,
                &compiled,
                Some(&work),
                &start,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let run = store.run_id_for_attempt(&attempt).unwrap().unwrap();
        store
            .record_graph_step(
                &attempt,
                &step,
                &GraphPosition {
                    key: compiled.steps[0].key,
                    iterations: vec![vec![1]],
                },
                &start,
            )
            .unwrap();
        store
            .finish_run(RunOwner::GraphRun, &attempt, 2, Some(1), None)
            .unwrap();

        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        for (identity, expected) in [
            (Some(started), TaskExecutionState::Running),
            (None, TaskExecutionState::Unknown),
        ] {
            store.record_graph_step_pid(&step, pid, identity).unwrap();
            assert_eq!(
                open_graph_execution(&store, &work).unwrap().unwrap().state,
                expected
            );
            assert_eq!(task_execution_blockers(&store, &work).unwrap().len(), 1);
            let detail = run_in(&store, &run).unwrap().unwrap();
            assert_eq!(detail.status.state, RunState::Running);
            assert_eq!(
                detail.steps[0].name,
                format!("{} · pass 2", compiled.steps[0].label)
            );
        }
        // A reused PID belongs to another process.
        store
            .record_graph_step_pid(&step, pid, Some(started - 60))
            .unwrap();
        assert!(open_graph_execution(&store, &work).unwrap().is_none());
        assert!(task_execution_blockers(&store, &work).unwrap().is_empty());
        let detail = run_in(&store, &run).unwrap().unwrap();
        assert_eq!(detail.status.state, RunState::Failed);
        assert_eq!(detail.steps[0].state, RunStepState::Interrupted);
    }

    #[test]
    fn run_and_step_distinguish_interrupt_hold_block_and_failure() {
        use loopflow_storage::graph_process::RunOwner;
        let (_home, store, _) = loopflow_storage::test_fixture::unowned_task();
        for (code, error, state, step_state, sentence) in [
            (
                130,
                None,
                RunState::Interrupted,
                RunStepState::Interrupted,
                "build stopped.",
            ),
            (
                130,
                Some("error"),
                RunState::Failed,
                RunStepState::Failed,
                "build failed.",
            ),
            (
                3,
                Some("take over."),
                RunState::Interrupted,
                RunStepState::Interrupted,
                "build held: take over.",
            ),
            (
                3,
                Some("Graph is blocked: pending."),
                RunState::Failed,
                RunStepState::Failed,
                "build blocked: pending.",
            ),
            (
                1,
                None,
                RunState::Failed,
                RunStepState::Failed,
                "build failed.",
            ),
        ] {
            let attempt = store.test_graph("build", "/repo", &[("gate", None)], None);
            let run = store.run_id_for_attempt(&attempt).unwrap().unwrap();
            let graph = store.graph_process(attempt.as_str()).unwrap().unwrap().0;
            store
                .finish_run(
                    RunOwner::GraphStep,
                    &graph.latest().unwrap().run.id,
                    2,
                    Some(code),
                    error,
                )
                .unwrap();
            store
                .finish_run(RunOwner::GraphRun, &attempt, 2, Some(code), error)
                .unwrap();
            let detail = run_in(&store, &run).unwrap().unwrap();
            assert_eq!(detail.status.state, state);
            assert_eq!(detail.steps[0].state, step_state);
            assert_eq!(detail.sentence, sentence);
        }
    }

    #[test]
    fn external_wait_reads_as_a_stop_with_only_its_routing_ids() {
        let (home, store, work) = loopflow_storage::test_fixture::unowned_task();
        let graph = CapturedGraph::load("feature", home.path())
            .unwrap()
            .unwrap();
        let captured = serde_json::to_string(&graph).unwrap();
        store.take_up_task_graph(&work, &captured).unwrap();
        let run = store.task_graph_row(&work).unwrap().unwrap().run_id;
        let db = rusqlite::Connection::open(store.path().unwrap()).unwrap();
        let step = loopflow_model::id::RunStepId::new();
        db.execute(
            "INSERT INTO run_steps(id, run_id, started_at, stop_kind, stop_generation, stop_payload)
             VALUES(?1,?2,1,'external_wait',1,'{}')",
            [step.as_str(), run.as_str()],
        )
        .unwrap();

        let detail = run_in(&store, &run).unwrap().unwrap();
        assert_eq!(detail.status.state, RunState::Waiting);
        assert_eq!(detail.status.current_step_id.as_ref(), Some(&step));
        assert_eq!(
            detail.steps[0].stop,
            Some(Stop::ExternalWait(ExternalWait {
                run_step_id: step,
                run_id: run,
                work_id: Some(WorkId::parse(work.as_str()).unwrap()),
            }))
        );
    }

    #[test]
    fn finished_work_run_reads_as_ended_until_superseded() {
        let (home, store, work) = loopflow_storage::test_fixture::unowned_task();
        let graph = CapturedGraph::load("feature", home.path())
            .unwrap()
            .unwrap();
        let step = "after-explore";
        let arrival = BreakpointArrival {
            id: LfProcessId::new(),
            cursor: graph.find(step).unwrap().cursor(),
            graph_process: None,
            position: None,
        };
        let fresh_capture = serde_json::to_string(&graph).unwrap();
        place_moved_task_graph(
            &store,
            &work,
            &TaskGraphRecord {
                graph,
                step: step.into(),
                breakpoint: Some(arrival),
                run_start: None,
            },
            None,
        )
        .unwrap();
        let id = store.task_graph_row(&work).unwrap().unwrap().run_id;
        let waiting = run_in(&store, &id).unwrap().unwrap();
        assert_eq!(waiting.status.state, RunState::Waiting);
        let checkpoint = waiting.status.current_step_id.unwrap();
        let Some(Stop::Checkpoint(stop)) = &waiting.steps[0].stop else {
            panic!("waiting step is a checkpoint");
        };
        assert_eq!(stop.run_id, id);
        assert_eq!(stop.work_id, waiting.work_id);
        assert_eq!(stop.run_step_id, checkpoint);
        assert_eq!(stop.answer, None);

        let task = store.task(&work).unwrap().unwrap();
        store.complete_task_now(&task, None, None).unwrap();

        let assert_ended = |sentence: &str| {
            let status = run_in(&store, &id).unwrap().unwrap();
            assert_eq!(status.status.state, RunState::Ended);
            assert_eq!(status.sentence, sentence);
            assert!(status.status.current_step_id.is_none());
            assert_eq!(status.steps[0].id, checkpoint);
            assert_eq!(status.steps[0].state, RunStepState::Interrupted);
            let (headers, _) = store.run_headers(None, None, None, None, 10).unwrap();
            let listed = headers.iter().find(|header| header.run_id == id).unwrap();
            assert_eq!(
                reading(listed).unwrap(),
                (RunState::Ended, sentence.to_owned())
            );
        };
        assert_ended("feature ended.");

        store.reopen_task(&work, None).unwrap();
        let restored = run_in(&store, &id).unwrap().unwrap();
        assert_eq!(restored.status.state, RunState::Waiting);
        let renewed = restored.status.current_step_id.unwrap();
        assert_ne!(renewed, checkpoint);
        assert_eq!(restored.steps[0].state, RunStepState::Interrupted);
        assert_eq!(restored.steps[1].id, renewed);
        assert_eq!(restored.steps[1].state, RunStepState::Waiting);

        store.take_up_task_graph(&work, &fresh_capture).unwrap();
        assert_ended("A later Run replaced feature.");
    }
}
