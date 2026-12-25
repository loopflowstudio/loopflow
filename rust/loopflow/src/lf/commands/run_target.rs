//! Resolve a checkpoint by step, Run, or Work. A generation needs the
//! full history of its Run or Work, even when a matching step waits now.

use std::path::Path;

use anyhow::{bail, Context, Result};
use loopflow_model::contract::{
    Checkpoint, MachineReading, MachineReadingValue, MachineState, Run, RunList, RunState,
    RunStepState, Stop, WorkExecution,
};
use loopflow_model::durable::MachineId;
use loopflow_model::id::{RunId, RunStepId, WorkId};
use loopflow_storage::sqlite::runs::{CheckpointLookup, CheckpointScope, RunPosition};

use super::read::Read;

/// A primary checkpoint. Standalone Runs continue before dispatch.
#[derive(Debug)]
pub(super) struct Resolved {
    pub step: RunStepId,
    pub generation: u64,
    pub work: Option<WorkId>,
}

/// Every Machine's reading of its Work, newest evidence first: live where
/// reachable, otherwise what was last cached.
fn works() -> Result<impl Iterator<Item = (MachineId, WorkExecution)>> {
    let readings: Vec<MachineReading<MachineState>> =
        serde_json::from_value(Read::MachinesState { status: None }.read()?)?;
    Ok(readings.into_iter().flat_map(|machine| {
        let works = match machine.reading {
            MachineReadingValue::Live { value } | MachineReadingValue::Cached { value, .. } => {
                value.works
            }
            _ => Vec::new(),
        };
        works
            .into_iter()
            .map(move |work| (machine.machine.clone(), work))
    }))
}

fn locate_run(id: &RunId) -> Result<Option<(MachineId, WorkId)>> {
    Ok(works()?
        .find(|(_, work)| work.primary_run.as_ref().is_some_and(|run| &run.id == id))
        .map(|(machine, work)| (machine, work.work_id)))
}

/// The Work `lf run pause RUN_ID` holds or stops. Only a Work's current Run
/// is paused by its id: an older Run is refused naming the live one, and a
/// standalone Run has no Work to hold.
pub fn work_of_run(run_id: &str, stop: bool) -> Result<String> {
    let id = RunId::parse(run_id).with_context(|| format!("{run_id:?} is not a Run id"))?;
    if let Ok(run) = loopflow_execution::ops::run::status_for_selector(id.as_str()) {
        let Some(work) = run.work_id else {
            if stop {
                bail!("Run {id} is standalone: stop it with Ctrl-C in the terminal that runs it");
            }
            bail!("Run {id} is standalone: it has no Work to pause; `--stop` ends it");
        };
        return held_by_current_run(&id, work.as_str(), current_run(work.as_str())?, stop);
    }
    locate_run(&id)?
        .map(|(_, work)| work.to_string())
        .with_context(|| format!("Run {id} was not found on any Machine"))
}

/// `work` for a Run id that is its current Run (or whose current Run is unknown);
/// an older Run is refused naming the live one.
fn held_by_current_run(
    id: &RunId,
    work: &str,
    current: Option<RunId>,
    stop: bool,
) -> Result<String> {
    match current {
        Some(current) if &current != id => bail!(
            "Run {id} is not {work}'s current Run; {current} is. Name that Run to {}",
            if stop { "stop it" } else { "pause the Work" }
        ),
        _ => Ok(work.to_string()),
    }
}

/// The Run a Work's pause or stop would reach, as the Machines report it.
fn current_run(work: &str) -> Result<Option<RunId>> {
    Ok(works()?
        .find(|(_, execution)| execution.work_id.as_str() == work)
        .and_then(|(_, execution)| execution.primary_run)
        .map(|run| run.id))
}

/// Resolve a Run before Work routing. Only standalone attempts execute here.
pub fn resolve_run(
    cli: &mut crate::lf::Cli,
) -> Result<Option<super::graph::StandaloneContinuation>> {
    use crate::lf::{Commands, TaskCommand};
    let Some(Commands::Task { cmd }) = &mut cli.command else {
        return Ok(None);
    };
    let TaskCommand::Run(args) = cmd else {
        return Ok(None);
    };
    let Some(target) = args.issue.as_deref() else {
        return Ok(None);
    };
    let (head, fence) = split_fence(target)?;
    let Ok(id) = RunId::parse(head) else {
        return Ok(None);
    };
    let generation = requested_generation(target, fence, args.generation)?;
    let store = local_store()?;
    let (work, state, checkpoint) = if let Some(header) = store.run_header(&id)? {
        let (state, sentence) = loopflow_execution::ops::run::reading(&header)?;
        match header.position {
            RunPosition::Standalone {
                attempt,
                waiting,
                cwd,
                saved_position,
                ..
            } => {
                if let Some(asked) = generation {
                    if !waiting || asked != store.standalone_generation(&id)? {
                        bail!("Run {id} is not waiting at stop {asked}: it was already answered or has moved on");
                    }
                }
                if state == RunState::Running {
                    bail!("Run {id}: {sentence}");
                }
                if state == RunState::Ended {
                    bail!("Run {id} has ended");
                }
                if !waiting && args.decision.is_some() {
                    bail!("--decision requires a waiting checkpoint");
                }
                let saved = saved_position
                    .with_context(|| format!("Run {id} has no saved position to retry from"))?;
                return super::graph::StandaloneContinuation::read(
                    attempt.id,
                    cwd.context("Run has no recorded directory")?.into(),
                    &saved,
                    waiting,
                    args.decision,
                    args.reason.as_deref(),
                )
                .map(Some);
            }
            RunPosition::Replaced(current) => {
                bail!("Run {id} was replaced. The latest Run is {current}")
            }
            RunPosition::Ended => bail!("Run {id} has ended"),
            RunPosition::Primary(primary) => (
                header.work.context("Primary Run has no Work")?.to_string(),
                state,
                primary.saved.breakpoint.is_some(),
            ),
        }
    } else {
        let (_, work) = works()?
            .find(|(_, work)| work.primary_run.as_ref().is_some_and(|run| run.id == id))
            .with_context(|| format!("Run {id} was not found on any Machine"))?;
        let checkpoint = work
            .checkpoints
            .iter()
            .any(|stop| stop.run_id == id && stop.answer.is_none());
        (
            work.work_id.to_string(),
            work.primary_run.context("Missing primary Run")?.state,
            checkpoint,
        )
    };
    match state {
        RunState::Running => bail!("Run {id} is still running"),
        RunState::Ended => bail!("Run {id} has ended"),
        RunState::Waiting if checkpoint => cmd.make_reply(&mut cli.work)?,
        _ if generation.is_some() || args.decision.is_some() => {
            bail!("@N, --generation and --decision require a waiting checkpoint")
        }
        _ => args.issue = Some(work),
    }
    Ok(None)
}

fn local_store() -> Result<loopflow_storage::sqlite::SqliteStore> {
    // A short-lived handle on the same database the server uses.
    let config = loopflow_execution::store::storage_config_from_env()?;
    let store =
        loopflow_execution::runtime::block_on(loopflow_execution::store::open_store(&config))?;
    Ok(store.sqlite)
}

fn usage(message: String) -> anyhow::Error {
    clap::Error::raw(
        clap::error::ErrorKind::MissingRequiredArgument,
        format!("{message}\n"),
    )
    .into()
}

/// `RUN_ID@N` split into the name and the generation it fences.
fn split_fence(target: &str) -> Result<(&str, Option<u64>)> {
    let Some((head, n)) = target.split_once('@') else {
        return Ok((target, None));
    };
    let generation = n.parse::<u64>().map_err(|_| {
        usage(format!(
            "{target:?}: the fence after @ must be a generation number"
        ))
    })?;
    Ok((head, Some(generation)))
}

fn requested_generation(
    target: &str,
    fenced: Option<u64>,
    generation: Option<u64>,
) -> Result<Option<u64>> {
    let generation = match (fenced, generation) {
        (Some(a), Some(b)) if a != b => {
            return Err(usage(format!(
                "{target} conflicts with --generation {b}: name the generation once"
            )))
        }
        (a, b) => a.or(b),
    };
    Ok(generation)
}

/// Resolve `target` (`RUN_ID`, `RUN_ID@N`, a step id, or a Work) and
/// `--generation` to the one stop being answered.
pub(super) fn resolve(directory: &Path, target: &str, generation: Option<u64>) -> Result<Resolved> {
    let (head, fenced) = split_fence(target)?;
    let generation = requested_generation(target, fenced, generation)?;
    if let Ok(step) = RunStepId::parse(head) {
        let generation = generation.ok_or_else(|| {
            usage(format!(
                "Name the checkpoint generation: lf run {step} --generation <N>"
            ))
        })?;
        return Ok(Resolved {
            step,
            generation,
            work: None,
        });
    }
    match RunId::parse(head) {
        Ok(run) => resolve_scope(CheckpointScope::Run(&run), generation, head),
        Err(_) => {
            let work = work_id(directory, head)?
                .with_context(|| format!("{head:?} is not a Run, a step or a Work"))?;
            resolve_scope(CheckpointScope::Work(&work), generation, head)
        }
    }
}

fn resolve_scope(
    scope: CheckpointScope<'_>,
    generation: Option<u64>,
    target: &str,
) -> Result<Resolved> {
    let Some(generation) = generation else {
        return waiting_checkpoint(scope, target);
    };
    let mut lookup = local_store()?.checkpoint_step(scope, generation)?;
    let peer = match lookup {
        CheckpointLookup::NotFound => peer_for(scope)?,
        _ => None,
    };
    if let Some((machine, work)) = &peer {
        lookup =
            peer_checkpoint(scope, generation, machine, work, Read::read).with_context(|| {
                format!("Cannot verify checkpoint history for {target} on {machine}")
            })?;
    }
    match lookup {
        CheckpointLookup::Unique { step, work } => Ok(Resolved {
            step,
            generation,
            work: Some(work),
        }),
        CheckpointLookup::Ambiguous { run, open } => {
            let (origin, route) = match peer {
                Some((machine, work)) => {
                    (format!(" --machine {machine}"), format!(" --work {work}"))
                }
                None => (String::new(), String::new()),
            };
            let mut message = format!(
                "{target} has more than one checkpoint at generation {generation}. \
                 Inspect with `lf{origin} run show {run}`."
            );
            if let Some(step) = open {
                message.push_str(&format!(
                    " To answer the waiting step, run `lf run {step} --generation {generation}{route}`."
                ));
            }
            bail!("{message}")
        }
        CheckpointLookup::NotFound => {
            bail!("{target} has no waiting checkpoint at generation {generation}")
        }
    }
}

// A Machine reading can locate the Run, but only its full history can
// distinguish the waiting checkpoint from earlier ones with the same number.
fn peer_for(scope: CheckpointScope<'_>) -> Result<Option<(MachineId, WorkId)>> {
    match scope {
        CheckpointScope::Work(work) => Ok(super::work_route::route_to(work.as_str(), None)?
            .map(|route| (route.machine_id, work.clone()))),
        CheckpointScope::Run(run) => locate_run(run),
    }
}

fn peer_checkpoint(
    scope: CheckpointScope<'_>,
    generation: u64,
    machine: &MachineId,
    work: &WorkId,
    read: impl Fn(Read) -> Result<serde_json::Value>,
) -> Result<CheckpointLookup> {
    let mut matched = None;
    let mut multiple = false;
    let mut inspect = |id: RunId| -> Result<()> {
        let run: Run = serde_json::from_value(read(Read::RunShow {
            work_id: Some(work.clone()),
            machine: Some(machine.clone()),
            run_id: id.clone(),
        })?)?;
        if run.status.id != id || run.work_id.as_ref() != Some(work) {
            bail!("Expected Run {id} of Work {work}");
        }
        if !run.is_primary {
            return Ok(());
        }
        for step in run.steps {
            if !matches!(step.stop, Some(Stop::Checkpoint(stop)) if stop.generation == generation) {
                continue;
            }
            multiple |= matched.is_some();
            let waiting = step.state == RunStepState::Waiting;
            if matched.is_none() || waiting {
                matched = Some((id.clone(), step.id, waiting));
            }
        }
        Ok(())
    };
    match scope {
        CheckpointScope::Run(run) => inspect(run.clone())?,
        CheckpointScope::Work(_) => {
            let mut after = None;
            loop {
                let page: RunList = serde_json::from_value(read(Read::RunList {
                    work_id: Some(work.clone()),
                    machine: Some(machine.clone()),
                    current: false,
                    after,
                    limit: 100,
                })?)?;
                for entry in page.entries {
                    inspect(entry.run_id)?;
                }
                let Some(next) = page.next else { break };
                after = Some(next);
            }
        }
    }
    Ok(match matched {
        None => CheckpointLookup::NotFound,
        Some((run, step, waiting)) if multiple => CheckpointLookup::Ambiguous {
            run,
            open: waiting.then_some(step),
        },
        Some((_, step, _)) => CheckpointLookup::Unique {
            step,
            work: work.clone(),
        },
    })
}

pub(super) fn work_id(directory: &Path, address: &str) -> Result<Option<WorkId>> {
    if let Ok(id) = WorkId::parse(address) {
        return Ok(Some(id));
    }
    let store = loopflow_execution::store::read_existing_registry()?.context("no saved Work")?;
    Ok(super::work::select(&store.sqlite, directory, address, true)?.map(|work| work.id))
}

/// The one waiting checkpoint to answer.
fn waiting_checkpoint(scope: CheckpointScope<'_>, target: &str) -> Result<Resolved> {
    let mut waiting: Vec<Checkpoint> = works()?
        .flat_map(|(_, execution)| execution.checkpoints)
        .filter(|checkpoint| match scope {
            CheckpointScope::Run(run) => checkpoint.run_id == *run,
            CheckpointScope::Work(work) => checkpoint.work_id.as_ref() == Some(work),
        })
        .filter(|checkpoint| checkpoint.answer.is_none())
        .collect();
    match waiting.len() {
        0 => bail!("{target} has no waiting checkpoint"),
        1 => {
            let checkpoint = waiting.remove(0);
            Ok(Resolved {
                step: checkpoint.run_step_id,
                generation: checkpoint.generation,
                work: checkpoint.work_id,
            })
        }
        _ => Err(usage(format!(
            "{target} has {} waiting checkpoints; choose one:\n{}",
            waiting.len(),
            waiting
                .iter()
                .map(|stop| format!("  lf run {}@{}", stop.run_id, stop.generation))
                .collect::<Vec<_>>()
                .join("\n")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_work_checks_every_page_even_after_finding_a_waiting_step() {
        use serde_json::json;
        let machine = MachineId::new();
        let work = WorkId::new();
        let old = RunId::new();
        let current = RunId::new();
        let open = RunStepId::new();
        let history = |id: &RunId, step: &RunStepId, state: &str| {
            json!({
                "status": {"id": id, "state": state, "current_step_id": step},
                "work_id": work, "workspace_id": null, "is_primary": true,
                "flow": {"kind": "named", "name": "proof"}, "sentence": "",
                "steps": [{
                    "id": step, "execution_ordinal": 1, "name": "review",
                    "state": if id == &current { "waiting" } else { "interrupted" },
                    "session_id": null, "exit_code": null, "error": null,
                    "stop": {
                        "kind": "checkpoint", "stop_id": "stop_1", "run_step_id": step,
                        "run_id": id, "work_id": work, "generation": 1, "question": "Ship it?",
                        "options": [], "page_path": null, "answer": null, "addressee": {"kind":"person"}
                    }
                }]
            })
        };
        let read = |request| {
            Ok(match request {
                Read::RunList { after: None, .. } => json!({
                    "entries": [{"run_id": current, "state": "waiting", "sentence": ""}], "next": current,
                }),
                Read::RunList {
                    after: Some(cursor),
                    ..
                } if cursor == current => json!({
                    "entries": [{"run_id": old, "state": "ended", "sentence": ""}], "next": null,
                }),
                Read::RunShow { run_id, .. } if run_id == current => {
                    history(&current, &open, "waiting")
                }
                Read::RunShow { run_id, .. } if run_id == old => {
                    history(&old, &RunStepId::new(), "ended")
                }
                _ => panic!("unexpected checkpoint read"),
            })
        };
        let scope = CheckpointScope::Work(&work);
        let run = CheckpointScope::Run(&current);
        assert_eq!(
            peer_checkpoint(run, 2, &machine, &work, read).unwrap(),
            CheckpointLookup::NotFound
        );
        assert_eq!(
            peer_checkpoint(run, 1, &machine, &work, read).unwrap(),
            CheckpointLookup::Unique {
                step: open.clone(),
                work: work.clone(),
            }
        );
        assert_eq!(
            peer_checkpoint(scope, 1, &machine, &work, read).unwrap(),
            CheckpointLookup::Ambiguous {
                run: current.clone(),
                open: Some(open.clone()),
            }
        );
        for fail_page in [true, false] {
            let error = peer_checkpoint(scope, 1, &machine, &work, |request| match &request {
                Read::RunList { after: Some(_), .. } if fail_page => bail!("missing history"),
                Read::RunShow { run_id, .. } if run_id == &old => bail!("missing history"),
                _ => read(request),
            })
            .unwrap_err();
            assert_eq!(error.to_string(), "missing history");
        }
    }

    #[test]
    fn an_older_run_is_refused_naming_the_live_one() {
        let old = RunId::parse("run_a1b2c3d4e5f60718293a4b5c6d7e8f90").unwrap();
        let live = RunId::parse("run_d4e5f60718293a4b5c6d7e8f90a1b2c3").unwrap();
        let error = held_by_current_run(&old, "work_1", Some(live.clone()), false)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("run_d4e5f60718293a4b5c6d7e8f90a1b2c3")
                && error.contains("pause the Work")
        );
        assert!(held_by_current_run(&old, "work_1", Some(live), true)
            .unwrap_err()
            .to_string()
            .contains("stop it"));
        assert_eq!(
            held_by_current_run(&old, "work_1", Some(old.clone()), false).unwrap(),
            "work_1"
        );
    }

    #[test]
    fn exact_step_requires_a_fence() {
        let step = RunStepId::new();
        let resolve_step = |target: &str, generation| resolve(Path::new("."), target, generation);
        assert!(resolve_step(step.as_str(), None)
            .unwrap_err()
            .to_string()
            .contains("--generation"));
        for result in [
            resolve_step(step.as_str(), Some(3)),
            resolve_step(&format!("{step}@3"), None),
        ] {
            assert!(
                matches!(result.unwrap(), Resolved { step: resolved, generation: 3, .. } if resolved == step)
            );
        }
    }
}
