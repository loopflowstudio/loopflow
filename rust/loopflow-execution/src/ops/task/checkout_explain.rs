//! Checkout intent reads preparation's validators, never its locks or effects.
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ops::context::ContextExplanation;
use crate::ops::run::WorkSelection;
use crate::store::SharedStore;

use super::TaskProcessOptions;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskCheckoutBehavior {
    Prepare,
    Reuse,
    Restore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCheckoutAction {
    pub behavior: TaskCheckoutBehavior,
    /// A local proposal for new Work, not an allocated or reserved path.
    pub path: String,
    pub branch: String,
    pub stack_on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCheckoutExplanation {
    pub resolution: ContextExplanation,
    pub action: Option<TaskCheckoutAction>,
    pub impediments: Vec<String>,
    pub unavailable: Vec<String>,
}

impl TaskCheckoutExplanation {
    pub fn unavailable(error: impl std::fmt::Display) -> Self {
        Self {
            resolution: ContextExplanation::unavailable(&error),
            action: None,
            impediments: Vec::new(),
            unavailable: vec![error.to_string()],
        }
    }

    pub fn render(&self) -> String {
        let mut lines = vec![self.resolution.render()];
        lines.push(match &self.action {
            Some(action) => format!(
                "Intended action: {} checkout {} on branch {}{}",
                match action.behavior {
                    TaskCheckoutBehavior::Prepare => "prepare proposed",
                    TaskCheckoutBehavior::Reuse => "reuse recorded",
                    TaskCheckoutBehavior::Restore => "restore recorded",
                },
                action.path,
                action.branch,
                action
                    .stack_on
                    .as_ref()
                    .map(|parent| format!("; stack on {parent}"))
                    .unwrap_or_default(),
            ),
            None => "Intended action: unavailable".into(),
        });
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
        lines.push("Observation only; no Git preparation, placement, claim or provider contact. Execution revalidates before effects.".into());
        lines.join("\n")
    }
}

pub async fn explain_task_checkout(
    store: &SharedStore,
    cwd: &Path,
    selection: WorkSelection<'_>,
    options: &TaskProcessOptions,
) -> TaskCheckoutExplanation {
    let mut report = TaskCheckoutExplanation {
        resolution: crate::ops::context::explain_context(store, cwd, selection, None).await,
        action: None,
        impediments: Vec::new(),
        unavailable: Vec::new(),
    };
    if let Err(error) = read_checkout(store, options, &mut report).await {
        report.unavailable.push(error.to_string());
    }
    report
}

async fn read_checkout(
    store: &SharedStore,
    options: &TaskProcessOptions,
    report: &mut TaskCheckoutExplanation,
) -> anyhow::Result<()> {
    let Some(task) =
        super::explain::read_local_task(store, &mut report.resolution, &mut report.impediments)
            .await?
    else {
        return Ok(());
    };
    // Preparation has different rules from Graph launch: a missing checkout is
    // precisely what checkout restores, not a reason to refuse this command.
    let status = super::task_work_status(store, &task).await?;
    if let Err(error) = super::validate_preparation_status(&task, status) {
        report.impediments.push(error.to_string());
        return Ok(());
    }
    if let Err(error) = store.sqlite.validate_task_planning(&task) {
        match error {
            crate::store::StoreError::InvalidAuthority(_)
            | crate::store::StoreError::EarlierPlan { .. } => {
                report.impediments.push(error.to_string())
            }
            _ => return Err(error.into()),
        }
        return Ok(());
    }
    for result in [
        options.validate_directive(Some(&task)),
        options.validate_workspace_name(&task),
    ] {
        if let Err(error) = result {
            report.impediments.push(error.to_string());
        }
    }
    if !report.impediments.is_empty() {
        return Ok(());
    }
    let repo = crate::git::worktrees::main_repo_root(&super::repository_for_task(store, &task)?)?;
    report.unavailable.push("Checkout leases, placement admission and concurrent changes are rechecked only during execution; this reading reserves nothing".into());
    if let Some(worktree) = &task.worktree {
        let present = worktree.join(".git").try_exists()?;
        report.action = Some(TaskCheckoutAction {
            behavior: if present {
                TaskCheckoutBehavior::Reuse
            } else {
                TaskCheckoutBehavior::Restore
            },
            path: worktree.display().to_string(),
            branch: task.branch.clone(),
            stack_on: options.stack_on.clone(),
        });
        if !present {
            match crate::ops::workspace::validate_checkout_restoration(
                &repo,
                worktree,
                &task.branch,
            ) {
                Ok(()) => {}
                Err(super::OpsError::Message(reason)) => report.impediments.push(reason),
                Err(error) => return Err(error.into()),
            }
            if !crate::git::worktrees::branch_exists(&repo, &task.branch)? {
                report.unavailable.push("Recorded branch is absent locally; restoration must fetch before deciding whether its history can be recovered. No fetch was performed".into());
            }
        }
        report
            .unavailable
            .push("Checkout finalization has yet to run. It may record CheckoutReady.".into());
        if let Some(parent) = options.stack_on.as_deref() {
            match super::select_stack_parent(store, &task, parent).await {
                Ok(parent) => {
                    report.unavailable.push("Stack mutation validation runs under the execution lock; no dependency was changed".into());
                    push_stack_effects(&repo, &parent, report);
                }
                Err(error) => report.impediments.push(error.to_string()),
            }
        }
    } else {
        let branch = options.checkout_branch(&repo, &store.sqlite, &task, None)?;
        let (plan, _) = match super::plan_task_placement(
            &store.sqlite,
            &repo,
            &task,
            branch.as_deref(),
            options,
        ) {
            Ok(plan) => plan,
            Err(super::OpsError::Message(reason)) => {
                report.impediments.push(reason);
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        report.action = Some(TaskCheckoutAction {
            behavior: TaskCheckoutBehavior::Prepare,
            path: plan.worktree_path.display().to_string(),
            branch: plan.branch,
            stack_on: options.stack_on.clone(),
        });
        if let Some(parent) = options.stack_on.as_deref() {
            match super::select_stack_parent(store, &task, parent).await {
                Ok(parent) => push_stack_effects(&repo, &parent, report),
                Err(error) => report.impediments.push(error.to_string()),
            }
        }
        report.unavailable.push("Proposed path and branch use local Git facts only; fetched refs, base commit and provider PR evidence are unavailable. No checkout or PR was allocated".into());
    }
    Ok(())
}

/// What stacking would change outside this Task, read from refs already fetched.
fn push_stack_effects(
    repo: &Path,
    parent: &super::StackParent,
    report: &mut TaskCheckoutExplanation,
) {
    if parent.pr.as_ref().is_some_and(super::TaskPr::is_settled) {
        return;
    }
    match super::stack_parent_branch(repo, parent) {
        Ok(state) => {
            if state == super::StackParentBranch::Behind && parent.has_open_pr() {
                report.unavailable.push(format!(
                    "Not run: stacking reads {}'s PR from GitHub before restoring its missing branch; a merged PR refuses, a closed PR uses a new unpublished record",
                    parent.task.identifier
                ));
            }
            let head = crate::git::rev_parse(repo, &format!("refs/heads/{}", parent.branch()));
            if let (super::StackParentBranch::Behind, Ok(head)) = (&state, head) {
                if let Some(request) = super::stale_merge_request(parent.pr.as_ref(), &head) {
                    report.unavailable.push(format!(
                        "Not run: stacking {} before pushing",
                        request.note(parent, "turns off", "withdraws")
                    ));
                }
            }
            report.unavailable.extend(
                state
                    .note(parent, "stacking pushes")
                    .map(|note| format!("Not run (based on already-fetched refs): {note}")),
            );
        }
        Err(error) => report.impediments.push(error.to_string()),
    }
    if parent.pr.is_none() {
        report.unavailable.push(format!(
            "Not run: stacking records an unpublished PR for {}",
            parent.task.identifier
        ));
    }
}
