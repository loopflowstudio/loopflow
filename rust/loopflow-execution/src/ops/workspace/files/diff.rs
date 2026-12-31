use super::{validate_workspace_relative_path, MAX_FILE_BYTES};
use crate::ops::util::{git_output_bytes, git_paths};
use crate::ops::{OpsError, OpsResult};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug)]
pub struct CheckoutDiff {
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

impl CheckoutDiff {
    pub(in crate::ops) fn from_bytes(bytes: &[u8]) -> Self {
        let truncated = bytes.len() > MAX_FILE_BYTES;
        let patch = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_FILE_BYTES)]).into_owned();
        // Git's binary markers start a line; patch content is always prefixed.
        let binary = patch
            .lines()
            .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch");
        Self {
            patch,
            binary,
            truncated,
        }
    }
}

/// Compare a checkout-relative file with its version at `base_commit`.
pub fn checkout_file_diff(
    worktree: &Path,
    base_commit: &str,
    path: &str,
) -> OpsResult<CheckoutDiff> {
    let relative = validate_workspace_relative_path(path)?;
    CheckoutComparison {
        worktree,
        base_commit,
        head_commit: None,
    }
    .diff(Some(&relative))
}

#[derive(Debug, Clone, Copy)]
pub(in crate::ops) struct CheckoutComparison<'a> {
    pub worktree: &'a Path,
    pub base_commit: &'a str,
    /// None includes the index, working tree and untracked files.
    pub head_commit: Option<&'a str>,
}

/// Patch flags pinned against Machine configuration (`color.diff`, external
/// drivers, `diff.noprefix`, `diff.mnemonicPrefix`), so the counts and the Diff
/// read the same patch.
const PINNED_PATCH_FLAGS: [&str; 4] = [
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

impl<'a> CheckoutComparison<'a> {
    /// `git diff` over the comparison, renames found whatever `diff.renames` says.
    /// Pathspecs follow.
    pub(in crate::ops) fn diff_args(self) -> Vec<&'a str> {
        let mut args = vec!["diff", "--find-renames"];
        args.extend(PINNED_PATCH_FLAGS);
        args.push(self.base_commit);
        args.extend(self.head_commit);
        args.push("--");
        args
    }

    pub(in crate::ops) fn net_changed_paths(self) -> OpsResult<BTreeMap<String, Option<String>>> {
        let mut args = vec![
            "diff",
            "--name-status",
            "--no-ext-diff",
            "--find-renames",
            "-z",
            self.base_commit,
        ];
        args.extend(self.head_commit);
        args.push("--");
        let mut entries = git_paths(self.worktree, &args)?.into_iter();
        let mut paths = BTreeMap::new();
        while let Some(status) = entries.next() {
            let source = entries
                .next()
                .ok_or_else(|| OpsError::message("Missing Git path"))?;
            if status.starts_with('R') || status.starts_with('C') {
                let destination = entries
                    .next()
                    .ok_or_else(|| OpsError::message("Missing Git rename destination"))?;
                paths.insert(destination, Some(source));
            } else {
                paths.insert(source, None);
            }
        }
        Ok(paths)
    }

    pub(in crate::ops) fn diff(self, relative: Option<&str>) -> OpsResult<CheckoutDiff> {
        let old_path = match relative {
            Some(path) => self.net_changed_paths()?.remove(path).flatten(),
            None => None,
        };
        let mut args = self.diff_args();
        // Both sides of a rename are needed for Git to preserve its identity.
        if let Some(old) = &old_path {
            args.push(old);
        }
        if let Some(path) = relative {
            args.push(path);
        }
        let mut patch = git_output_bytes(self.worktree, &args)?;
        let untracked = if self.head_commit.is_none() {
            git_paths(
                self.worktree,
                &["ls-files", "--others", "--exclude-standard", "-z"],
            )?
        } else {
            Vec::new()
        };
        let include_untracked = untracked
            .into_iter()
            .filter(|candidate| relative.is_none_or(|path| path == candidate));
        for path in include_untracked {
            let output = crate::observe::git(
                self.worktree,
                &[
                    &["diff", "--no-index"][..],
                    &PINNED_PATCH_FLAGS,
                    &["--", "/dev/null", &path],
                ]
                .concat(),
            )
            .map_err(|error| {
                OpsError::message(format!("failed to diff untracked file {path}: {error}"))
            })?;
            if !output.status.success() && output.status.code() != Some(1) {
                return Err(OpsError::message(format!(
                    "failed to diff untracked file {path}: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            patch.extend_from_slice(&output.stdout);
        }
        Ok(CheckoutDiff::from_bytes(&patch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::util::git_output;

    #[test]
    fn checkout_file_diff_preserves_renames_and_includes_untracked_files() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let git = |args: &[&str]| git_output(root, args).unwrap();
        git(&["init", "-q"]);
        std::fs::write(root.join("before"), "original\n").unwrap();
        std::fs::write(root.join("stable"), "unchanged\n").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "base",
        ]);
        git(&["mv", "before", "after"]);
        std::fs::write(root.join("new"), "untracked\n").unwrap();

        let diff = |path| checkout_file_diff(root, "HEAD", path);
        let renamed = diff("after").unwrap();
        assert!(renamed
            .patch
            .contains("rename from before\nrename to after"));
        let added = diff("new").unwrap();
        assert!(added.patch.contains("--- /dev/null\n+++ b/new"));
        assert!(added.patch.contains("+untracked"));
        assert!(diff("stable").unwrap().patch.is_empty());
        assert!(diff("../x").is_err());
    }

    #[test]
    fn binary_markers_must_start_a_line() {
        assert!(CheckoutDiff::from_bytes(b"Binary files a/x and b/x differ\n").binary);
        assert!(CheckoutDiff::from_bytes(b"GIT binary patch\n").binary);
        assert!(!CheckoutDiff::from_bytes(b"+Binary files differ\n").binary);
    }

    #[test]
    fn truncation_only_applies_past_the_limit() {
        let bytes = vec![b'x'; MAX_FILE_BYTES + 1];
        assert!(!CheckoutDiff::from_bytes(&bytes[..MAX_FILE_BYTES]).truncated);
        let diff = CheckoutDiff::from_bytes(&bytes);
        assert!(diff.truncated);
        assert_eq!(diff.patch.len(), MAX_FILE_BYTES);
    }
}
