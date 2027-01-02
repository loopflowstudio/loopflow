//! Invocation readings share the Task run's choice and launch admission, never preparation.
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ops::context::{ContextExplanation, ContextFact};
use crate::ops::run::WorkSelection;
use crate::store::SharedStore;

use super::{definitions::DefinitionRoot, select_task_run, SelectedGraph, TaskProcessOptions};
use crate::ops::workspace;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskRunAction {
    /// Run `graph` from the step `from` until the breakpoint
    /// `stops_at`, or to the end when `None`.
    Run {
        graph: String,
        take_up: bool,
        from: String,
        stops_at: Option<String>,
    },
    /// Nothing remains: the Task reaches `end`, requesting completion.
    End { graph: String, take_up: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRunExplanation {
    pub resolution: ContextExplanation,
    pub action: Option<TaskRunAction>,
    pub impediments: Vec<String>,
    /// Evidence not read or not available; an empty impediment list is not admission.
    pub unavailable: Vec<String>,
}

impl TaskRunExplanation {
    pub fn render(&self) -> String {
        let take = |graph: &str, take_up: bool| {
            format!("{}graph {graph}", if take_up { "take up " } else { "" })
        };
        let action = match &self.action {
            Some(TaskRunAction::Run {
                graph,
                take_up,
                from,
                stops_at,
            }) => format!(
                "{}: run from {from} {}",
                take(graph, *take_up),
                match stops_at {
                    Some(step) => format!("until {step}"),
                    None => "to the end".into(),
                }
            ),
            Some(TaskRunAction::End { graph, take_up }) => {
                format!("{}: nothing remains; reach end", take(graph, *take_up))
            }
            None => "unavailable".into(),
        };
        let mut lines = vec![
            self.resolution.render(),
            format!("Intended action: {action}"),
        ];
        lines.extend(
            self.impediments
                .iter()
                .map(|reason| format!("Impediment: {reason}")),
        );
        lines.extend(
            self.unavailable
                .iter()
                .map(|reason| format!("Unavailable: {reason}")),
        );
        lines.push(
            "Observation only; launch re-reads admission and prepares Work. Nothing was executed."
                .into(),
        );
        lines.join("\n")
    }
}

pub async fn explain_task_run(
    store: &SharedStore,
    cwd: &Path,
    selection: WorkSelection<'_>,
    options: &TaskProcessOptions,
    mode: super::TaskRunMode,
    merges: fn(&[String]) -> bool,
) -> TaskRunExplanation {
    let resolution = crate::ops::context::explain_context(store, cwd, selection, None).await;
    let mut report = TaskRunExplanation {
        resolution,
        action: None,
        impediments: Vec::new(),
        unavailable: Vec::new(),
    };
    if let Err(error) = read_task_run(store, options, mode, &mut report, merges).await {
        report.unavailable.push(error.to_string());
    }
    report
}

async fn read_task_run(
    store: &SharedStore,
    options: &TaskProcessOptions,
    mode: super::TaskRunMode,
    report: &mut TaskRunExplanation,
    merges: fn(&[String]) -> bool,
) -> anyhow::Result<()> {
    let Some(task) =
        read_local_task(store, &mut report.resolution, &mut report.impediments).await?
    else {
        return Ok(());
    };
    // The launch owner's read-only check includes planning validity, current
    // project, completion and cancellation, rather than a status approximation.
    if let Err(error) = store.sqlite.require_task_run(&task.id) {
        match error {
            crate::store::StoreError::EarlierPlan { .. } => {
                report.impediments.push(error.to_string());
                return Ok(());
            }
            crate::store::StoreError::InvalidAuthority(_) => {
                report.impediments.push(error.to_string())
            }
            _ => report.unavailable.push(error.to_string()),
        }
    }
    if let Some(blocker) = super::task_worktree_blocker(store, &task).await? {
        report.impediments.push(blocker.reason);
    }
    for result in [
        options.validate_directive(Some(&task)),
        options.validate_workspace_name(&task),
    ] {
        if let Err(error) = result {
            report.impediments.push(error.to_string());
        }
    }
    if options.stack_on.is_some() {
        report
            .unavailable
            .push("Stack placement requires preparation; it has not been performed".into());
        if task.worktree.is_none() {
            return Ok(());
        }
    }
    let repo = super::repository_for_task(store, &task)?;
    let placement = if task.worktree.is_none() {
        report.unavailable.push(
            "Future checkout is previewed from the last fetch; launch may fetch newer definitions"
                .into(),
        );
        let branch = options.checkout_branch(&repo, &store.sqlite, &task, None)?;
        let (plan, slug) = workspace::plan_task_placement(
            &store.sqlite,
            &repo,
            &task,
            branch.as_deref(),
            options,
        )?;
        Some(workspace::prepare_placement(
            &repo, plan, slug, None, false, false,
        )?)
    } else {
        None
    };
    let commit = workspace::checkout_commit(store, &repo, &task, placement.as_ref(), false).await?;
    let definitions =
        || DefinitionRoot::for_task(&repo, &task, placement.as_ref(), commit.as_deref());
    let choice = match select_task_run(store, &task, definitions, options, merges) {
        Ok(choice) => choice,
        Err(error) => {
            report.impediments.push(error.to_string());
            return Ok(());
        }
    };
    let (graph, take_up) = match &choice.graph {
        SelectedGraph::TakeUp(graph, _) => (graph, true),
        SelectedGraph::Continue(row) => (&row.graph, false),
    };
    let name = graph.name.clone();
    report.action = Some(match choice.start {
        None => {
            report.unavailable.push("Arrival requests planning completion; PR gates and eligible checkout cleanup are evaluated during settlement, not by this preview".into());
            TaskRunAction::End {
                graph: name,
                take_up,
            }
        }
        Some(start) => TaskRunAction::Run {
            from: graph.step_name(&start.place),
            stops_at: mode.next_stop(graph, &start.place).map(str::to_owned),
            graph: name,
            take_up,
        },
    });
    report
        .unavailable
        .push("Provider/account checks and post-preparation admission have not run".into());
    Ok(())
}

// A Task's Graph position stays on the execution Machine, never in portable planning.
pub(super) async fn read_local_task(
    store: &SharedStore,
    resolution: &mut ContextExplanation,
    impediments: &mut Vec<String>,
) -> anyhow::Result<Option<loopflow_storage::work::task::Task>> {
    let id = match &resolution.task {
        ContextFact::Bound { value, .. } => loopflow_model::id::WorkId::parse(value)?,
        ContextFact::Unbound => {
            anyhow::bail!("No Task selected; name a Task or run from its checkout")
        }
        ContextFact::Unavailable { reason } => anyhow::bail!("{reason}"),
    };
    let task = store
        .get_task(&id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Task {id} is missing"))?;
    match crate::store::ownership::check_execution_ownership(&store.sqlite, &id) {
        Ok(_) => {}
        Err(error @ crate::store::StoreError::TaskHeld { .. }) => {
            impediments.push(error.to_string());
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    }
    let route = crate::ops::task_location::explain(&store.sqlite, &id, resolution)?;
    let local_machine = store.local_machine().await?.id;
    if route.machine_id != local_machine {
        anyhow::bail!(
            "Execution state belongs to Machine {}; no remote preparation was performed",
            route.machine_id
        );
    }
    Ok(Some(task))
}

#[cfg(test)]
mod tests;
