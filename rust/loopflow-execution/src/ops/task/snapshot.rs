//! Task status and prompt context.

use super::{
    block_on_task, completion_pending, completion_refusal, repository_for_task, resolve_task_agent,
    task_configuration_refusal, task_error, task_event_process_refusal, task_store,
    task_worktree_blocker, TaskSnapshot,
};
use crate::ops::error::OpsResult;
use crate::ops::task_actions::{
    derive_task_actions, paused_task_reason, TaskActionEvidence, TaskActionModel,
};
use crate::ops::workspace::files::CheckoutComparison;
use crate::store::SharedStore;
use loopflow_model::durable::MachineId;
use loopflow_storage::work::task::{PrPhase, Task, TaskPr};

pub fn task_snapshot(task: &Task, merges: fn(&[String]) -> bool) -> OpsResult<TaskSnapshot> {
    block_on_task(async {
        let store = task_store().await?;
        read_task_snapshot(&store, task.clone(), merges).await
    })
}

pub(super) async fn read_task_snapshot(
    store: &SharedStore,
    mut task: Task,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskSnapshot> {
    let (local, ownership) = store
        .sqlite
        .saved_task_ownership(&task.id)
        .map_err(task_error)?;
    if ownership.owner_elsewhere(&local).is_some() {
        task.worktree = None;
    }
    snapshot_here(store, task, local, merges).await
}

pub(super) async fn snapshot_here(
    store: &SharedStore,
    task: Task,
    local: MachineId,
    merges: fn(&[String]) -> bool,
) -> OpsResult<TaskSnapshot> {
    let work = store.sqlite.work_by_id(&task.id).map_err(task_error)?;
    let wave = match work.and_then(|work| work.area_id) {
        Some(area) => store.sqlite.work_by_id(&area).map_err(task_error)?,
        None => None,
    };
    let repo = repository_for_task(store, &task)?;
    let links = store.sqlite.work_links(&task.id).map_err(task_error)?;
    let project = links
        .iter()
        .find(|link| link.domain == "tracker" && link.kind == "project");
    let latest_event = store
        .latest_task_event(&task.id)
        .await
        .map_err(|error| task_error(format!("failed to read latest task event: {error}")))?;
    let pr = store.active_task_pr(&task.id).await.map_err(task_error)?;
    let active = pr.as_ref().filter(|pr| pr.is_active());
    let status = store.task_state(&task.id).await.map_err(task_error)?;
    let held = store.sqlite.is_task_held(&task.id).map_err(task_error)?;
    let latest_graph = store
        .sqlite
        .latest_task_graph(&task.id)
        .map_err(task_error)?;
    let mut execution = crate::ops::task_execution::task_execution(
        &store.sqlite,
        &task,
        held,
        latest_graph.as_ref(),
    )
    .map_err(task_error)?;
    let work_set =
        crate::store::task_work::task_work(&store.sqlite, &task.id, merges).map_err(task_error)?;
    let auto = store.sqlite.task_auto(&task.id).map_err(task_error)?;
    let mut breakpoint_evidence = None;
    if let Some(graph) = work_set.graph.as_ref() {
        match &graph.position {
            crate::task_graph::TaskGraphPosition::Breakpoint { step, blocker, .. } => {
                let blocked = blocker.is_some();
                let evidence = crate::ops::task_actions::BreakpointActionEvidence {
                    blocked,
                    sentence: graph.sentence.as_str(),
                };
                if evidence.owns_execution(execution.state) {
                    // A run that parked ended its carrier; the Graph itself goes on.
                    execution.reason = if blocked || held {
                        graph.sentence.clone()
                    } else {
                        format!(
                            "Graph {} stopped at breakpoint {step}; `lf run {}` continues it",
                            graph.name, task.identifier
                        )
                    };
                    if !held {
                        breakpoint_evidence = Some(evidence);
                    }
                }
            }
            _ if execution.state == crate::ops::task_execution::TaskExecutionState::Idle => {
                if let Some((step, off)) = graph.landing_stop(auto.as_ref()) {
                    if held {
                        execution.reason = format!("Waiting at {step} while the Task is paused");
                    } else {
                        execution.state = crate::ops::task_execution::TaskExecutionState::Waiting;
                        let captured =
                            crate::store::task_work::task_graph_row(&store.sqlite, &task.id)
                                .map_err(task_error)?;
                        let review = captured.as_ref().and_then(|row| {
                            crate::task_graph::review_before_landing(&row.graph.steps, step)
                        });
                        execution.reason = crate::ops::task::auto::landing_wait(
                            step,
                            off,
                            &task.identifier,
                            review,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    let parent_pr = match task.parent_pr_id.as_ref() {
        Some(parent_id) => store
            .get_task_pr(parent_id)
            .await
            .map_err(|error| task_error(format!("failed to read parent PR: {error}")))?,
        None => None,
    };
    let stack_parent = match parent_pr.as_ref() {
        Some(parent) => store
            .get_task(&parent.task_id)
            .await
            .map_err(task_error)?
            .map(|parent_task| super::TaskStackParent {
                identifier: parent_task.identifier,
                branch: parent.branch.clone(),
                pr_number: parent.github().map(|github| u64::from(github.number)),
            }),
        None => None,
    };
    let actions = if store.sqlite.task_deleted(&task).map_err(task_error)? {
        TaskActionModel {
            recommended: Some(crate::ops::task_actions::TaskAction::NoAction),
            reason: "Task was deleted; retained history is read-only".into(),
        }
    } else {
        let predecessor_phase = parent_pr.as_ref().map(TaskPr::phase);
        let completion_refusal = completion_refusal(pr.as_ref(), &task.identifier);
        let worktree_blocker = task_worktree_blocker(store, &task).await?;
        let run_refusal = worktree_blocker
            .as_ref()
            .map(|blocker| blocker.reason.clone());
        let launch_refusal = if worktree_blocker.is_some() {
            None
        } else {
            task_configuration_refusal(&task, &repo)
                .or_else(|| task_event_process_refusal(latest_event.as_ref()).map(str::to_string))
        };
        let at_end = work_set.graph.as_ref().is_some_and(|graph| {
            matches!(
                &graph.position,
                crate::task_graph::TaskGraphPosition::At { step } if step == crate::task_graph::END
            )
        });
        let hold_reason = held.then(|| paused_task_reason(&task.identifier, at_end));
        let action_evidence = TaskActionEvidence {
            status,
            hold_reason: hold_reason.as_deref(),
            execution: Some(&execution),
            latest_pr_phase: pr.as_ref().map(TaskPr::phase),
            latest_pr_merge_request: pr.as_ref().and_then(TaskPr::merge_request),
            latest_pr_presentation_current: pr
                .as_ref()
                .filter(|pr| pr.phase() == PrPhase::Open)
                .map(|pr| pr.presentation().is_some()),
            at_end,
            breakpoint: breakpoint_evidence,
            open_children: store
                .sqlite
                .open_task_child_count(&task.id)
                .map_err(task_error)?,
            completion_refusal: completion_refusal.as_deref(),
            run_refusal: run_refusal.as_deref(),
            ci: active.and_then(|pr| pr.fresh_ci()),
            predecessor_phase,
            launch_refusal: launch_refusal.as_deref(),
        };
        derive_task_actions(&action_evidence)
    };
    let agent = resolve_task_agent(
        task.worktree.as_deref().unwrap_or(&repo),
        &repo,
        Some(task.id.as_str()),
    );
    let provider = agent.ok().map(|agent| agent.harness.as_str().to_owned());
    let machine_id = task.worktree.is_some().then_some(local);
    let worktree = task.worktree.as_ref().map(|path| {
        crate::git::worktree_root(path)
            .ok()
            .and_then(|root| root.canonicalize().ok())
            .unwrap_or_else(|| path.clone())
    });
    let completion_pending = completion_pending(store, &task)?;
    let starter = |session: Option<&loopflow_model::id::LfSessionId>| {
        super::auto::starter(&store.sqlite, &repo, session).map_err(task_error)
    };
    let started_by = latest_graph
        .as_ref()
        .map(|graph| starter(graph.caller_session.as_ref()))
        .transpose()?;
    Ok(TaskSnapshot {
        machine_id,
        issue_id: task.tracker_id.as_ref().map(|id| id.as_str().to_string()),
        issue_identifier: task.identifier,
        task_id: task.id,
        external_project_id: project.map(|link| link.external_id.clone()),
        project: project.and_then(|link| link.identifier.clone()),
        tracker_synced_at: task.tracker_synced_at,
        tracker_writeback: task.tracker_writeback,
        wave: wave.map(|area| area.identifier),
        repository_id: task.repository_id.to_string(),
        status,
        completion_pending,
        execution,
        work: work_set,
        worktree: worktree.map(|path| path.display().to_string()),
        workspace_slug: task.workspace_slug,
        branch: task.worktree.as_ref().map(|_| task.branch.clone()),
        base_commit: task.worktree.as_ref().map(|_| task.base_commit.clone()),
        provider,
        pr,
        latest_event,
        created_at: task.created_at,
        updated_at: task.updated_at,
        observation: task.observation,
        actions,
        started_by,
        auto,
        stack_parent,
    })
}

pub fn task_workspace_context(task: &Task) -> OpsResult<String> {
    if !task.worktree.as_ref().is_some_and(|path| path.is_dir()) {
        return Ok("This Task has no checkout here: none was made, or it was retired when the Task closed. Read its changes from its pull request and Git history.".into());
    }
    if !crate::git::commit_exists(task.worktree()?, &task.base_commit)? {
        return Ok(format!(
            "The recorded Task comparison base {} is unavailable in {}. The saved checkout and its edits remain the working copy. Inspect Git history and the actual files, recover the comparison base through managed sync, and do not treat the missing diff as an empty change.",
            task.base_commit,
            task.worktree()?.display()
        ));
    }
    let comparison = CheckoutComparison {
        worktree: task.worktree()?,
        base_commit: &task.base_commit,
        head_commit: None,
    };
    let changes = comparison.changes()?;
    let diff = comparison.diff(None)?;
    // This inventory locates changes; it is not a content receipt. Avoid reading
    // and hashing every file again, especially when the patch is too large.
    let files = changes
        .files
        .iter()
        .map(|file| {
            let states = [
                (file.committed, "committed"),
                (file.staged, "staged"),
                (file.unstaged, "unstaged"),
                (file.untracked, "untracked"),
            ]
            .into_iter()
            .filter_map(|(present, state)| present.then_some(state))
            .collect::<Vec<_>>()
            .join(", ");
            let path = serde_json::to_string(&file.path).expect("a file path is a JSON string");
            format!("{path}: {states}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let include_patch = !diff.binary
        && !diff.truncated
        && crate::prompt::count_tokens(&diff.patch) < crate::prompt::change::PATCH_INLINE_TOKENS;
    let patch = if include_patch {
        diff.patch.as_str()
    } else {
        "Patch omitted from prompt because it is binary, truncated, or exceeds 15,000 tokens. Read the named worktree paths for exact bytes."
    };
    Ok(format!(
        "<lf:task-workspace>\nCheckout base: {}\nCurrent HEAD: {}\nChanges across the checkout base, index, worktree, and untracked files:\n{files}\n\nPatch (included={include_patch}, binary={}, truncated={}):\n{patch}\n</lf:task-workspace>",
        changes.base_commit, changes.head_commit, diff.binary, diff.truncated
    ))
}
