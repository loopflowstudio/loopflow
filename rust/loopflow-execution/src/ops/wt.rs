//! Checkout and branch deletion, shared by Task and PR abandonment.
use std::path::{Path, PathBuf};
use std::process::Command;

use loopflow_model::contract::RetirementCause;

use crate::error::GitError;
use crate::git::scratch;
use crate::git::worktrees::{
    github_repo_nwo, list_porcelain, main_repo_root, sibling_worktree_name,
};
use crate::git::{
    acquire_worktree_lease, delete_local_branch_at, get_default_branch, is_clean, ref_exists,
    ref_tip, worktree_remove_owned,
};
use crate::ops::{OpsError, OpsResult, Progress};

#[derive(Debug)]
pub(crate) struct BranchDeletion {
    pub repo: PathBuf,
    pub branch: String,
    worktree: Option<PathBuf>,
    remote_head: Option<String>,
    local_head: Option<String>,
    scratch: Option<scratch::Retirement>,
    force: bool,
}

pub(super) const CHANGED_CHECKOUT: &str = "Checkout or branch changed after the Work ended.";
pub(super) const INCOMPLETE_PR: &str = "Checkout was kept because its PR state is incomplete.";

fn removal_advice(detail: &str, argv: &[&str]) -> OpsError {
    let command =
        shlex::try_join(argv.iter().copied()).expect("Git paths and refs cannot contain NUL");
    OpsError::retained(
        RetirementCause::UnsettledDelivery,
        format!("{detail} Remove it: {command}"),
    )
}

/// A later writer may have recreated the directory. Git discovery would
/// mistake it for a checkout if an ancestor happens to be a repository.
pub(super) fn has_git_entry(checkout: &Path) -> std::io::Result<bool> {
    checkout.join(".git").try_exists()
}

pub(super) fn not_a_repository(error: &GitError) -> bool {
    matches!(error, GitError::CommandFailed { stderr, .. } if stderr.contains("not a git repository"))
}

pub(super) fn non_git_checkout(checkout: &Path) -> OpsError {
    OpsError::retained(
        RetirementCause::UnsettledDelivery,
        format!("Checkout removal did not finish. Inspect {}, save anything needed, then delete the directory.", checkout.display()),
    )
}

fn mismatched_checkout(checkout: &Path) -> OpsError {
    // symbolic-ref also fails for a detached HEAD. Only a working checkout
    // can run the removal command below.
    match crate::git::absolute_git_dir(checkout) {
        Ok(_) => removal_advice(
            "Checkout no longer matches its branch. Save any work first.",
            &[
                "git",
                "-C",
                &checkout.to_string_lossy(),
                "worktree",
                "remove",
                ".",
            ],
        ),
        Err(error) if not_a_repository(&error) => non_git_checkout(checkout),
        Err(error) => error.into(),
    }
}

pub(super) fn retained_delivery(checkout: &Path, branch: &str, detail: &str) -> OpsError {
    // A PR-less hold can precede prepare_delete. A branch selector alone can
    // delete both refs while leaving a detached checkout in place.
    let path = checkout.to_string_lossy();
    match crate::git::current_branch(checkout) {
        Ok(Some(current)) if current == branch => {
            removal_advice(detail, &["lf", "--cwd", &path, "worktree", "rm", branch])
        }
        Ok(_) => mismatched_checkout(checkout),
        Err(error) => error.into(),
    }
}

impl BranchDeletion {
    pub(crate) fn require_checkout(&self, branch: &str, checkout: &Path) -> OpsResult<()> {
        let changed = match self.worktree.as_deref() {
            Some(path) => match checkout.canonicalize() {
                Ok(resolved) => path != resolved,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => path != checkout,
                Err(error) => return Err(error.into()),
            },
            None => has_git_entry(checkout)?,
        };
        if self.branch != branch || changed {
            return Err(mismatched_checkout(checkout));
        }
        Ok(())
    }

    fn require_merged_head(&self, merged_head: &str, checkout: &Path) -> OpsResult<()> {
        if [&self.local_head, &self.remote_head]
            .into_iter()
            .flatten()
            .any(|head| head != merged_head)
        {
            return Err(retained_delivery(
                checkout,
                &self.branch,
                &format!(
                    "{} has commits its merged PR does not. Save them before removing the checkout.",
                    self.branch
                ),
            ));
        }
        Ok(())
    }
}

fn git(repo: &Path, args: &[&str]) -> OpsResult<String> {
    run("git", repo, args)
}

fn gh(repo: &Path, args: &[&str]) -> OpsResult<String> {
    run("gh", repo, args)
}

fn run(program: &str, repo: &Path, args: &[&str]) -> OpsResult<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(repo)
        .output()?;
    if !output.status.success() {
        return Err(OpsError::Message(format!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(crate) fn prepare_delete(
    repo: &Path,
    selector: &str,
    force: bool,
) -> OpsResult<BranchDeletion> {
    let repo = main_repo_root(repo)?;
    let matches = list_porcelain(&repo)?
        .into_iter()
        .filter(|(path, branch)| {
            branch.as_deref() == Some(selector)
                || path.to_string_lossy() == selector
                || sibling_worktree_name(path).as_deref() == Some(selector)
                || path.file_name().is_some_and(|name| name == selector)
        })
        .collect::<Vec<_>>();
    if matches.len() > 1 {
        return Err(OpsError::Message(format!(
            "multiple worktrees match {selector:?}; use the full branch"
        )));
    }
    let worktree = matches.into_iter().next();
    let branch = match &worktree {
        Some((_, branch)) => branch
            .clone()
            .ok_or_else(|| OpsError::Message("detached checkout has no branch to delete".into()))?,
        None => selector.to_string(),
    };
    git(
        &repo,
        &["check-ref-format", &format!("refs/heads/{branch}")],
    )?;
    if branch == get_default_branch(&repo)?
        || worktree.as_ref().is_some_and(|(path, _)| *path == repo)
    {
        return Err(OpsError::Message(
            "cannot delete the primary checkout or default branch".into(),
        ));
    }
    if let Some((path, _)) = &worktree {
        crate::git::worktrees::require_no_running_session(path, &[])?;
        if path.try_exists()? && !force && !is_clean(path)? {
            return Err(OpsError::retained(
                RetirementCause::UncommittedChanges,
                "worktree has uncommitted changes; use --force to discard them",
            ));
        }
    }
    let head_ref = format!("refs/heads/{branch}");
    let scratch_ref = scratch::reference(&branch);
    let remote_refs = if crate::git::has_origin(&repo)? {
        git(
            &repo,
            &["ls-remote", "--refs", "origin", &head_ref, &scratch_ref],
        )?
    } else {
        String::new()
    };
    let remote_tip = |reference| {
        remote_refs
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == reference)
            .map(|(tip, _)| tip.to_owned())
    };
    let remote_head = remote_tip(head_ref.as_str());
    let remote_scratch = remote_tip(scratch_ref.as_str());
    Ok(BranchDeletion {
        local_head: ref_tip(&repo, &head_ref)?,
        scratch: Some(scratch::Retirement::observe(&repo, &branch, remote_scratch)),
        repo,
        branch,
        worktree: worktree.map(|(path, _)| path),
        remote_head,
        force,
    })
}

/// Retire only a checkout whose exact local tip is already on origin.
pub(crate) fn release_checkout(repo: &Path, branch: &str, checkout: &Path) -> OpsResult<()> {
    let mut deletion = prepare_delete(repo, branch, false)?;
    deletion.require_checkout(branch, checkout)?;
    if deletion.local_head.is_some() && deletion.local_head != deletion.remote_head {
        return Err(OpsError::Message(format!(
            "origin/{branch} does not match the local head; retained checkout"
        )));
    }
    deletion.remote_head = None;
    deletion.scratch = None;
    apply_delete(deletion, &super::NullProgress)
}

/// Delete exactly the branch copies observed at these heads, with no checkout.
/// A `None` copy is left alone; a copy that moved is retained.
pub(crate) fn branch_copies_at(
    repo: &Path,
    branch: &str,
    remote_head: Option<String>,
    local_head: Option<String>,
) -> BranchDeletion {
    BranchDeletion {
        repo: repo.to_path_buf(),
        branch: branch.to_string(),
        worktree: None,
        remote_head,
        local_head,
        scratch: None,
        force: false,
    }
}

/// Completed Task retirement may discard files, while retaining the landed
/// head checks and exact checkout identity of the ordinary deletion path.
pub(crate) fn prepare_task_retirement(
    repo: &Path,
    branch: &str,
    merged_head: &str,
    checkout: &Path,
) -> OpsResult<BranchDeletion> {
    let deletion = prepare_delete(repo, branch, true)?;
    deletion.require_checkout(branch, checkout)?;
    deletion.require_merged_head(merged_head, checkout)?;
    if checkout.try_exists()? && crate::git::worktrees::is_persistent_worktree(checkout)? {
        return Err(OpsError::retained(
            RetirementCause::Persistent,
            "Retained persistent checkout",
        ));
    }
    Ok(deletion)
}

pub(crate) fn apply_delete(deletion: BranchDeletion, progress: &impl Progress) -> OpsResult<()> {
    let BranchDeletion {
        repo,
        branch,
        worktree,
        remote_head,
        local_head,
        scratch,
        force,
    } = deletion;
    let lease = worktree
        .as_ref()
        .map(|path| acquire_worktree_lease(&repo, path, "branch deletion"))
        .transpose()?;
    let current_head = ref_tip(&repo, &format!("refs/heads/{branch}"))?;
    if local_head.is_some() && current_head != local_head {
        return Err(match &worktree {
            Some(path) => retained_delivery(path, &branch, CHANGED_CHECKOUT),
            None => OpsError::message(format!("Local branch {branch} changed during deletion.")),
        });
    }
    if let Some(path) = &worktree {
        if path.try_exists()? && !force && !is_clean(path)? {
            return Err(OpsError::retained(
                RetirementCause::UncommittedChanges,
                "worktree changed during deletion; retained its branches",
            ));
        }
    }
    if let Some(head) = remote_head {
        if let Some(path) = &worktree {
            crate::git::worktrees::require_no_running_session(path, &[])?;
        }
        retarget_dependents(&repo, &branch, progress)?;
        progress.status("Deleting remote branch...");
        // A changed remote is new work, not permission to delete it on this retry.
        git(
            &repo,
            &[
                "push",
                &format!("--force-with-lease=refs/heads/{branch}:{head}"),
                "origin",
                &format!(":refs/heads/{branch}"),
            ],
        )?;
    }
    if let Some(path) = worktree {
        // A Session can start during the push without taking the worktree lease.
        crate::git::worktrees::require_no_running_session(&path, &[])?;
        progress.status("Removing worktree...");
        worktree_remove_owned(
            &repo,
            &path,
            force,
            lease.as_ref().expect("worktree has a deletion lease"),
        )?;
    }
    // A branch absent when observed and created since is new work.
    if let Some(head) = local_head {
        if ref_exists(&repo, &format!("refs/heads/{branch}"))? {
            delete_local_branch_at(&repo, &branch, &head)?;
        }
    }
    if let Some(scratch) = scratch {
        scratch.delete(&repo);
    }
    Ok(())
}

/// Point open PRs based on `branch` at the default branch. GitHub closes a PR
/// whose base branch is deleted, so a stacked PR must move before its base goes.
fn retarget_dependents(repo: &Path, branch: &str, progress: &impl Progress) -> OpsResult<()> {
    if github_repo_nwo(repo).is_none() {
        return Ok(());
    }
    let listed = gh(
        repo,
        &[
            "pr", "list", "--state", "open", "--base", branch, "--limit", "1000", "--json",
            "number",
        ],
    )?;
    let dependents: Vec<serde_json::Value> = serde_json::from_str(&listed)
        .map_err(|error| OpsError::Message(format!("gh pr list --base {branch}: {error}")))?;
    let default_branch = get_default_branch(repo)?;
    for number in dependents.iter().filter_map(|pull| pull["number"].as_u64()) {
        progress.status(&format!(
            "Retargeting PR #{number} onto {default_branch}..."
        ));
        gh(
            repo,
            &["pr", "edit", &number.to_string(), "--base", &default_branch],
        )?;
    }
    Ok(())
}

pub fn delete_worktree(
    repo: &Path,
    selector: &str,
    force: bool,
    progress: &impl Progress,
) -> OpsResult<()> {
    let deletion = prepare_delete(repo, selector, force)?;
    super::task::notice_retained_task(&deletion.repo, &deletion.branch, progress)?;
    progress
        .status("Use lf task abandon to abandon the Task, or gh pr close to close only its PR.");
    let paths = deletion.worktree.as_slice();
    let workspaces = loopflow_storage::sqlite::workspaces::read_workspaces_at(
        &crate::store::database_path_from_env()?,
        paths,
    )
    .map_err(super::task::task_error)?;
    apply_delete(deletion, progress)?;
    super::workspace::end_removed_workspaces(workspaces.into_values().map(|workspace| workspace.id))
}

#[cfg(test)]
mod tests {
    use super::{apply_delete, git, prepare_delete};
    use crate::ops::NullProgress;
    use loopflow_test_support::TestRepo;

    #[test]
    fn completed_task_retirement_discards_files_but_preserves_new_commits_and_primary() {
        let fixture = TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let checkout = directory.path().join("task");
        git(
            fixture.path(),
            &[
                "worktree",
                "add",
                "-b",
                "completed",
                checkout.to_str().unwrap(),
            ],
        )
        .unwrap();
        let merged = git(&checkout, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(checkout.join("untracked"), "discard at completion").unwrap();
        assert!(prepare_delete(fixture.path(), "completed", false).is_err());
        let deletion =
            super::prepare_task_retirement(fixture.path(), "completed", &merged, &checkout)
                .unwrap();
        git(&checkout, &["add", "untracked"]).unwrap();
        git(&checkout, &["commit", "-m", "new committed work"]).unwrap();
        assert!(apply_delete(deletion, &NullProgress).is_err());
        assert!(
            super::prepare_task_retirement(fixture.path(), "completed", &merged, &checkout)
                .is_err()
        );
        assert!(checkout.exists());
        git(&checkout, &["reset", "--hard", &merged]).unwrap();
        std::fs::write(checkout.join("untracked"), "discard at completion").unwrap();
        git(
            &checkout,
            &["config", "branch.completed.loopflow-persistent", "true"],
        )
        .unwrap();
        assert!(
            super::prepare_task_retirement(fixture.path(), "completed", &merged, &checkout)
                .is_err()
        );
        git(
            &checkout,
            &["config", "--unset", "branch.completed.loopflow-persistent"],
        )
        .unwrap();
        apply_delete(
            super::prepare_task_retirement(fixture.path(), "completed", &merged, &checkout)
                .unwrap(),
            &NullProgress,
        )
        .unwrap();
        assert!(!checkout.exists());
        assert!(fixture.path().exists());
        let primary = git(fixture.path(), &["branch", "--show-current"]).unwrap();
        assert!(
            super::prepare_task_retirement(fixture.path(), &primary, &merged, fixture.path())
                .is_err()
        );
    }

    #[test]
    fn deletion_removes_checkout_and_both_branches_and_retries_without_a_checkout() {
        let fixture = TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let checkout = directory.path().join("work");
        git(
            fixture.path(),
            &[
                "worktree",
                "add",
                "-b",
                "cancel-me",
                checkout.to_str().unwrap(),
            ],
        )
        .unwrap();
        git(fixture.path(), &["push", "origin", "cancel-me"]).unwrap();
        let deletion = prepare_delete(&checkout, "cancel-me", false).unwrap();
        apply_delete(deletion, &NullProgress).unwrap();
        assert!(!checkout.exists());
        assert!(git(fixture.path(), &["branch", "--list", "cancel-me"])
            .unwrap()
            .is_empty());
        assert!(git(
            fixture.path(),
            &["ls-remote", "--heads", "origin", "refs/heads/cancel-me"]
        )
        .unwrap()
        .is_empty());
        // A log writer recreating the directory does not change which
        // branch an abandonment retry can delete.
        std::fs::create_dir(&checkout).unwrap();
        let log = checkout.join("job.log");
        std::fs::write(&log, "keep").unwrap();
        let retry = prepare_delete(fixture.path(), "cancel-me", false).unwrap();
        retry.require_checkout("cancel-me", &checkout).unwrap();
        apply_delete(retry, &NullProgress).unwrap();
        assert_eq!(std::fs::read_to_string(log).unwrap(), "keep");
    }

    #[test]
    fn deletion_preserves_dirty_primary_and_changed_remote_work() {
        let fixture = TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let checkout = directory.path().join("work");
        git(
            fixture.path(),
            &[
                "worktree",
                "add",
                "-b",
                "cancel-me",
                checkout.to_str().unwrap(),
            ],
        )
        .unwrap();
        git(fixture.path(), &["push", "origin", "cancel-me"]).unwrap();
        std::fs::write(checkout.join("draft"), "keep me").unwrap();
        assert!(prepare_delete(fixture.path(), "cancel-me", false).is_err());
        assert!(prepare_delete(fixture.path(), "main", true).is_err());
        assert_eq!(
            std::fs::read_to_string(checkout.join("draft")).unwrap(),
            "keep me"
        );
        let deletion = prepare_delete(fixture.path(), "cancel-me", true).unwrap();
        git(&checkout, &["add", "draft"]).unwrap();
        git(&checkout, &["commit", "-m", "new work"]).unwrap();
        git(&checkout, &["push", "origin", "cancel-me"]).unwrap();
        assert!(apply_delete(deletion, &NullProgress).is_err());
        assert!(checkout.join("draft").exists());
        assert!(!git(
            fixture.path(),
            &["ls-remote", "--heads", "origin", "refs/heads/cancel-me"]
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn explicit_force_deletion_discards_uncommitted_files() {
        let fixture = TestRepo::new();
        let path = fixture.create_named_worktree("discard");
        std::fs::write(path.join("draft"), "deliberately discarded").unwrap();
        assert!(prepare_delete(fixture.path(), "discard", false).is_err());
        apply_delete(
            prepare_delete(fixture.path(), "discard", true).unwrap(),
            &NullProgress,
        )
        .unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn deletion_recovers_a_missing_directory_with_retained_git_registration() {
        let fixture = TestRepo::new();
        let directory = tempfile::tempdir().unwrap();
        let checkout = directory.path().join("work");
        git(
            fixture.path(),
            &[
                "worktree",
                "add",
                "-b",
                "missing-checkout",
                checkout.to_str().unwrap(),
            ],
        )
        .unwrap();
        git(fixture.path(), &["push", "origin", "missing-checkout"]).unwrap();
        std::fs::remove_dir_all(&checkout).unwrap();

        apply_delete(
            prepare_delete(fixture.path(), "missing-checkout", false).unwrap(),
            &NullProgress,
        )
        .unwrap();

        assert!(
            git(fixture.path(), &["branch", "--list", "missing-checkout"])
                .unwrap()
                .is_empty()
        );
        assert!(git(
            fixture.path(),
            &[
                "ls-remote",
                "--heads",
                "origin",
                "refs/heads/missing-checkout"
            ]
        )
        .unwrap()
        .is_empty());
        assert!(!git(fixture.path(), &["worktree", "list", "--porcelain"])
            .unwrap()
            .contains("missing-checkout"));
    }
}
