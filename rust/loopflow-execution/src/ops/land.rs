use std::path::Path;

use loopflow_storage::pr_landing::PrLandingId;
use loopflow_storage::work::task::PrMergeMode;

use super::{task::delivery as task_delivery, workspace::WorkspaceDelivery};
use crate::git::{get_default_branch, git_stdout, is_clean};
use crate::ops::commit::{commit_workflow, CommitOptions};
use crate::ops::error::{OpsError, OpsResult};
use crate::ops::pr::{
    generate_pr_copy, mark_ready, normalize_task_pr_copy, update_pr_copy, PrCopy, PrInfo,
    TaskPrCopyLifecycle,
};
use crate::ops::progress::Progress;
use crate::ops::sync_execution::Integration;
use crate::ops::util::command_exists;

#[derive(Debug, Clone)]
pub struct LandOptions {
    pub strict: bool,
    pub commit_message: Option<String>,
    pub pr_title: Option<String>,
    pub pr_body: Option<String>,
    pub agent: Option<String>,
}

/// Prepare one PR: commit, merge main when GitHub needs it, push, mark ready,
/// and record the merge mode. `arm` requests auto-merge;
/// `submit` leaves the PR for manual merge. Neither rotates the worktree.
/// The guard keeps a second local arm out until the caller records its receipt.
pub(super) fn prepare_pr(
    repo_root: &Path,
    options: &LandOptions,
    mode: PrMergeMode,
    integration: Integration,
    delivery: &WorkspaceDelivery,
    repair_of: Option<&PrLandingId>,
    progress: &impl Progress,
) -> OpsResult<(PrInfo, task_delivery::TaskPrMutationGuard)> {
    task_delivery::refresh_task_pr_for_publication_for(repo_root, &delivery.task)?;
    // Establish the Task's commit range before delivery availability checks.
    task_delivery::refresh_task_pr_base_for(repo_root, &delivery.task)?;
    if !crate::git::has_origin(repo_root)? {
        return Err(OpsError::Message(
            "hosted delivery requires an origin remote".to_string(),
        ));
    }
    crate::ops::pr::reject_control_plane_pr(repo_root)?;
    crate::ops::sync::restart_landed_branch(repo_root)?;
    if !command_exists("gh") {
        return Err(OpsError::Message("gh CLI not found".to_string()));
    }
    let task_context = task_delivery::task_pr_context_for(&delivery.task)?;
    let resync = {
        let mutation = crate::ops::task::lock_task_pr_mutation(repo_root)?;
        let current_pr = crate::ops::pr::current_pr(repo_root)?;
        super::pr_landing::require_current_repair(repair_of, repo_root, current_pr.as_ref())?;
        if mode == PrMergeMode::Auto && matches!(integration, Integration::Required) {
            if let Some((number, head)) =
                task_delivery::matching_task_pr_merge_request_for(repo_root, mode, &delivery.task)?
            {
                if let Some(pr) = current_pr.as_ref() {
                    if pr.number == u64::from(number)
                        && pr.head_sha.as_deref() == Some(head.as_str())
                        && crate::ops::pr::observe_merge_request(repo_root, pr.number)?.is_some()
                    {
                        progress.status("Pull request is already armed for this exact head");
                        return Ok((pr.clone(), mutation));
                    }
                }
            } else if task_context.is_none() && is_clean(repo_root)? {
                let head = crate::git::rev_parse(repo_root, "HEAD")?;
                if let Some(pr) = current_pr.as_ref() {
                    if pr.head_sha.as_deref() == Some(head.as_str())
                        && crate::ops::pr::observe_merge_request(repo_root, pr.number)?.is_some()
                    {
                        update_pr_copy(
                            repo_root,
                            pr.number,
                            options.pr_title.as_deref(),
                            options.pr_body.as_deref(),
                        )?;
                        delivery.reserve_pr(
                            repo_root,
                            Some(pr.number),
                            options.pr_title.as_deref().unwrap_or_default(),
                            options.pr_body.as_deref().unwrap_or_default(),
                        )?;
                        delivery.attach_pr(repo_root, Some(pr))?;
                        progress.status("Pull request is already armed for this exact head");
                        return Ok((pr.clone(), mutation));
                    }
                }
            }
        }
        // Read GitHub's merge state before disarming: a dequeue replaces the
        // eviction that may be the only record of a conflict.
        let resync = matches!(integration, Integration::Required)
            && needs_resync(repo_root, current_pr.as_ref(), delivery)?;
        let cleared_task_request = task_delivery::clear_task_pr_merge_before_head_mutation_for(
            repo_root,
            true,
            &delivery.task,
        )?;
        if !cleared_task_request {
            // Wave and other non-Task PRs have no durable Task request to
            // revoke, but GitHub may still have this branch in its merge queue.
            // Dequeue it before sync/push; otherwise GitHub rejects the head
            // update and the repair cannot publish.
            if let Some(pr) = current_pr.as_ref() {
                let number = u32::try_from(pr.number).map_err(|_| {
                    OpsError::Message(format!(
                        "pull request #{} exceeds supported range",
                        pr.number
                    ))
                })?;
                crate::ops::pr::disable_auto_merge(repo_root, number)?;
            }
        }
        resync
    };
    match integration {
        Integration::Required => prepare_land(repo_root, options, progress)?,
        Integration::Completed if !is_clean(repo_root)? => {
            return Err(OpsError::Message(
                "recovered integration left uncommitted changes; refusing to mutate the verified head before PR finalization"
                    .to_string(),
            ));
        }
        Integration::Completed => {}
    }
    // Refuse an already-empty Task before preparing PR copy.
    task_delivery::require_task_pr_range_nonempty_for(repo_root, &delivery.task)?;
    let was_open = crate::ops::pr::current_pr(repo_root)?.is_some();
    let copy_head = crate::git::rev_parse(repo_root, "HEAD")?;
    let copy_state = git_stdout(repo_root, &["status", "--porcelain=v1"])?;
    let copy = normalize_task_pr_copy(
        resolve_pr_copy(repo_root, &copy_head, options, delivery, progress)?,
        task_context.as_ref(),
        &TaskPrCopyLifecycle::Completes,
    )?;
    let current_head = crate::git::rev_parse(repo_root, "HEAD")?;
    if current_head != copy_head
        || git_stdout(repo_root, &["status", "--porcelain=v1"])? != copy_state
    {
        return Err(OpsError::Message(
            "PR copy generation changed the worktree; refusing to integrate or finalize unreviewed provider mutations"
                .to_string(),
        ));
    }
    match integration {
        Integration::Required if resync => {
            sync_land(repo_root, delivery, progress)?;
        }
        Integration::Required => {
            let target = crate::git::integration_base(repo_root)?;
            let base = crate::git::merge_base(repo_root, "HEAD", &target)?;
            crate::ops::sync::require_authored_changes(repo_root, &base)?;
            task_delivery::require_task_pr_range_nonempty_for(repo_root, &delivery.task)?;
            crate::ops::commit::push_with_upstream_if_needed(repo_root)?;
        }
        Integration::Completed => {}
    }
    let main_branch = get_default_branch(repo_root)?;
    // Sync may advance the fork point. Re-run the authoritative proof to heal
    // the recorded base and refuse an empty range before any `gh pr` side effect.
    task_delivery::require_task_pr_range_nonempty_for(repo_root, &delivery.task)?;
    // Keep the publication read, exact-head request, remote finalization, and
    // any failure rollback atomic with respect to other Loopflow PR commands
    // and pushes in this worktree.
    let mutation = crate::ops::task::lock_task_pr_mutation(repo_root)?;
    let existing = crate::ops::pr::current_pr(repo_root)?;
    super::pr_landing::require_current_repair(repair_of, repo_root, existing.as_ref())?;
    if let Some(pr) = &existing {
        crate::ops::pr::retarget_pr(repo_root, pr.number, &main_branch)?;
    } else if was_open {
        // A PR closed during preparation must not be recreated by this delivery.
        return Err(OpsError::Message(
            "GitHub did not report the current pull request".into(),
        ));
    }
    delivery.reserve_pr(
        repo_root,
        existing.as_ref().map(|pr| pr.number),
        &copy.title,
        &copy.body,
    )?;
    let pr = if let Some(pr) = existing {
        pr
    } else {
        crate::ops::pr::create_pr_from_pushed_branch(
            repo_root,
            &copy.title,
            &copy.body,
            &main_branch,
        )?
    };
    delivery.attach_pr(repo_root, Some(&pr))?;
    delivery.record_copy(repo_root, &copy.title, &copy.body)?;
    task_delivery::request_task_pr_merge_for(
        repo_root,
        mode,
        pr.head_sha.as_deref(),
        &delivery.task,
    )?;
    if let Err(finalize_error) = finalize_remote(repo_root, &copy, mode, &pr, progress) {
        // The durable request is written before its remote executor. If any
        // later step fails, revoke a possibly-armed Auto request and clear the
        // local request so status never claims GitHub owns settlement when this
        // command did not complete. A failed revocation leaves the durable
        // request intact and reports both failures rather than guessing.
        if let Err(clear_error) = task_delivery::clear_task_pr_merge_before_head_mutation_for(
            repo_root,
            true,
            &delivery.task,
        ) {
            return Err(OpsError::Message(format!(
                "{finalize_error}; failed to reconcile the durable merge request: {clear_error}"
            )));
        }
        return Err(finalize_error);
    }
    progress.status(&format!("\n{}\n", pr.url));
    Ok((pr, mutation))
}

/// The PR and the landing recorded for its exact head.
/// The watcher follows this ID because rejoining would write the head again.
#[derive(Debug)]
pub struct ArmedPr {
    pub pr: PrInfo,
    pub landing_id: PrLandingId,
}

pub use super::workspace::land as arm;

pub use super::workspace::submit;

fn resolve_pr_copy(
    repo_root: &Path,
    head: &str,
    options: &LandOptions,
    delivery: &WorkspaceDelivery,
    progress: &impl Progress,
) -> OpsResult<PrCopy> {
    if let Some(title) = &options.pr_title {
        return Ok(PrCopy {
            title: title.clone(),
            body: options.pr_body.clone().unwrap_or_default(),
        });
    }

    let mut copy = match crate::ops::pr::published_pr_copy(repo_root, head)? {
        Some(copy) => {
            progress.status("Keeping published PR copy for this head");
            copy
        }
        None => generate_pr_copy(repo_root, delivery, progress, options.agent.as_deref())?,
    };
    if let Some(body) = &options.pr_body {
        copy.body = body.clone();
    }
    Ok(copy)
}

fn prepare_land(
    repo_root: &Path,
    options: &LandOptions,
    progress: &impl Progress,
) -> OpsResult<()> {
    if options.strict && !is_clean(repo_root)? {
        return Err(OpsError::Message(
            "uncommitted changes; commit, stash, or rerun without --strict".to_string(),
        ));
    }

    if !options.strict && !crate::git::worktrees::is_persistent_worktree(repo_root)? {
        let message = options
            .commit_message
            .as_deref()
            .unwrap_or("lf land: stage uncommitted changes");
        let commit_options = CommitOptions {
            add: true,
            message: Some(message),
            agent: options.agent.as_deref(),
            ..CommitOptions::for_task("land")
        };
        commit_workflow(repo_root, &commit_options, progress)?;
    }

    Ok(())
}

/// Merge main for a first publication, a stacked child whose parent landed,
/// or a PR GitHub cannot merge as it is.
/// A CI repair on a mergeable PR goes on top and keeps its tested base.
fn needs_resync(
    repo_root: &Path,
    current_pr: Option<&PrInfo>,
    delivery: &WorkspaceDelivery,
) -> OpsResult<bool> {
    if crate::ops::task::stack_for_landing(repo_root, &delivery.task)?.is_some() {
        return Ok(true);
    }
    match current_pr {
        Some(pr) => crate::ops::pr::pr_requires_resync(
            &crate::ops::pr::observe_pr_merge(repo_root, pr.number)?,
            || crate::ops::pr::merge_request_removal(repo_root, pr.number, &[]),
        ),
        None => Ok(true),
    }
}

fn sync_land(
    repo_root: &Path,
    delivery: &WorkspaceDelivery,
    progress: &impl Progress,
) -> OpsResult<()> {
    let onto = crate::git::integration_base(repo_root)?;
    // Use the recorded parent base when integrating a squash-landed stack.
    let stacked = crate::ops::task::stack_for_landing(repo_root, &delivery.task)?;
    crate::ops::sync::sync_for_delivery(
        repo_root,
        &crate::ops::sync::SyncOptions {
            onto,
            push: true,
            fork_base: stacked.as_ref().map(|stacked| stacked.fork_base.clone()),
        },
        delivery,
        progress,
    )?;
    Ok(())
}

fn finalize_remote(
    repo_root: &Path,
    copy: &PrCopy,
    mode: PrMergeMode,
    pr: &PrInfo,
    progress: &impl Progress,
) -> OpsResult<()> {
    progress.status("Updating PR...");
    update_pr_copy(repo_root, pr.number, Some(&copy.title), Some(&copy.body))?;
    mark_ready(repo_root, pr.number)?;

    if mode == PrMergeMode::Auto {
        let head_sha = pr.head_sha.as_deref().ok_or_else(|| {
            OpsError::Message(
                "GitHub did not report the current PR head; refusing to arm unpinned auto-merge"
                    .to_string(),
            )
        })?;
        progress.status("Enabling auto-merge...");
        crate::ops::pr::enable_auto_merge(repo_root, pr.number, Some(copy), head_sha)?;
    }

    Ok(())
}
