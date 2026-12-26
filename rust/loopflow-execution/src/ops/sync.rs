use std::path::{Path, PathBuf};
use std::process::Command;

use crate::git::{
    abort_merge, continue_merge, current_branch, get_default_branch, intervention_state, merge,
    rerere_remaining, rev_parse,
};

use crate::ops::error::{OpsError, OpsResult};
use crate::ops::git_operation::{
    authorize_sync_control, begin_sync_operation, reclaim_sync_operation, refuse_intervention,
    GitOperationOwner, SyncOperation,
};
use crate::ops::progress::Progress;

use super::{task::delivery as task_delivery, workspace::WorkspaceDelivery};

#[derive(Debug, Clone)]
pub struct SyncOptions {
    pub onto: String,
    pub push: bool,
    /// The recorded parent tip used as the merge base after squash landing.
    pub fork_base: Option<String>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SyncClass {
    StaleEmpty,
    CleanAuthored,
    Protected,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SyncStrategy {
    Noop,
    ResetToBase,
    MergeTarget,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct SyncPlan {
    pub branch: String,
    /// The commit the plan classified; the sync refuses if HEAD moved since.
    pub head: String,
    pub base_ref: String,
    /// The recorded stack base shared by planning, integration and the PR range.
    pub fork_base: Option<String>,
    pub class: SyncClass,
    pub strategy: SyncStrategy,
    pub unique_commits: usize,
    pub changed_files: Vec<PathBuf>,
}

#[derive(Debug)]
struct SyncExpectation {
    strategy: SyncStrategy,
    stacked: bool,
    delivery: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncVerification {
    pub branch: String,
    pub head: String,
    pub target_sha: String,
    pub unique_commits: usize,
}

#[derive(Debug)]
pub struct SyncRecovery {
    operation: SyncOperation,
    expected: SyncExpectation,
    push: bool,
    delivery: WorkspaceDelivery,
}

pub fn plan_sync(
    repo: &Path,
    onto: Option<&str>,
    fork_base: Option<String>,
) -> OpsResult<SyncPlan> {
    let default_branch = get_default_branch(repo)?;
    let branch = current_branch(repo)?.unwrap_or_else(|| "HEAD".to_string());
    let head = rev_parse(repo, "HEAD")?;
    let base_ref = if let Some(onto) = onto {
        onto.to_string()
    } else {
        crate::git::default_branch_upstream(repo, &default_branch)?
    };

    let comparison_base = fork_base.as_deref().unwrap_or(&base_ref);
    let unique_commits = count_unique_commits(repo, comparison_base)?;
    let mut changed_files = diff_names(repo, comparison_base)?;
    for path in dirty_paths(repo)? {
        if !changed_files.contains(&path) {
            changed_files.push(path);
        }
    }
    changed_files.sort();

    let protected = changed_files.iter().any(|path| is_protected_path(path));
    let (class, strategy) = if branch == default_branch {
        let strategy = if crate::git::is_ancestor(repo, &base_ref, "HEAD")? {
            SyncStrategy::Noop
        } else {
            SyncStrategy::MergeTarget
        };
        (SyncClass::Protected, strategy)
    } else if protected {
        (SyncClass::Protected, SyncStrategy::MergeTarget)
    } else if unique_commits == 0 && changed_files.is_empty() {
        (SyncClass::StaleEmpty, SyncStrategy::ResetToBase)
    } else {
        // The branch's own commits are work, whatever they touch. Callers can
        // stash edits before syncing, so a commit that looks disposable here
        // may be the base those hidden edits were written against.
        (SyncClass::CleanAuthored, SyncStrategy::MergeTarget)
    };
    // Stacked children retain their history when integrating the parent.
    let persistent = crate::git::worktrees::is_persistent_worktree(repo)?;
    let replay_stack = match &fork_base {
        Some(base) => crate::git::stack_needs_fork_comparison(repo, base, &base_ref)?,
        None => false,
    };
    let strategy = if fork_base.is_some() || persistent {
        if !replay_stack && crate::git::is_ancestor(repo, &base_ref, "HEAD")? {
            SyncStrategy::Noop
        } else if fork_base.is_none() && landed(repo, &base_ref)? {
            // A persistent branch outlives its squash-merged PRs. Once the base
            // holds everything it committed, restart it from the base instead
            // of carrying the merged commits into every later PR.
            SyncStrategy::ResetToBase
        } else {
            SyncStrategy::MergeTarget
        }
    } else {
        strategy
    };

    Ok(SyncPlan {
        branch,
        head,
        base_ref,
        fork_base,
        class,
        strategy,
        unique_commits,
        changed_files,
    })
}

pub fn sync_with_recovery(
    repo: &Path,
    options: &SyncOptions,
    progress: &impl Progress,
) -> OpsResult<SyncVerification> {
    let default = get_default_branch(repo)?;
    if current_branch(repo)?.as_deref() == Some(&default)
        && options.onto == crate::git::default_branch_upstream(repo, &default)?
    {
        crate::ops::checkout::refresh_main(repo, progress)?;
        let target_sha = rev_parse(repo, &options.onto)?;
        return Ok(SyncVerification {
            branch: default,
            head: rev_parse(repo, "HEAD")?,
            unique_commits: count_unique_commits(repo, &target_sha)?,
            target_sha,
        });
    }
    start_owned_sync(
        repo,
        options,
        None,
        SyncPurpose::Local,
        &WorkspaceDelivery::resolve(repo, true)?,
        progress,
    )
}

/// Execute a plan the caller classified before hiding the checkout's edits,
/// with its target already fetched. Planning again on the cleaned tree would
/// judge the branch without its work, and record one strategy while running
/// another.
pub fn sync_with_plan(
    repo: &Path,
    options: &SyncOptions,
    plan: &SyncPlan,
    progress: &impl Progress,
) -> OpsResult<SyncVerification> {
    sync_with_plan_for(
        repo,
        options,
        plan,
        &WorkspaceDelivery::resolve(repo, true)?,
        progress,
    )
}

pub(super) fn sync_with_plan_for(
    repo: &Path,
    options: &SyncOptions,
    plan: &SyncPlan,
    delivery: &WorkspaceDelivery,
    progress: &impl Progress,
) -> OpsResult<SyncVerification> {
    start_owned_sync(
        repo,
        options,
        Some(plan),
        SyncPurpose::Local,
        delivery,
        progress,
    )
}

/// Integrate and verify an authored diff before publishing a delivery head.
pub(super) fn sync_for_delivery(
    repo: &Path,
    options: &SyncOptions,
    delivery: &WorkspaceDelivery,
    progress: &impl Progress,
) -> OpsResult<SyncVerification> {
    start_owned_sync(
        repo,
        options,
        None,
        SyncPurpose::Delivery,
        delivery,
        progress,
    )
}

/// Continue a local sync after its conflict paths have been resolved.
pub fn continue_sync_for_resolution(repo: &Path, adopt: bool) -> OpsResult<()> {
    continue_sync_for(repo, adopt, &WorkspaceDelivery::resolve(repo, true)?)
}

pub(super) fn continue_sync_for(
    repo: &Path,
    adopt: bool,
    delivery: &WorkspaceDelivery,
) -> OpsResult<()> {
    let authorization = authorize_sync_control(repo, adopt)?;
    let result = continue_merge(repo, authorization.owner().target_sha.as_deref())?;
    if result.success {
        verify_control_completion(repo, authorization.owner())?;
        if authorization.owner().resync_pr.is_none() {
            record_control_task_state(repo, authorization.owner(), delivery)?;
        }
        authorization.complete()?;
        return Ok(());
    }
    Err(OpsError::SyncConflict {
        onto: authorization.owner().target_ref.clone(),
        detail: conflict_detail(result.conflicts),
        recovery: None,
    })
}

/// Abort a local sync that was left open for inline resolution.
pub fn abort_sync_for_resolution(repo: &Path, adopt: bool) -> OpsResult<()> {
    let authorization = authorize_sync_control(repo, adopt)?;
    abort_merge(repo)?;
    authorization.complete()?;
    Ok(())
}

/// Hand a stopped merge to a resolver without fencing the checkout, then take
/// the fence back to verify and publish what it left.
pub fn recover_sync(
    recovery: SyncRecovery,
    launch: impl FnOnce() -> OpsResult<()>,
) -> OpsResult<SyncVerification> {
    let owner = recovery.operation.release();
    let worktree = owner.worktree.clone();
    let unattended = owner.resync_pr.is_some();
    let mut failure = match launch() {
        Ok(()) => None,
        Err(OpsError::SyncNeedsJudgment { summary, .. }) => Some(summary),
        Err(error) if unattended => Some(error.to_string()),
        Err(error) => return Err(error),
    };
    let (operation, state) = reclaim_sync_operation(owner)?;
    let owner = operation.owner();
    if unattended
        && failure.is_none()
        && (state.is_some() || rev_parse(&worktree, "HEAD")? == owner.head)
    {
        failure = Some("sync-conflicts left the merge unfinished".into());
    }
    if let Some(summary) = failure {
        // The resolver may already have run lf sync --abort.
        if state == Some("merge") {
            abort_merge(&worktree)?;
        }
        let onto = owner.target_ref.clone();
        operation.complete()?;
        return Err(OpsError::SyncNeedsJudgment { onto, summary });
    }
    finish_sync(
        &worktree,
        operation,
        &recovery.expected,
        recovery.push,
        &recovery.delivery,
    )
}

pub(super) enum SyncPurpose {
    Local,
    Delivery,
    Resync(loopflow_storage::work::task::TaskPrId),
}

pub(super) fn start_owned_sync(
    repo: &Path,
    options: &SyncOptions,
    plan: Option<&SyncPlan>,
    purpose: SyncPurpose,
    delivery: &WorkspaceDelivery,
    progress: &impl Progress,
) -> OpsResult<SyncVerification> {
    // Fetch and plan before taking the fence: a stalled network fetch must
    // not keep other writers out of the checkout.
    refuse_intervention(repo)?;
    let planned;
    let plan = match plan {
        Some(plan) => plan,
        None => {
            fetch_target(repo, &options.onto)?;
            planned = plan_sync(repo, Some(&options.onto), options.fork_base.clone())?;
            &planned
        }
    };
    let mut operation = begin_sync_operation(repo, &options.onto)?;
    let target_sha = rev_parse(repo, &options.onto)?;
    let for_delivery = matches!(purpose, SyncPurpose::Delivery);
    if let SyncPurpose::Resync(pr) = purpose {
        if plan.branch != operation.owner().branch || !crate::git::is_clean(repo)? {
            return Err(OpsError::Message("checkout changed during re-sync".into()));
        }
        operation.mark_resync(pr);
    }
    operation.pin_target(target_sha.clone())?;
    revalidate_start(repo, operation.owner(), plan)?;

    let expected = SyncExpectation {
        strategy: plan.strategy.clone(),
        stacked: options.fork_base.is_some(),
        delivery: for_delivery,
    };
    validate_fork_base(repo, options.fork_base.as_deref())?;

    if matches!(plan.strategy, SyncStrategy::ResetToBase) {
        reset_to_base(repo, plan, progress)?;
        return finish_sync(repo, operation, &expected, options.push, delivery);
    }
    if matches!(plan.strategy, SyncStrategy::Noop) {
        return finish_sync(
            repo,
            operation,
            &expected,
            options.push && expected.delivery,
            delivery,
        );
    }

    progress.status(&format!("Merging {}...", options.onto));
    let result = merge(repo, &target_sha, options.fork_base.as_deref())?;
    if result.success {
        return finish_sync(repo, operation, &expected, options.push, delivery);
    }
    if intervention_state(repo)? != Some("merge") {
        operation.complete()?;
        return Err(OpsError::Message(format!(
            "git merge of {} stopped before creating a recoverable sequencer",
            options.onto
        )));
    }

    // A remembered resolution cannot decide whether this conflict needs judgment.
    if operation.owner().resync_pr.is_none() && continue_reused_resolutions(repo, progress)? {
        progress.status("Reused recorded conflict resolution");
        return finish_sync(repo, operation, &expected, options.push, delivery);
    }

    Err(OpsError::SyncConflict {
        onto: options.onto.clone(),
        detail: conflict_detail(result.conflicts),
        recovery: Some(Box::new(SyncRecovery {
            operation,
            expected,
            push: options.push,
            delivery: delivery.clone(),
        })),
    })
}

/// Complete a merge when rerere populated every unresolved path.
fn continue_reused_resolutions(repo: &Path, progress: &impl Progress) -> OpsResult<bool> {
    let conflicts = git(repo, &["diff", "--diff-filter=U", "--name-only"])?;
    if conflicts.trim().is_empty() || !rerere_remaining(repo)?.is_empty() {
        return Ok(false);
    }
    progress.status("Applying recorded conflict resolution...");
    Ok(continue_merge(repo, None)?.success)
}

fn finish_sync(
    repo: &Path,
    operation: SyncOperation,
    expected: &SyncExpectation,
    push: bool,
    delivery: &WorkspaceDelivery,
) -> OpsResult<SyncVerification> {
    delivery.live_checkout()?;
    let verification = verify_sync(repo, operation.owner(), expected)?;
    if !expected.stacked {
        task_delivery::validate_task_pr_range_for_integration(
            repo,
            &operation.owner().target_ref,
            &verification.target_sha,
            &delivery.task,
        )?;
    }
    if push {
        // Sync owns a force-push path rather than the ordinary commit helper,
        // but it must cross the same Task settlement fence first.
        let _mutation = crate::ops::task::lock_task_pr_mutation(repo)?;
        let owner = operation.owner();
        let lease = if let Some(pr) = &owner.resync_pr {
            super::pr_resync::require_unarmed(repo, delivery, pr, &owner.head)?;
            Some(owner.head.as_str())
        } else {
            task_delivery::clear_task_pr_merge_before_head_mutation_for(
                repo,
                false,
                &delivery.task,
            )?;
            None
        };
        push_synced_branch(repo, &verification.branch, &verification.head, lease)?;
        crate::git::scratch::back_up(repo);
        crate::ops::commit::verify_remote_branch_head(
            repo,
            &verification.branch,
            &verification.head,
        )?;
    }
    record_control_task_state(repo, operation.owner(), delivery)?;
    operation.complete()?;
    Ok(verification)
}

fn verify_sync(
    repo: &Path,
    owner: &GitOperationOwner,
    expected: &SyncExpectation,
) -> OpsResult<SyncVerification> {
    let target_sha = owner.target_sha.as_deref().ok_or_else(|| {
        OpsError::Message("sync verification has no pinned target commit".to_string())
    })?;
    let keeps_history = matches!(expected.strategy, SyncStrategy::MergeTarget);
    verify_integrated_head(repo, owner, Some(target_sha), keeps_history)?;
    let conflicts = git(repo, &["diff", "--diff-filter=U", "--name-only"])?;
    if !conflicts.trim().is_empty() {
        return Err(OpsError::Message(format!(
            "sync incomplete: unresolved paths remain: {}",
            conflicts.lines().collect::<Vec<_>>().join(", ")
        )));
    }
    if expected.delivery {
        require_authored_changes(repo, target_sha)?;
    }
    Ok(SyncVerification {
        branch: owner.branch.clone(),
        head: rev_parse(repo, "HEAD")?,
        target_sha: target_sha.to_string(),
        unique_commits: count_unique_commits(repo, target_sha)?,
    })
}

pub(super) fn require_authored_changes(repo: &Path, base: &str) -> OpsResult<()> {
    if rev_parse(repo, "HEAD^{tree}")? == rev_parse(repo, &format!("{base}^{{tree}}"))? {
        return Err(OpsError::Message(
            "no authored changes remain after integration; refusing to publish an empty PR".into(),
        ));
    }
    Ok(())
}

fn verify_control_completion(repo: &Path, owner: &GitOperationOwner) -> OpsResult<()> {
    verify_integrated_head(repo, owner, owner.target_sha.as_deref(), true)
}

/// Sync publishes HEAD, so its postconditions cover only HEAD; the working
/// tree may hold other writers' edits.
fn verify_integrated_head(
    repo: &Path,
    owner: &GitOperationOwner,
    target_sha: Option<&str>,
    keeps_history: bool,
) -> OpsResult<()> {
    if let Some(state) = intervention_state(repo)? {
        return Err(OpsError::Message(format!(
            "sync incomplete: Git still reports an active {state} operation"
        )));
    }
    if owner.branch != "HEAD" {
        let branch = current_branch(repo)?
            .ok_or_else(|| OpsError::Message("sync incomplete: HEAD is detached".to_string()))?;
        if branch != owner.branch {
            return Err(OpsError::Message(format!(
                "sync incomplete: expected branch {}, found {branch}",
                owner.branch
            )));
        }
    }
    let Some(target_sha) = target_sha else {
        return Ok(());
    };
    if !crate::git::is_ancestor(repo, target_sha, "HEAD")? {
        return Err(OpsError::Message(format!(
            "sync incomplete: pinned target {target_sha} is not an ancestor of HEAD"
        )));
    }
    if keeps_history && !crate::git::is_ancestor(repo, &owner.head, "HEAD")? {
        return Err(OpsError::Message(
            "sync lost the original branch history".to_string(),
        ));
    }
    Ok(())
}

fn record_control_task_state(
    repo: &Path,
    owner: &GitOperationOwner,
    delivery: &WorkspaceDelivery,
) -> OpsResult<()> {
    let Some(target_sha) = owner.target_sha.as_deref() else {
        return Ok(());
    };
    let default = get_default_branch(repo)?;
    let onto_default = owner.target_ref == default
        || owner.target_ref == format!("origin/{default}")
        || owner.target_ref == crate::git::default_branch_upstream(repo, &default)?;
    if let Some(stacked) = crate::ops::task::task_stack_for(repo, &delivery.task)? {
        let clear_parent =
            stacked.parent == crate::ops::task::StackParentPr::Merged || onto_default;
        if clear_parent && owner.resync_pr.is_none() {
            let _mutation = crate::ops::task::lock_task_pr_mutation(repo)?;
            task_delivery::clear_task_pr_merge_before_head_mutation_for(
                repo,
                false,
                &delivery.task,
            )?;
        }
        if let task_delivery::ManagedTask::Managed { store, .. } = &delivery.task {
            crate::ops::task::record_stack_sync(&stacked, target_sha, clear_parent, store)?;
        }
    } else {
        task_delivery::record_task_pr_range_after_integration(
            repo,
            &owner.target_ref,
            target_sha,
            &delivery.task,
        )?;
    }
    let onto_stack = delivery
        .workspace()
        .and_then(|row| row.stack_parent_branch.as_ref())
        .is_some_and(|parent| {
            &owner.target_ref == parent || owner.target_ref == format!("origin/{parent}")
        });
    if onto_default || onto_stack {
        delivery.record_base(target_sha, onto_default)?;
    }
    if onto_default {
        crate::git::worktrees::clear_stacked_base(repo, &owner.branch)?;
    }
    Ok(())
}

fn fetch_target(repo: &Path, target: &str) -> OpsResult<()> {
    crate::git::fetch_tracking_ref(repo, target)?;
    Ok(())
}

fn revalidate_start(repo: &Path, owner: &GitOperationOwner, plan: &SyncPlan) -> OpsResult<()> {
    if let Some(state) = intervention_state(repo)? {
        return Err(OpsError::Message(format!(
            "refusing to start the owned sync: a {state} operation appeared during preparation"
        )));
    }
    let branch = current_branch(repo)?.ok_or_else(|| {
        OpsError::Message("refusing to start the owned sync from detached HEAD".to_string())
    })?;
    let head = rev_parse(repo, "HEAD")?;
    if branch != owner.branch || head != owner.head || head != plan.head {
        return Err(OpsError::Message(format!(
            "refusing to start the owned sync: branch/HEAD changed during preparation (planned {} at {}, found {branch} at {head})",
            owner.branch, plan.head
        )));
    }
    Ok(())
}

fn push_synced_branch(
    repo: &Path,
    branch: &str,
    expected_head: &str,
    original: Option<&str>,
) -> OpsResult<()> {
    let reference = format!("refs/heads/{branch}");
    let (lease, refspec) = if let Some(original) = original {
        // Pin both ends even if another writer moved a branch during verification.
        (
            format!("--force-with-lease={reference}:{original}"),
            format!("{expected_head}:{reference}"),
        )
    } else {
        let remote = git(repo, &["ls-remote", "--heads", "origin", &reference])?;
        if remote.split_whitespace().next() == Some(expected_head) {
            return Ok(());
        }
        let lease = if remote.trim().is_empty() {
            // Deletion leaves a stale tracking ref. Require absence atomically.
            format!("--force-with-lease={reference}:")
        } else {
            "--force-with-lease".to_string()
        };
        (lease, reference)
    };
    // The push holds the sync fence, so let Git abort an HTTP transfer that
    // stalls below 1 B/s for five minutes rather than holding it forever.
    git(
        repo,
        &[
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=300",
            "push",
            &lease,
            "-u",
            "origin",
            &refspec,
        ],
    )
    .map(|_| ())
}

/// Validate the recorded comparison base before merging a squash-landed parent.
fn validate_fork_base(repo: &Path, fork_base: Option<&str>) -> OpsResult<()> {
    let Some(base) = fork_base else {
        return Ok(());
    };
    if crate::git::is_ancestor(repo, base, "HEAD")? {
        return Ok(());
    }
    Err(OpsError::UnsafeSyncBase {
        base: base.to_string(),
    })
}

fn conflict_detail(conflicts: Option<Vec<PathBuf>>) -> String {
    conflicts
        .filter(|conflicts| !conflicts.is_empty())
        .map(|conflicts| {
            let conflict_paths = conflicts
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            format!("conflicts: {conflict_paths}")
        })
        .unwrap_or_else(|| "manual resolution required".to_string())
}

/// True when merging the base into `rev` would add nothing the base lacks.
pub fn landed_at(repo: &Path, base_ref: &str, rev: &str) -> OpsResult<bool> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(["merge-tree", "--write-tree", base_ref, rev])
        .output()?;
    // A conflicted merge exits 1: the branch still differs from the base.
    Ok(output.status.success()
        && String::from_utf8_lossy(&output.stdout).trim()
            == rev_parse(repo, &format!("{base_ref}^{{tree}}"))?)
}

fn landed(repo: &Path, base_ref: &str) -> OpsResult<bool> {
    landed_at(repo, base_ref, "HEAD")
}

/// Recreate `commits` on top of `onto` without touching the working tree.
/// Returns None when one of them conflicts with the new base.
fn replay(repo: &Path, onto: &str, commits: &str) -> OpsResult<Option<String>> {
    let mut parent = rev_parse(repo, onto)?;
    // A merge's first-parent delta includes both the incoming changes and any
    // resolution authored in the merge itself. Replaying its side commits
    // separately would lose those resolutions or reintroduce discarded edits.
    let range = git(repo, &["rev-list", "--reverse", "--first-parent", commits])?;
    for commit in range.lines() {
        let merged = Command::new("git")
            .current_dir(repo)
            .args(["merge-tree", "--write-tree", "--merge-base"])
            .args([&format!("{commit}^"), &parent, commit])
            .output()?;
        if !merged.status.success() {
            return Ok(None);
        }
        let tree = String::from_utf8_lossy(&merged.stdout).trim().to_string();
        if tree == rev_parse(repo, &format!("{parent}^{{tree}}"))? {
            continue;
        }
        let author = git(repo, &["log", "-1", "--format=%an%n%ae%n%aI", commit])?;
        let mut author = author.lines();
        let message = git(repo, &["log", "-1", "--format=%B", commit])?;
        let created = Command::new("git")
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", author.next().unwrap_or_default())
            .env("GIT_AUTHOR_EMAIL", author.next().unwrap_or_default())
            .env("GIT_AUTHOR_DATE", author.next().unwrap_or_default())
            .args([
                "commit-tree",
                &tree,
                "-p",
                &parent,
                "-m",
                message.trim_end(),
            ])
            .output()?;
        if !created.status.success() {
            return Err(OpsError::Message(
                String::from_utf8_lossy(&created.stderr).into_owned(),
            ));
        }
        parent = String::from_utf8_lossy(&created.stdout).trim().to_string();
    }
    Ok(Some(parent))
}

/// Restart a landed branch from the default branch once its PR has merged.
/// Commits made after the delivered head are carried over. Returns false and
/// leaves the checkout alone when nothing has landed or Git is mid-operation.
pub(crate) fn restart_landed_branch(repo: &Path) -> OpsResult<bool> {
    let branch = current_branch(repo)?;
    if branch.as_deref() == Some(get_default_branch(repo)?.as_str()) {
        return Ok(false);
    }
    let base = crate::git::integration_base(repo)?;
    // Offline, the last fetched base still answers for what it has seen.
    let _ = fetch_target(repo, &base);
    if rev_parse(repo, &base).is_err() {
        return Ok(false);
    }
    if intervention_state(repo)?.is_some()
        || crate::git::is_ancestor(repo, "HEAD", &base)?
        || crate::git::is_ancestor(repo, &base, "HEAD")?
    {
        return Ok(false);
    }
    let target = if landed(repo, &base)? {
        base.clone()
    } else {
        // The tracking ref can identify the delivered head unless follow-up
        // commits were pushed or the remote branch was pruned.
        let branch = branch.unwrap_or_default();
        let pushed = rev_parse(repo, &format!("refs/remotes/origin/{branch}")).ok();
        let delivered = match pushed.as_ref() {
            Some(head) if landed_at(repo, &base, head)? => Some(head.clone()),
            _ => crate::ops::pr::latest_merged_branch_head(repo, &branch)?,
        };
        let Some(delivered) = delivered else {
            return Ok(false);
        };
        if rev_parse(repo, &delivered).is_err()
            || !crate::git::is_ancestor(repo, &delivered, "HEAD")?
            || !landed_at(repo, &base, &delivered)?
        {
            return Ok(false);
        }
        let Some(replayed) = replay(repo, &base, &format!("{delivered}..HEAD"))? else {
            return Ok(false);
        };
        match pushed {
            Some(pushed)
                if pushed != delivered && crate::git::is_ancestor(repo, &pushed, "HEAD")? =>
            {
                // Follow-up commits may already be published. Preserve their
                // ancestry while adopting the replayed tree, so continuing
                // never force-pushes someone else's work.
                git(
                    repo,
                    &[
                        "commit-tree",
                        &format!("{replayed}^{{tree}}"),
                        "-p",
                        "HEAD",
                        "-p",
                        &base,
                        "-m",
                        "Continue work after merged PR",
                    ],
                )?
            }
            _ => replayed,
        }
    };
    // Reset clears staging even with --keep. Preserve the caller's index and
    // working edits through the same recovery boundary as explicit sync.
    crate::ops::checkout::with_preserved_edits(repo, || {
        git(repo, &["reset", "--keep", &target]).map(|_| ())
    })?;
    Ok(true)
}

fn reset_to_base(repo: &Path, plan: &SyncPlan, progress: &impl Progress) -> OpsResult<()> {
    progress.status(&format!(
        "Resetting {} to {} while preserving local edits...",
        plan.branch, plan.base_ref
    ));
    git(repo, &["reset", "--keep", &plan.base_ref])?;
    Ok(())
}

fn git(repo: &Path, args: &[&str]) -> OpsResult<String> {
    Ok(crate::git::git_stdout(repo, args)?.trim().to_string())
}

fn count_unique_commits(repo: &Path, base_ref: &str) -> OpsResult<usize> {
    let stdout = git(repo, &["rev-list", "--count", &format!("{base_ref}..HEAD")])?;
    Ok(stdout.trim().parse().unwrap_or(0))
}

fn diff_names(repo: &Path, base_ref: &str) -> OpsResult<Vec<PathBuf>> {
    // Three-dot: diff from the merge-base, so we see only what this branch
    // authored — not files the base advanced past us. A stale branch (the whole
    // reason to sync) would otherwise report the base's new files as its own,
    // misclassifying a stale empty branch as clean_authored.
    let stdout = git(
        repo,
        &["diff", "--name-only", &format!("{base_ref}...HEAD")],
    )?;
    Ok(stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(PathBuf::from)
        .collect())
}

fn dirty_paths(repo: &Path) -> OpsResult<Vec<PathBuf>> {
    // Read raw stdout: porcelain lines carry a leading status column (e.g.
    // " M path" for a working-tree-only change), and the shared git() helper
    // would trim the first line's leading space, shifting the fixed 3-char
    // path offset and dropping the first character of that path.
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["status", "--porcelain"])
        .output()?;
    if !output.status.success() {
        return Err(OpsError::Git(crate::error::GitError::CommandFailed {
            command: "git status --porcelain".to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        }));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout
        .lines()
        .filter_map(|line| {
            if line.len() < 4 {
                return None;
            }
            let path = &line[3..];
            let path = path
                .split_once(" -> ")
                .map(|(_, right)| right)
                .unwrap_or(path);
            Some(PathBuf::from(path))
        })
        .collect())
}

fn is_protected_path(path: &Path) -> bool {
    path.starts_with(Path::new(".lf/wave"))
        || path.starts_with(Path::new(".lf/skills"))
        || path.starts_with(Path::new(crate::graph::FLOW_DIRECTORY))
        || path.starts_with(Path::new(crate::graph::LEGACY_FLOW_DIRECTORY))
        || path == Path::new(".lf/config.yaml")
}

pub fn sync_class_name(class: &SyncClass) -> &'static str {
    match class {
        SyncClass::StaleEmpty => "stale_empty",
        SyncClass::CleanAuthored => "clean_authored",
        SyncClass::Protected => "protected",
    }
}

pub fn sync_strategy_name(strategy: &SyncStrategy) -> &'static str {
    match strategy {
        SyncStrategy::Noop => "noop",
        SyncStrategy::ResetToBase => "reset_to_base",
        SyncStrategy::MergeTarget => "merge_target",
    }
}

#[cfg(test)]
mod tests {
    use super::{abort_sync_for_resolution, restart_landed_branch, sync_for_delivery, SyncOptions};
    use crate::ops::error::OpsError;
    use std::path::Path;

    fn git(repo: &Path, args: &[&str]) -> String {
        crate::git::git_stdout(repo, args).unwrap()
    }

    #[test]
    fn merged_persistent_branch_restarts_from_main_and_keeps_local_files() {
        let repo = loopflow_test_support::TestRepo::new();
        let persistent = repo.create_persistent_worktree("repo");
        std::fs::write(persistent.join("memory.md"), "accepted\n").unwrap();
        crate::ops::commit_selected(&persistent, &["memory.md".into()], Some("Memory")).unwrap();
        std::fs::write(persistent.join(".lf/scratch/plan.md"), "private\n").unwrap();

        // Unmerged commits: the checkout is left alone.
        let before = git(&persistent, &["rev-parse", "HEAD"]);
        assert!(!restart_landed_branch(&persistent).unwrap());
        assert_eq!(git(&persistent, &["rev-parse", "HEAD"]), before);

        git(repo.path(), &["merge", "--squash", "repo"]);
        repo.commit("Merged document PR");
        repo.push();
        std::fs::write(persistent.join("memory.md"), "followup\n").unwrap();

        assert!(restart_landed_branch(&persistent).unwrap());
        assert_eq!(
            git(&persistent, &["rev-parse", "HEAD"]),
            git(&persistent, &["rev-parse", "origin/main"])
        );
        assert_eq!(
            std::fs::read_to_string(persistent.join("memory.md")).unwrap(),
            "followup\n"
        );
        assert!(persistent.join(".lf/scratch/plan.md").exists());
    }

    #[test]
    fn commits_made_after_the_merged_push_move_onto_main() {
        let repo = loopflow_test_support::TestRepo::new();
        let persistent = repo.create_persistent_worktree("repo");
        std::fs::write(persistent.join("memory.md"), "accepted\n").unwrap();
        crate::ops::commit_selected(&persistent, &["memory.md".into()], Some("Memory")).unwrap();
        git(&persistent, &["push", "origin", "repo"]);
        std::fs::write(persistent.join("later.md"), "unpublished\n").unwrap();
        crate::ops::commit_selected(&persistent, &["later.md".into()], Some("Later")).unwrap();
        git(repo.path(), &["merge", "--squash", "repo~1"]);
        repo.commit("Merged document PR");
        repo.push();
        std::fs::write(persistent.join("memory.md"), "local edit\n").unwrap();
        git(&persistent, &["add", "memory.md"]);
        std::fs::write(persistent.join("memory.md"), "later local edit\n").unwrap();
        let staged = git(&persistent, &["diff", "--cached"]);
        let unstaged = git(&persistent, &["diff"]);

        assert!(restart_landed_branch(&persistent).unwrap());
        assert_eq!(git(&persistent, &["diff", "--cached"]), staged);
        assert_eq!(git(&persistent, &["diff"]), unstaged);
        assert_eq!(
            git(&persistent, &["log", "--format=%s", "origin/main..HEAD"]),
            "Later\n"
        );
        assert_eq!(
            git(&persistent, &["show", "HEAD:later.md"]),
            "unpublished\n"
        );
        assert_eq!(
            std::fs::read_to_string(persistent.join("memory.md")).unwrap(),
            "later local edit\n"
        );
    }

    #[test]
    fn unpublished_merge_results_survive_persistent_restart() {
        let repo = loopflow_test_support::TestRepo::new();
        let persistent = repo.create_persistent_worktree("repo");
        std::fs::write(persistent.join("memory.md"), "accepted\n").unwrap();
        crate::ops::commit_selected(&persistent, &["memory.md".into()], Some("Memory")).unwrap();
        git(&persistent, &["push", "origin", "repo"]);
        let pushed = git(&persistent, &["rev-parse", "HEAD"]);

        git(&persistent, &["checkout", "-b", "side"]);
        std::fs::write(persistent.join("side.md"), "incoming\n").unwrap();
        git(&persistent, &["add", "side.md"]);
        git(&persistent, &["commit", "-m", "Side document"]);
        git(&persistent, &["checkout", "repo"]);
        git(&persistent, &["merge", "--no-ff", "--no-commit", "side"]);
        std::fs::write(persistent.join("side.md"), "resolved in merge\n").unwrap();
        std::fs::write(persistent.join("resolution.md"), "merge-only decision\n").unwrap();
        git(&persistent, &["add", "."]);
        git(&persistent, &["commit", "-m", "Resolve documents"]);
        let tree = git(&persistent, &["rev-parse", "HEAD^{tree}"]);

        git(repo.path(), &["merge", "--squash", pushed.trim()]);
        repo.commit("Merged document PR");
        std::fs::write(repo.path().join("upstream.md"), "new upstream\n").unwrap();
        repo.stage_all();
        repo.commit("Upstream document");
        repo.push();
        std::fs::write(persistent.join(".lf/scratch/plan.md"), "local plan\n").unwrap();

        assert!(restart_landed_branch(&persistent).unwrap());
        assert_eq!(
            git(&persistent, &["show", "HEAD:side.md"]),
            "resolved in merge\n"
        );
        assert_eq!(
            git(&persistent, &["show", "HEAD:resolution.md"]),
            "merge-only decision\n"
        );
        assert_eq!(
            git(&persistent, &["show", "HEAD:upstream.md"]),
            "new upstream\n"
        );
        assert_eq!(
            git(&persistent, &["diff", "--name-only", tree.trim(), "HEAD"]),
            "upstream.md\n"
        );
        assert_eq!(
            std::fs::read_to_string(persistent.join(".lf/scratch/plan.md")).unwrap(),
            "local plan\n"
        );
    }

    #[test]
    fn persistent_commit_after_merge_starts_from_main() {
        for selected in [true, false] {
            let repo = loopflow_test_support::TestRepo::new();
            let persistent = repo.create_persistent_worktree("repo");
            std::fs::write(persistent.join("memory.md"), "accepted\n").unwrap();
            crate::ops::commit_selected(&persistent, &["memory.md".into()], Some("Memory"))
                .unwrap();
            git(repo.path(), &["merge", "--squash", "repo"]);
            repo.commit("Merged document PR");
            repo.push();

            // No sync and no settled landing: the next commit notices by itself.
            std::fs::write(persistent.join("memory.md"), "followup\n").unwrap();
            if selected {
                crate::ops::commit_selected(&persistent, &["memory.md".into()], Some("Followup"))
                    .unwrap();
            } else {
                git(&persistent, &["add", "memory.md"]);
                crate::ops::commit_workflow(
                    &persistent,
                    &crate::ops::CommitOptions {
                        message: Some("Followup"),
                        ..crate::ops::CommitOptions::for_task("commit")
                    },
                    &crate::ops::NullProgress,
                )
                .unwrap();
            }
            assert_eq!(
                git(&persistent, &["rev-list", "--count", "origin/main..HEAD"]).trim(),
                "1"
            );
            assert_eq!(git(&persistent, &["show", "HEAD:memory.md"]), "followup\n");
        }
    }

    #[test]
    fn delivery_keeps_scratch_and_stops_when_binary_conflict_exists() {
        let repo = loopflow_test_support::TestRepo::new();
        std::fs::write(repo.path().join("asset.bin"), b"\x00\x01\x02base").unwrap();
        repo.stage_all();
        repo.commit("base binary");
        repo.push();

        // Parent adds scratch/plan.md and edits asset.bin.
        repo.create_branch("parent");
        std::fs::write(repo.path().join("asset.bin"), b"\x00\x01\x02parent").unwrap();
        repo.create_file("scratch/plan.md", "parent plan\n");
        repo.stage_all();
        repo.commit("parent work");
        let parent_head = repo.head_sha();

        // Child stacks on parent, edits both asset.bin and inherited scratch/plan.md.
        repo.create_branch("child");
        std::fs::write(repo.path().join("asset.bin"), b"\x00\x01\x02child").unwrap();
        repo.create_file("scratch/plan.md", "child plan edit\n");
        repo.stage_all();
        repo.commit("child work");

        // Main receives parent's squash without scratch/plan.md plus a conflicting binary edit.
        repo.checkout("main");
        std::fs::write(repo.path().join("asset.bin"), b"\x00\x01\x02main").unwrap();
        repo.stage_all();
        repo.commit("main binary edit");
        repo.push();

        repo.checkout("child");
        let result = sync_for_delivery(
            repo.path(),
            &SyncOptions {
                onto: "origin/main".to_string(),
                push: false,
                fork_base: Some(parent_head),
            },
            &super::WorkspaceDelivery::unmanaged_fixture(),
            &crate::ops::NullProgress,
        );
        assert!(
            matches!(result, Err(OpsError::SyncConflict { .. })),
            "delivery must stop when a binary conflict accompanies a scratch conflict: {result:?}"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join("scratch/plan.md")).unwrap(),
            "child plan edit\n",
            "scratch/plan.md must remain on disk for conflict resolution"
        );
        drop(result);
        abort_sync_for_resolution(repo.path(), false).unwrap();
    }
}
