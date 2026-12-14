//! Naming a Run: `RUN_ID`, and the `RUN_ID@N` fence that names one of its
//! checkpoints, resolved on this Machine first and then on the others.

use std::path::Path;

use anyhow::{bail, Context, Result};
use loopflow_model::contract::{
    Checkpoint, MachineReading, MachineReadingValue, MachineState, Run, RunList, RunStepState,
    Stop, WorkExecution,
};
use loopflow_model::durable::MachineId;
use loopflow_model::id::{LfProcessId, RunId, RunStepId, WorkId};
use loopflow_storage::sqlite::runs::{CheckpointLookup, CheckpointScope};

use super::read::Read;

/// The stop a fenced `lf run` addresses.
#[derive(Debug)]
pub enum Resolved {
    /// One checkpoint of a primary Run, on this Machine or another.
    Checkpoint {
        step: RunStepId,
        generation: u64,
        work: Option<WorkId>,
    },
    /// A standalone Run parked at its checkpoint, on this Machine.
    Standalone(LfProcessId),
}

/// Every Machine's reading of its Work, newest evidence first: live where
/// reachable, otherwise what was last cached.
fn works() -> Result<impl Iterator<Item = (MachineId, WorkExecution)>> {
    let readings: Vec<MachineReading<MachineState>> =
        serde_json::from_value(Read::MachinesState { status: None }.read()?)?;
    Ok(readings
        .into_iter()
        .filter_map(|machine| match machine.reading {
            MachineReadingValue::Live { value } | MachineReadingValue::Cached { value, .. } => {
                Some(
                    value
                        .works
                        .into_iter()
                        .map(move |work| (machine.machine.clone(), work)),
                )
            }
            _ => None,
        })
        .flatten())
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
        return held_by_current_run(
            &id,
            &work.to_string(),
            current_run(&work.to_string())?,
            stop,
        );
    }
    works()?
        .find(|(_, work)| work.primary_run.as_ref().is_some_and(|run| run.id == id))
        .map(|(_, work)| work.work_id.to_string())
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

/// The parked standalone attempt `lf run` continues, and its loop decision.
/// `None` when `args` names a primary Run's stop.
pub fn standalone_attempt(
    args: &crate::lf::CheckpointAnswerArgs,
) -> Result<
    Option<(
        LfProcessId,
        Option<loopflow_execution::graph::transitions::GraphDecision>,
    )>,
> {
    let (head, fenced) = split_fence(&args.target)?;
    let Ok(run) = RunId::parse(head) else {
        return Ok(None);
    };
    let store = local_store()?;
    let Some((attempt, generation, continued_by)) = store.latest_standalone_park(&run)? else {
        return Ok(None);
    };
    if let Some(asked) = fenced.or(args.generation) {
        if asked != generation {
            bail!(
                "Run {run} is at stop {generation}, not {asked}: it was already answered or has moved on"
            );
        }
    }
    if let Some(next) = continued_by {
        bail!("Graph run {attempt} has already been continued by {next}");
    }
    Ok(Some((attempt, args.decision)))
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

fn fence(checkpoint: &Checkpoint) -> String {
    format!("lf run {}@{}", checkpoint.run_id, checkpoint.generation)
}

/// Resolve `target` (`RUN_ID`, `RUN_ID@N`, a step id, or a Work) and
/// `--generation` to the one stop being answered.
pub fn resolve(directory: &Path, target: &str, generation: Option<u64>) -> Result<Resolved> {
    let (head, fenced) = split_fence(target)?;
    let generation = match (fenced, generation) {
        (Some(a), Some(b)) if a != b => {
            return Err(usage(format!(
                "{target} conflicts with --generation {b}: name the generation once"
            )))
        }
        (a, b) => a.or(b),
    };
    if let Ok(step) = RunStepId::parse(head) {
        let generation = generation.ok_or_else(|| {
            usage(format!(
                "Name the checkpoint generation: lf run {step} --generation <N>"
            ))
        })?;
        return Ok(Resolved::Checkpoint {
            step,
            generation,
            work: None,
        });
    }
    match RunId::parse(head) {
        Ok(run) => resolve_scope(CheckpointScope::Run(&run), generation, head),
        Err(_) => resolve_scope(
            CheckpointScope::Work(&work_id(directory, head)?),
            generation,
            head,
        ),
    }
}

fn resolve_scope(
    scope: CheckpointScope<'_>,
    generation: Option<u64>,
    target: &str,
) -> Result<Resolved> {
    let store = local_store()?;
    if let CheckpointScope::Run(run) = scope {
        if let Some((attempt, parked)) = store.parked_attempt_for_run(run)? {
            if generation.is_none_or(|n| n == parked) {
                return Ok(Resolved::Standalone(attempt));
            }
        }
    }
    if let Some(generation) = generation {
        let mut lookup = store.checkpoint_step(scope, generation)?;
        let peer = if lookup == CheckpointLookup::NotFound {
            peer_for(scope)?
        } else {
            None
        };
        if let Some((machine, work)) = &peer {
            lookup = peer_checkpoint(scope, generation, machine, work, Read::read).with_context(
                || format!("Cannot verify checkpoint history for {target} on {machine}"),
            )?;
        }
        return match lookup {
            CheckpointLookup::Unique { step, work } => Ok(Resolved::Checkpoint {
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
                    "{target} has more than one checkpoint at generation {generation}. Inspect with `lf{origin} run show {run}`."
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
        };
    }
    let waiting = works()?
        .flat_map(|(_, execution)| execution.checkpoints)
        .filter(|checkpoint| match scope {
            CheckpointScope::Run(run) => checkpoint.run_id == *run,
            CheckpointScope::Work(work) => checkpoint.work_id.as_ref() == Some(work),
        })
        .filter(|checkpoint| checkpoint.answer.is_none())
        .collect();
    pick(waiting, target).map(|checkpoint| Resolved::Checkpoint {
        step: checkpoint.run_step_id,
        generation: checkpoint.generation,
        work: checkpoint.work_id,
    })
}

// A Machine reading can locate the Run, but only its full history can
// distinguish the waiting checkpoint from earlier ones with the same number.
fn peer_for(scope: CheckpointScope<'_>) -> Result<Option<(MachineId, WorkId)>> {
    match scope {
        CheckpointScope::Work(work) => Ok(super::work_route::route_to(work.as_str(), None)?
            .map(|route| (route.machine_id, work.clone()))),
        CheckpointScope::Run(run) => Ok(works()?
            .find(|(_, work)| {
                work.primary_run
                    .as_ref()
                    .is_some_and(|primary| primary.id == *run)
            })
            .map(|(machine, work)| (machine, work.work_id))),
    }
}

fn peer_checkpoint(
    scope: CheckpointScope<'_>,
    generation: u64,
    machine: &MachineId,
    work: &WorkId,
    mut read: impl FnMut(Read) -> Result<serde_json::Value>,
) -> Result<CheckpointLookup> {
    let mut matched = None;
    let mut multiple = false;
    let mut after = None;
    loop {
        let (ids, next) = match scope {
            CheckpointScope::Run(run) => (vec![run.clone()], None),
            CheckpointScope::Work(_) => {
                let page: RunList = serde_json::from_value(read(Read::RunList {
                    work_id: Some(work.clone()),
                    machine: Some(machine.clone()),
                    current: false,
                    after,
                    limit: 100,
                })?)?;
                (
                    page.entries.into_iter().map(|entry| entry.run_id).collect(),
                    page.next,
                )
            }
        };
        for id in ids {
            let run: Run = serde_json::from_value(read(Read::RunShow {
                work_id: Some(work.clone()),
                machine: Some(machine.clone()),
                run_id: id.clone(),
            })?)?;
            if run.status.id != id || run.work_id.as_ref() != Some(work) {
                bail!("Expected Run {id} of Work {work}");
            }
            if !run.is_primary {
                continue;
            }
            for step in run.steps {
                let Some(Stop::Checkpoint(stop)) = step.stop else {
                    continue;
                };
                if stop.generation != generation {
                    continue;
                }
                multiple |= matched.is_some();
                let waiting = step.state == RunStepState::Waiting;
                if matched.is_none() || waiting {
                    matched = Some((id.clone(), step.id, waiting));
                }
            }
        }
        after = next;
        if after.is_none() {
            break;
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

fn work_id(directory: &Path, address: &str) -> Result<WorkId> {
    if let Ok(id) = WorkId::parse(address) {
        return Ok(id);
    }
    let store = loopflow_execution::store::read_existing_registry()?.context("no saved Work")?;
    let work = super::work::select(&store.sqlite, directory, address, true)?
        .with_context(|| format!("{address:?} is not a Run, a step or a Work"))?;
    Ok(work.id)
}

/// The one waiting checkpoint to answer.
fn pick(mut waiting: Vec<Checkpoint>, target: &str) -> Result<Checkpoint> {
    match waiting.len() {
        0 => bail!("{target} has no waiting checkpoint"),
        1 => Ok(waiting.remove(0)),
        _ => Err(usage(format!(
            "{target} has {} waiting checkpoints; choose one:\n{}",
            waiting.len(),
            waiting
                .iter()
                .map(|checkpoint| format!("  {}", fence(checkpoint)))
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
    fn a_work_fence_includes_replaced_runs_and_a_run_fence_includes_closed_steps() {
        let _lock = loopflow_execution::journal::test_env_lock();
        let _env = crate::test_ambient::EnvGuard::clear(&["LF_HOME"]);
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("LF_HOME", home.path());
        let store = loopflow_execution::store::opening::open_ephemeral(
            &loopflow_execution::store::default_db_path(),
        )
        .unwrap();
        let repo = loopflow_storage::test_fixture::repository(&store, "/repo");
        let work = WorkId::new();
        let run = RunId::new();
        let step = RunStepId::new();
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch(&format!(
            "INSERT INTO tasks(id,repository_id,issue_identifier,issue_title,created_at,updated_at)
             VALUES('{work}','{repo}','T-1','Review',1,1);
             INSERT INTO runs(run_id,task_id,graph,step,updated_at,replaced_at)
             VALUES('old','{work}','{{}}','review',1,2),('{run}','{work}','{{}}','verify',2,NULL);
             INSERT INTO run_steps(run_id,ended_at,stop_kind,stop_generation,stop_payload)
             VALUES('old',2,'checkpoint',1,'{{}}');
             INSERT INTO run_steps(id,run_id,stop_kind,stop_generation,stop_payload)
             VALUES('{step}','{run}','checkpoint',1,'{{}}');"
        ))
            .unwrap();
        let rejected = |target: &str, generation| {
            let error = resolve(home.path(), target, generation)
                .unwrap_err()
                .to_string();
            assert!(error.contains(&format!("lf run show {run}")), "{error}");
            error
        };
        let command = format!("lf run {step} --generation 1");
        assert!(rejected(work.as_str(), Some(1)).contains(&command));
        assert!(rejected(&format!("{work}@1"), None).contains(&command));
        let address = format!("{run}@1");
        assert!(matches!(
            resolve(home.path(), &address, None).unwrap(),
            Resolved::Checkpoint { step: id, generation: 1, work: Some(owner) } if id == step && owner == work
        ));
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO run_steps(run_id,ended_at,stop_kind,stop_generation,stop_payload)
             VALUES(?1,2,'checkpoint',1,'{}')",
                [run.as_str()],
            )
            .unwrap();
        assert!(rejected(&address, None).contains(&command));
        assert!(rejected(run.as_str(), Some(1)).contains(&command));
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE run_steps SET ended_at=3 WHERE id=?1",
                [step.as_str()],
            )
            .unwrap();
        assert!(!rejected(&address, None).contains("--generation"));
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
                matches!(result.unwrap(), Resolved::Checkpoint { step: resolved, generation: 3, .. } if resolved == step)
            );
        }
    }
}
