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
    ScratchOnly,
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
    pub scratch_stashed: bool,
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
    let tree = git(repo, &["write-tree"])?;
    let added_scratch = crate::git::scratch::added(repo, comparison_base, tree.trim())?;
    let has_non_scratch_changes = changed_files
        .iter()
        .any(|path| !added_scratch.iter().any(|added| Path::new(added) == path));
    let scratch_only = !changed_files.is_empty() && !has_non_scratch_changes;

    let (class, strategy) = if branch == default_branch {
        let strategy = if crate::git::is_ancestor(repo, &base_ref, "HEAD")? {
            SyncStrategy::Noop
        } else {
            SyncStrategy::MergeTarget
        };
        (SyncClass::Protected, strategy)
    } else if protected {
        (SyncClass::Protected, SyncStrategy::MergeTarget)
    } else if unique_commits == 0 && scratch_only {
        (SyncClass::ScratchOnly, SyncStrategy::ResetToBase)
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

    let scratch_stashed = !added_scratch.is_empty()
        && !persistent
        && matches!(strategy, SyncStrategy::ResetToBase)
        && repo.join("scratch").exists();

    Ok(SyncPlan {
        branch,
        head,
        base_ref,
        fork_base,
        class,
        strategy,
        unique_commits,
        changed_files,
        scratch_stashed,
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
    start_owned_sync(repo, options, None, false, progress)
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
    start_owned_sync(repo, options, Some(plan), false, progress)
}

/// Delivery sync: drops pure branch-added scratch conflicts, clears remaining
/// branch-added scratch against the integration target, refuses an empty tree,
/// and pushes a clean Noop head when needed.
pub(crate) fn sync_for_delivery(
    repo: &Path,
    options: &SyncOptions,
    progress: &impl Progress,
) -> OpsResult<SyncVerification> {
    start_owned_sync(repo, options, None, true, progress)
}

/// Continue a local sync after its conflict paths have been resolved.
pub fn continue_sync_for_resolution(repo: &Path, adopt: bool) -> OpsResult<()> {
    let authorization = authorize_sync_control(repo, adopt)?;
    let result = continue_merge(repo, authorization.owner().target_sha.as_deref())?;
    if result.success {
        verify_control_completion(repo, authorization.owner())?;
        record_control_task_state(repo, authorization.owner())?;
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
    launch()?;
    let operation = reclaim_sync_operation(owner)?;
    finish_sync(&worktree, operation, &recovery.expected, recovery.push)
}

fn start_owned_sync(
    repo: &Path,
    options: &SyncOptions,
    plan: Option<&SyncPlan>,
    delivery: bool,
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
    operation.pin_target(target_sha.clone())?;
    revalidate_start(repo, operation.owner(), plan)?;

    let expected = SyncExpectation {
        strategy: plan.strategy.clone(),
        stacked: options.fork_base.is_some(),
        delivery,
    };
    validate_fork_base(repo, options.fork_base.as_deref())?;

    if matches!(plan.strategy, SyncStrategy::ResetToBase) {
        reset_to_base(repo, plan, progress)?;
        return finish_sync(repo, operation, &expected, options.push);
    }
    if matches!(plan.strategy, SyncStrategy::Noop) {
        return finish_sync(
            repo,
            operation,
            &expected,
            options.push && expected.delivery,
        );
    }

    progress.status(&format!("Merging {}...", options.onto));
    let result = merge(repo, &target_sha, options.fork_base.as_deref())?;
    if result.success {
        return finish_sync(repo, operation, &expected, options.push);
    }
    if intervention_state(repo)? != Some("merge") {
        operation.complete()?;
        return Err(OpsError::Message(format!(
            "git merge of {} stopped before creating a recoverable sequencer",
            options.onto
        )));
    }

    if continue_reused_resolutions(repo, progress)? {
        progress.status("Reused recorded conflict resolution");
        return finish_sync(repo, operation, &expected, options.push);
    }

    if expected.delivery && continue_delivery_scratch_conflicts(repo, &target_sha, progress)? {
        progress.status("Dropped branch-added scratch conflicts");
        return finish_sync(repo, operation, &expected, options.push);
    }

    Err(OpsError::SyncConflict {
        onto: options.onto.clone(),
        detail: conflict_detail(result.conflicts),
        recovery: Some(Box::new(SyncRecovery {
            operation,
            expected,
            push: options.push,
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

/// Drop unmerged branch-added scratch paths that the integration target does
/// not carry when no real conflict remains. Keeps scratch on disk whenever any
/// non-scratch or target-owned path still needs `sync-conflicts`.
fn continue_delivery_scratch_conflicts(
    repo: &Path,
    target_sha: &str,
    progress: &impl Progress,
) -> OpsResult<bool> {
    let unmerged = crate::git::git_stdout(repo, &["diff", "--diff-filter=U", "--name-only", "-z"])?;
    let conflicts: Vec<&str> = unmerged
        .split('\0')
        .filter(|path| !path.is_empty())
        .collect();
    if conflicts.is_empty() {
        return Ok(false);
    }
    let merge_base = crate::git::merge_base(repo, "HEAD", target_sha)?;
    let added = crate::git::scratch::added(repo, &merge_base, "HEAD")?;
    for path in &conflicts {
        if !added.iter().any(|candidate| candidate == path)
            || path_exists_in_tree(repo, target_sha, path)?
        {
            return Ok(false);
        }
    }
    crate::git::scratch::untrack(repo, &conflicts, &|_| {})?;
    progress.status("Completing merge after dropping branch-added scratch conflicts...");
    Ok(continue_merge(repo, None)?.success)
}

fn path_exists_in_tree(repo: &Path, rev: &str, path: &str) -> OpsResult<bool> {
    let spec = format!("{rev}:{path}");
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "-e", &spec])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    Ok(status.success())
}

fn finish_sync(
    repo: &Path,
    operation: SyncOperation,
    expected: &SyncExpectation,
    push: bool,
) -> OpsResult<SyncVerification> {
    let verification = verify_sync(repo, operation.owner(), expected)?;
    if !expected.stacked {
        crate::ops::task::validate_task_pr_range_for_integration(
            repo,
            &operation.owner().target_ref,
            &verification.target_sha,
        )?;
    }
    if push {
        // Sync owns a force-push path rather than the ordinary commit helper,
        // but it must cross the same Task settlement fence first.
        let _mutation = crate::ops::task::lock_task_pr_mutation(repo)?;
        crate::ops::task::clear_task_pr_merge_before_head_mutation(repo, false, &|_| {})?;
        push_synced_branch(repo, &verification.branch, &verification.head)?;
        crate::ops::commit::verify_remote_branch_head(
            repo,
            &verification.branch,
            &verification.head,
        )?;
    }
    record_control_task_state(repo, operation.owner())?;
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
        crate::ops::scratch::clear_for_delivery(repo, target_sha)?;
    }
    Ok(SyncVerification {
        branch: owner.branch.clone(),
        head: rev_parse(repo, "HEAD")?,
        target_sha: target_sha.to_string(),
        unique_commits: count_unique_commits(repo, target_sha)?,
    })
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

fn record_control_task_state(repo: &Path, owner: &GitOperationOwner) -> OpsResult<()> {
    let Some(target_sha) = owner.target_sha.as_deref() else {
        return Ok(());
    };
    let default = get_default_branch(repo)?;
    let onto_default = owner.target_ref == default
        || owner.target_ref == format!("origin/{default}")
        || owner.target_ref == crate::git::default_branch_upstream(repo, &default)?;
    if let Some(stacked) = crate::ops::task::task_stack(repo)? {
        let clear_parent =
            stacked.parent == crate::ops::task::StackParentPr::Merged || onto_default;
        if clear_parent {
            let _mutation = crate::ops::task::lock_task_pr_mutation(repo)?;
            crate::ops::task::clear_task_pr_merge_before_head_mutation(repo, false, &|_| {})?;
        }
        crate::ops::task::record_stack_sync(&stacked, target_sha, clear_parent)?;
    } else {
        crate::ops::task::record_task_pr_range_after_integration(
            repo,
            &owner.target_ref,
            target_sha,
        )?;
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

fn push_synced_branch(repo: &Path, branch: &str, expected_head: &str) -> OpsResult<()> {
    let reference = format!("refs/heads/{branch}");
    let remote = git(repo, &["ls-remote", "--heads", "origin", &reference])?;
    if remote.split_whitespace().next() == Some(expected_head) {
        return Ok(());
    }
    let lease = if remote.trim().is_empty() {
        // Deletion leaves a stale tracking ref. Require absence atomically so a
        // concurrently recreated branch cannot be overwritten.
        format!("--force-with-lease={reference}:")
    } else {
        "--force-with-lease".to_string()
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
            &reference,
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
    let base = crate::git::merge_base(repo, "HEAD", &plan.base_ref)?;
    let added = crate::git::scratch::added(repo, &base, "HEAD")?;
    let notes = added
        .iter()
        .filter_map(|path| {
            let file = repo.join(path);
            match std::fs::read(&file) {
                Ok(bytes) => Some(Ok((file, bytes))),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => Some(Err(error)),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    progress.status(&format!(
        "Resetting {} to {} while preserving local edits...",
        plan.branch, plan.base_ref
    ));
    git(repo, &["reset", "--keep", &plan.base_ref])?;
    for (file, bytes) in notes {
        // Do not overwrite content introduced by the target branch.
        if !file.exists() {
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(file, bytes)?;
        }
    }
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
    // misclassifying a scratch-only branch as clean_authored.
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
        || path.starts_with(Path::new(".lf/graphs"))
        || path == Path::new(".lf/config.yaml")
}

pub fn sync_class_name(class: &SyncClass) -> &'static str {
    match class {
        SyncClass::StaleEmpty => "stale_empty",
        SyncClass::ScratchOnly => "scratch_only",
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
        let persistent = crate::git::worktrees::ensure_agent_worktree(
            repo.path(),
            crate::git::worktrees::WorktreeSegment::parse("repo").unwrap(),
        )
        .unwrap();
        std::fs::write(persistent.path.join("memory.md"), "accepted\n").unwrap();
        crate::ops::commit_selected(&persistent.path, &["memory.md".into()], Some("Memory"))
            .unwrap();
        std::fs::create_dir_all(persistent.path.join("scratch")).unwrap();
        std::fs::write(persistent.path.join("scratch/plan.md"), "private\n").unwrap();

        // Unmerged commits: the checkout is left alone.
        let before = git(&persistent.path, &["rev-parse", "HEAD"]);
        assert!(!restart_landed_branch(&persistent.path).unwrap());
        assert_eq!(git(&persistent.path, &["rev-parse", "HEAD"]), before);

        git(repo.path(), &["merge", "--squash", &persistent.branch]);
        repo.commit("Merged document PR");
        repo.push();
        std::fs::write(persistent.path.join("memory.md"), "followup\n").unwrap();

        assert!(restart_landed_branch(&persistent.path).unwrap());
        assert_eq!(
            git(&persistent.path, &["rev-parse", "HEAD"]),
            git(&persistent.path, &["rev-parse", "origin/main"])
        );
        assert_eq!(
            std::fs::read_to_string(persistent.path.join("memory.md")).unwrap(),
            "followup\n"
        );
        assert!(persistent.path.join("scratch/plan.md").exists());
    }

    #[test]
    fn commits_made_after_the_merged_push_move_onto_main() {
        let repo = loopflow_test_support::TestRepo::new();
        let persistent = crate::git::worktrees::ensure_agent_worktree(
            repo.path(),
            crate::git::worktrees::WorktreeSegment::parse("repo").unwrap(),
        )
        .unwrap();
        std::fs::write(persistent.path.join("memory.md"), "accepted\n").unwrap();
        crate::ops::commit_selected(&persistent.path, &["memory.md".into()], Some("Memory"))
            .unwrap();
        git(&persistent.path, &["push", "origin", &persistent.branch]);
        std::fs::write(persistent.path.join("later.md"), "unpublished\n").unwrap();
        crate::ops::commit_selected(&persistent.path, &["later.md".into()], Some("Later")).unwrap();
        git(
            repo.path(),
            &["merge", "--squash", &format!("{}~1", persistent.branch)],
        );
        repo.commit("Merged document PR");
        repo.push();
        std::fs::write(persistent.path.join("memory.md"), "local edit\n").unwrap();
        git(&persistent.path, &["add", "memory.md"]);
        std::fs::write(persistent.path.join("memory.md"), "later local edit\n").unwrap();
        let staged = git(&persistent.path, &["diff", "--cached"]);
        let unstaged = git(&persistent.path, &["diff"]);

        assert!(restart_landed_branch(&persistent.path).unwrap());
        assert_eq!(git(&persistent.path, &["diff", "--cached"]), staged);
        assert_eq!(git(&persistent.path, &["diff"]), unstaged);
        assert_eq!(
            git(
                &persistent.path,
                &["log", "--format=%s", "origin/main..HEAD"]
            ),
            "Later\n"
        );
        assert_eq!(
            git(&persistent.path, &["show", "HEAD:later.md"]),
            "unpublished\n"
        );
        assert_eq!(
            std::fs::read_to_string(persistent.path.join("memory.md")).unwrap(),
            "later local edit\n"
        );
    }

    #[test]
    fn unpublished_merge_results_survive_persistent_restart() {
        let repo = loopflow_test_support::TestRepo::new();
        let persistent = crate::git::worktrees::ensure_agent_worktree(
            repo.path(),
            crate::git::worktrees::WorktreeSegment::parse("repo").unwrap(),
        )
        .unwrap();
        std::fs::write(persistent.path.join("memory.md"), "accepted\n").unwrap();
        crate::ops::commit_selected(&persistent.path, &["memory.md".into()], Some("Memory"))
            .unwrap();
        git(&persistent.path, &["push", "origin", &persistent.branch]);
        let pushed = git(&persistent.path, &["rev-parse", "HEAD"]);

        git(&persistent.path, &["checkout", "-b", "side"]);
        std::fs::write(persistent.path.join("side.md"), "incoming\n").unwrap();
        git(&persistent.path, &["add", "side.md"]);
        git(&persistent.path, &["commit", "-m", "Side document"]);
        git(&persistent.path, &["checkout", &persistent.branch]);
        git(
            &persistent.path,
            &["merge", "--no-ff", "--no-commit", "side"],
        );
        std::fs::write(persistent.path.join("side.md"), "resolved in merge\n").unwrap();
        std::fs::write(
            persistent.path.join("resolution.md"),
            "merge-only decision\n",
        )
        .unwrap();
        git(&persistent.path, &["add", "."]);
        git(&persistent.path, &["commit", "-m", "Resolve documents"]);
        let tree = git(&persistent.path, &["rev-parse", "HEAD^{tree}"]);

        git(repo.path(), &["merge", "--squash", pushed.trim()]);
        repo.commit("Merged document PR");
        std::fs::write(repo.path().join("upstream.md"), "new upstream\n").unwrap();
        repo.stage_all();
        repo.commit("Upstream document");
        repo.push();
        std::fs::create_dir_all(persistent.path.join("scratch")).unwrap();
        std::fs::write(persistent.path.join("scratch/plan.md"), "local plan\n").unwrap();

        assert!(restart_landed_branch(&persistent.path).unwrap());
        assert_eq!(
            git(&persistent.path, &["show", "HEAD:side.md"]),
            "resolved in merge\n"
        );
        assert_eq!(
            git(&persistent.path, &["show", "HEAD:resolution.md"]),
            "merge-only decision\n"
        );
        assert_eq!(
            git(&persistent.path, &["show", "HEAD:upstream.md"]),
            "new upstream\n"
        );
        assert_eq!(
            git(
                &persistent.path,
                &["diff", "--name-only", tree.trim(), "HEAD"]
            ),
            "upstream.md\n"
        );
        assert_eq!(
            std::fs::read_to_string(persistent.path.join("scratch/plan.md")).unwrap(),
            "local plan\n"
        );
    }

    #[test]
    fn persistent_commit_after_merge_starts_from_main() {
        for selected in [true, false] {
            let repo = loopflow_test_support::TestRepo::new();
            let persistent = crate::git::worktrees::ensure_agent_worktree(
                repo.path(),
                crate::git::worktrees::WorktreeSegment::parse("repo").unwrap(),
            )
            .unwrap();
            std::fs::write(persistent.path.join("memory.md"), "accepted\n").unwrap();
            crate::ops::commit_selected(&persistent.path, &["memory.md".into()], Some("Memory"))
                .unwrap();
            git(repo.path(), &["merge", "--squash", &persistent.branch]);
            repo.commit("Merged document PR");
            repo.push();

            // No sync and no settled landing: the next commit notices by itself.
            std::fs::write(persistent.path.join("memory.md"), "followup\n").unwrap();
            if selected {
                crate::ops::commit_selected(
                    &persistent.path,
                    &["memory.md".into()],
                    Some("Followup"),
                )
                .unwrap();
            } else {
                git(&persistent.path, &["add", "memory.md"]);
                crate::ops::commit_workflow(
                    &persistent.path,
                    &crate::ops::CommitOptions {
                        message: Some("Followup"),
                        ..crate::ops::CommitOptions::for_task("commit")
                    },
                    &crate::ops::NullProgress,
                    &|_| {},
                )
                .unwrap();
            }
            assert_eq!(
                git(
                    &persistent.path,
                    &["rev-list", "--count", "origin/main..HEAD"]
                )
                .trim(),
                "1"
            );
            assert_eq!(
                git(&persistent.path, &["show", "HEAD:memory.md"]),
                "followup\n"
            );
        }
    }

    #[test]
    fn delivery_keeps_scratch_and_stops_when_binary_conflict_exists() {
        let repo = loopflow_test_support::TestRepo::new();
        repo.create_file("scratch/.gitkeep", "");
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
