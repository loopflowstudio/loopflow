//! Scratch follows the branch diff: existing files are repository content.
use std::path::Path;
use std::process::Command;

use crate::error::GitError;
use crate::git::{ensure_scratch_excluded, git_stdout, git_stdout_inheriting, merge_base};

pub fn base(repo: &Path) -> Result<String, GitError> {
    let target = crate::git::integration_base(repo)?;
    merge_base(repo, "HEAD", &target)
}

/// Renames retain existing content; .gitkeep is never a disposable note.
pub fn added(repo: &Path, base: &str, tree: &str) -> Result<Vec<String>, GitError> {
    let paths = git_stdout(
        repo,
        &[
            "diff",
            "--name-only",
            "--diff-filter=A",
            "--find-renames",
            "-z",
            base,
            tree,
        ],
    )?;
    Ok(paths
        .split('\0')
        // Detect renames across the whole tree before selecting scratch paths.
        .filter(|path| path.starts_with("scratch/") && *path != "scratch/.gitkeep")
        .map(str::to_owned)
        .collect())
}

pub(crate) fn untrack(
    repo: &Path,
    paths: &[&str],
    inherit: &impl Fn(&mut Command),
) -> Result<(), GitError> {
    ensure_scratch_excluded(repo)?;
    let mut args = vec!["--literal-pathspecs", "rm", "--cached", "-f", "--"];
    args.extend_from_slice(paths);
    git_stdout_inheriting(repo, &args, inherit)?;
    Ok(())
}
