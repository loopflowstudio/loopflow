//! Naming a Run: `RUN_ID`, and the `RUN_ID@N` fence that names one of its
//! checkpoints, resolved on this Machine first and then on the others.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use loopflow_model::contract::{
    Checkpoint, MachineReading, MachineReadingValue, MachineState, WorkExecution,
};
use loopflow_model::id::{LfProcessId, RunId, RunStepId, WorkId};

use super::read::Read;

/// What `lf run answer` addresses.
#[derive(Debug)]
pub enum Resolved {
    /// One checkpoint of a primary Run, on this Machine or another.
    Checkpoint {
        step: RunStepId,
        generation: u64,
        work: Option<WorkId>,
        /// What the checkpoint asked and offered, when it still waits.
        waiting: Option<Box<Checkpoint>>,
    },
    /// A standalone Run parked at its checkpoint, on this Machine.
    Standalone(LfProcessId),
}

/// Every Machine's reading of its Work, newest evidence first: live where
/// reachable, otherwise what was last cached.
fn works() -> Result<Vec<WorkExecution>> {
    let readings: Vec<MachineReading<MachineState>> =
        serde_json::from_value(Read::MachinesState { status: None }.read()?)?;
    Ok(readings
        .into_iter()
        .filter_map(|machine| match machine.reading {
            MachineReadingValue::Live { value } | MachineReadingValue::Cached { value, .. } => {
                Some(value.works)
            }
            _ => None,
        })
        .flatten()
        .collect())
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
        .into_iter()
        .find(|work| work.primary_run.as_ref().is_some_and(|run| run.id == id))
        .map(|work| work.work_id.to_string())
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
        .into_iter()
        .find(|execution| execution.work_id.to_string() == work)
        .and_then(|execution| execution.primary_run)
        .map(|run| run.id))
}

/// The parked standalone attempt `lf run answer` continues, and the loop
/// decision the answer picks. `None` when `args` names a primary Run's stop.
pub fn standalone_attempt(
    args: &crate::lf::CheckpointAnswerArgs,
) -> Result<
    Option<(
        LfProcessId,
        Option<loopflow_execution::graph::transitions::GraphDecision>,
    )>,
> {
    use clap::ValueEnum;
    let (head, fenced) = split_fence(&args.target)?;
    let Ok(run) = RunId::parse(head) else {
        return Ok(None);
    };
    let store = local_store()?;
    let Some((attempt, generation, continued_by)) = store.latest_standalone_park(&run)? else {
        return Ok(None);
    };
    let asked = fenced.or(args.generation);
    if let Some(asked) = asked {
        if asked != generation {
            bail!(
                "Run {run} is at stop {generation}, not {asked}: it was already answered or has moved on"
            );
        }
    }
    if let Some(next) = continued_by {
        bail!("Graph run {attempt} has already been continued by {next}");
    }
    if asked.is_none() {
        confirm_standalone(&run, generation, args.value.as_deref())?;
    }
    let decision = match args.value.as_deref() {
        None | Some("continue") => None,
        Some(value) => Some(
            loopflow_execution::graph::transitions::GraphDecision::from_str(value, true).map_err(
                |_| {
                    usage(format!(
                        "{value:?} is not continue, advance, iterate or blocked"
                    ))
                },
            )?,
        ),
    };
    Ok(Some((attempt, decision)))
}

/// A parked standalone Run answered without its fence: only a person at a
/// terminal who confirms the exact stop may answer it.
fn confirm_standalone(run: &RunId, generation: u64, value: Option<&str>) -> Result<()> {
    let value = value.unwrap_or("continue");
    if !interactive() {
        return Err(usage(format!(
            "Run {run} waits at stop {generation}: name it so the answer lands on this stop\n  lf answer {run}@{generation} {value}"
        )));
    }
    let mut err = std::io::stderr().lock();
    write!(
        err,
        "Run {run} waits at stop {generation}. Answer {value:?}? [y/N] "
    )?;
    err.flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    if !matches!(line.trim(), "y" | "Y" | "yes") {
        bail!("not answered");
    }
    Ok(())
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
    let value = checkpoint
        .options
        .first()
        .map_or("continue", |option| option.value.as_str());
    format!(
        "lf answer {}@{} {value}",
        checkpoint.run_id, checkpoint.generation
    )
}

/// Resolve `target` (`RUN_ID`, `RUN_ID@N`, a legacy step id, or a Work) and
/// `--generation` to the one stop being answered. Off a terminal an answer must
/// name its generation: the latest stop is never assumed.
pub fn resolve(
    directory: &Path,
    target: &str,
    generation: Option<u64>,
    prompt: bool,
) -> Result<Resolved> {
    let (head, fenced) = split_fence(target)?;
    let generation = match (fenced, generation) {
        (Some(a), Some(b)) if a != b => {
            return Err(usage(format!(
                "{target} conflicts with --generation {b}: name the generation once"
            )))
        }
        (a, b) => a.or(b),
    };
    if let (Ok(step), Some(generation)) = (RunStepId::parse(head), generation) {
        return Ok(Resolved::Checkpoint {
            step,
            generation,
            work: None,
            waiting: None,
        });
    }
    if let Ok(run) = RunId::parse(head) {
        return of_run(&run, generation, prompt);
    }
    let work = work_id(directory, head)?;
    let waiting: Vec<Checkpoint> = works()?
        .into_iter()
        .filter(|execution| execution.work_id == work)
        .flat_map(|execution| execution.checkpoints)
        .filter(|checkpoint| checkpoint.answer.is_none())
        .collect();
    pick(waiting, generation, prompt, head).map(|checkpoint| Resolved::Checkpoint {
        step: checkpoint.run_step_id.clone(),
        generation: checkpoint.generation,
        work: Some(work),
        waiting: Some(Box::new(checkpoint)),
    })
}

fn of_run(run: &RunId, generation: Option<u64>, prompt: bool) -> Result<Resolved> {
    let store = local_store()?;
    if let Some(generation) = generation {
        if let Some(step) = store.run_checkpoint_step(run, generation)? {
            let work = loopflow_execution::ops::run::status_for_selector(run.as_str())?.work_id;
            return Ok(Resolved::Checkpoint {
                step,
                generation,
                work,
                waiting: None,
            });
        }
        if let Some((attempt, parked)) = store.parked_attempt_for_run(run)? {
            if parked == generation {
                return Ok(Resolved::Standalone(attempt));
            }
        }
    } else if let Some((attempt, parked)) = store.parked_attempt_for_run(run)? {
        confirm_standalone(run, parked, None)?;
        return Ok(Resolved::Standalone(attempt));
    }
    let waiting: Vec<Checkpoint> = works()?
        .into_iter()
        .flat_map(|execution| execution.checkpoints)
        .filter(|checkpoint| {
            checkpoint.run_id == *run
                && match generation {
                    Some(n) => checkpoint.generation == n,
                    None => checkpoint.answer.is_none(),
                }
        })
        .collect();
    pick(waiting, generation, prompt, run.as_str()).map(|checkpoint| Resolved::Checkpoint {
        step: checkpoint.run_step_id.clone(),
        generation: checkpoint.generation,
        work: checkpoint.work_id.clone(),
        waiting: Some(Box::new(checkpoint)),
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

/// The one checkpoint to answer. Without a generation it is answered only
/// when a person at a terminal confirms the exact stop, so a script cannot
/// answer one that arrived after it looked.
fn pick(
    mut waiting: Vec<Checkpoint>,
    generation: Option<u64>,
    prompt: bool,
    target: &str,
) -> Result<Checkpoint> {
    if let Some(generation) = generation {
        waiting.retain(|checkpoint| checkpoint.generation == generation);
    }
    match waiting.len() {
        0 => bail!(
            "{target} has no waiting checkpoint{}",
            match generation {
                Some(n) => format!(" at generation {n}"),
                None => String::new(),
            }
        ),
        1 => {
            let checkpoint = waiting.remove(0);
            if generation.is_none() && !prompt {
                return Err(usage(format!(
                    "{target} waits at generation {}: name it so the answer lands on this stop\n  {}",
                    checkpoint.generation,
                    fence(&checkpoint)
                )));
            }
            Ok(checkpoint)
        }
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

/// Whether a person is at this terminal to confirm.
pub fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Show the exact stop and ask once. `Ok(None)` is a refusal.
pub fn confirm(checkpoint: &Checkpoint, value: Option<String>) -> Result<Option<String>> {
    let mut err = std::io::stderr().lock();
    writeln!(err, "Run {}", checkpoint.run_id)?;
    writeln!(
        err,
        "Checkpoint {}: {}",
        checkpoint.generation, checkpoint.question
    )?;
    let mut input = std::io::stdin().lock();
    let mut line = String::new();
    let value = match value {
        Some(value) => value,
        None => {
            let options = checkpoint
                .options
                .iter()
                .map(|option| option.value.as_str())
                .collect::<Vec<_>>();
            write!(err, "Answer ({}): ", options.join(", "))?;
            err.flush()?;
            input.read_line(&mut line)?;
            let value = line.trim().to_owned();
            if value.is_empty() {
                return Ok(None);
            }
            line.clear();
            value
        }
    };
    write!(err, "Answer {value:?}? [y/N] ")?;
    err.flush()?;
    input.read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes").then_some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint(generation: u64) -> Checkpoint {
        serde_json::from_value(serde_json::json!({
            "stop_id": "stop_1",
            "run_step_id": "step_1",
            "run_id": "run_1",
            "work_id": null,
            "generation": generation,
            "question": "Ship it?",
            "options": [{"value": "continue", "label": "Continue"}],
            "page_path": null,
            "answer": null,
            "addressee": {"kind": "person"},
        }))
        .expect("checkpoint fixture")
    }

    #[test]
    fn an_unfenced_answer_off_a_terminal_is_refused_with_the_fence_to_use() {
        let error = pick(vec![checkpoint(3)], None, false, "run_1").unwrap_err();
        let clap = error.downcast_ref::<clap::Error>().expect("usage error");
        assert_eq!(clap.exit_code(), 2);
        assert!(error.to_string().contains("lf answer run_1@3 continue"));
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
    fn a_fenced_answer_lands_only_on_that_generation() {
        assert_eq!(
            pick(vec![checkpoint(3)], Some(3), false, "run_1")
                .unwrap()
                .generation,
            3
        );
        let error = pick(vec![checkpoint(3)], Some(2), false, "run_1").unwrap_err();
        assert!(error.to_string().contains("no waiting checkpoint"));
    }
}
