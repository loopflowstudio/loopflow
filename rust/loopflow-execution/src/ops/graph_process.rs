//! One Graph attempt runs in this process and launches a child per step.

use anyhow::{Context, Result};
use loopflow_storage::graph_process::{GraphLaunch, RunOwner};

use crate::journal;

pub fn launch(
    name: &str,
    steps: &[crate::graph::ConcreteStep],
    repo: Option<String>,
    cwd: &std::path::Path,
) -> Result<GraphLaunch> {
    let (id, started) = journal::current_lf_process_id()
        .zip(journal::current_execution_start())
        .context("a Run requires a registered Process")?;
    journal::mark_run_owner(RunOwner::GraphRun);
    Ok(GraphLaunch {
        id,
        started,
        compiled: crate::graph::compiled::compile(name, steps),
        repo,
        cwd: Some(cwd.display().to_string()),
        held_terminal: crate::transport::held_in(),
    })
}

/// A step's agent sees which Graph started it: the Graph process's id. Steps of
/// one Graph can share notes under it. It configures nothing in lf.
pub const GRAPH_ID_ENV: &str = "LF_GRAPH_ID";

/// Whether this process is a Graph's step. A session a transport owner serves
/// starts without the Graph's environment; the step it serves is its parent.
pub fn in_graph() -> bool {
    if crate::journal::graph_step() {
        return true;
    }
    let processes: Vec<_> = [
        crate::journal::current_lf_process_id(),
        crate::journal::current_parent_lf_process_id(),
    ]
    .into_iter()
    .flatten()
    .collect();
    if processes.is_empty() {
        return false;
    }
    let step = || -> anyhow::Result<bool> {
        let store = crate::store::open_sqlite(&crate::store::database_path_from_env()?)?;
        for process in &processes {
            if store.graph_of_step(process)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    };
    step().unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read whether this process is a Graph step");
        false
    })
}

/// The Task ID of a server recovery launch, which cannot lift a pause.
pub const TASK_RECOVERY_RUN_ENV: &str = "LF_TASK_RECOVERY_RUN";
