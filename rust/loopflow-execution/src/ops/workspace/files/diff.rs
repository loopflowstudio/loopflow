use super::{resolve_file_base, validate_workspace_relative_path, MAX_FILE_BYTES};
use crate::git::{NON_SOURCE_PATHSPECS, PINNED_PATCH_FLAGS};
use crate::ops::util::{git_output, git_output_bytes, git_paths};
use crate::ops::{OpsError, OpsResult};
use loopflow_storage::sqlite::workspaces::WorkspaceRecord;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::process::Command;

#[derive(Debug)]
pub struct CheckoutDiff {
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

impl CheckoutDiff {
    fn from_bytes(bytes: &[u8]) -> Self {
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
    CheckoutComparison::working_tree(worktree, base_commit).diff(Some(&relative))
}

#[derive(Debug)]
struct CheckoutComparison<'a> {
    worktree: &'a Path,
    base_commit: String,
    /// None includes the index, working tree and untracked files.
    head_commit: Option<String>,
}

impl<'a> CheckoutComparison<'a> {
    fn working_tree(worktree: &'a Path, base_commit: &str) -> Self {
        Self {
            worktree,
            base_commit: base_commit.to_owned(),
            head_commit: None,
        }
    }

    fn resolve(record: &'a WorkspaceRecord, base: &str, head: Option<&str>) -> OpsResult<Self> {
        let resolve =
            |revision: &str| resolve_file_base(&record.path, &record.base_commit, revision);
        Ok(Self {
            worktree: &record.path,
            base_commit: resolve(base)?,
            head_commit: head.map(resolve).transpose()?,
        })
    }

    fn append_diff_targets<'b>(
        &'b self,
        args: &mut Vec<&'b str>,
        old_path: Option<&'b str>,
        path: Option<&'b str>,
    ) {
        args.push(&self.base_commit);
        args.extend(self.head_commit.as_deref());
        args.push("--");
        args.extend(old_path);
        if self.head_commit.is_some() {
            // Match the turn card even when a commit changed tracked Loopflow files.
            args.push(path.unwrap_or("."));
            args.extend(NON_SOURCE_PATHSPECS);
        } else {
            args.extend(path);
        }
    }

    fn net_changed_paths(&self) -> OpsResult<BTreeMap<String, Option<String>>> {
        let mut args = vec![
            "diff",
            "--name-status",
            "--no-ext-diff",
            "--find-renames",
            "-z",
        ];
        self.append_diff_targets(&mut args, None, None);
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

    // Counts need the full tracked patch, before truncation or untracked additions.
    fn tracked_patch(&self, relative: Option<&str>) -> OpsResult<Vec<u8>> {
        let mut args = vec!["diff", "--find-renames"];
        args.extend(PINNED_PATCH_FLAGS);
        // Both sides of a rename are needed for Git to preserve its identity.
        let old_path = match relative {
            Some(path) => self.net_changed_paths()?.remove(path).flatten(),
            None => None,
        };
        self.append_diff_targets(&mut args, old_path.as_deref(), relative);
        git_output_bytes(self.worktree, &args)
    }

    fn untracked(&self) -> OpsResult<Vec<String>> {
        if self.head_commit.is_some() {
            return Ok(Vec::new());
        }
        git_paths(
            self.worktree,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )
    }

    fn diff(&self, relative: Option<&str>) -> OpsResult<CheckoutDiff> {
        self.patch(relative, &self.untracked()?)
    }

    fn patch(&self, relative: Option<&str>, untracked: &[String]) -> OpsResult<CheckoutDiff> {
        let mut patch = self.tracked_patch(relative)?;
        for path in untracked {
            if relative.is_some_and(|selected| selected != path) {
                continue;
            }
            let output = crate::observe::git(
                self.worktree,
                &[
                    &["diff", "--no-index"][..],
                    &PINNED_PATCH_FLAGS,
                    &["--", "/dev/null", path],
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

    fn draft_diff(&self, path: &str, draft: &str) -> OpsResult<CheckoutDiff> {
        if draft.len() > MAX_FILE_BYTES {
            return Err(OpsError::message("Draft exceeds 1 MB"));
        }
        let changes = self.net_changed_paths()?;
        let old_path = changes.get(path).and_then(Option::as_deref).unwrap_or(path);
        let spec = format!("{}:{old_path}", self.base_commit);
        let exists = !git_output_bytes(
            self.worktree,
            &["ls-tree", "-z", &self.base_commit, "--", old_path],
        )?
        .is_empty();
        let original = if exists {
            git_output_bytes(self.worktree, &["show", &spec])?
        } else {
            Vec::new()
        };
        // Private temporary files only: draft comparisons never touch the worktree or index.
        // The a/ and b/ directories stand in for Git's prefixes so headers name the real paths.
        let directory = tempfile::tempdir()?;
        let before = format!("a/{old_path}");
        let after = format!("b/{path}");
        for (relative, bytes) in [(&before, original.as_slice()), (&after, draft.as_bytes())] {
            let file = directory.path().join(relative);
            std::fs::create_dir_all(file.parent().expect("prefixed path has a parent"))?;
            std::fs::write(file, bytes)?;
        }
        let output = Command::new("git")
            .current_dir(directory.path())
            .args([
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-color",
                "--no-prefix",
                "--",
                &before,
                &after,
            ])
            .output()?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(OpsError::message(String::from_utf8_lossy(&output.stderr)));
        }
        Ok(CheckoutDiff::from_bytes(&output.stdout))
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct WorkspaceChangedFile {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub old_path: Option<String>,
    pub committed: bool,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    /// Runs of changed lines in the file's patch, each the Diff's stop: a run
    /// ends at an unchanged line, a hunk's end, or a removal after additions.
    pub changes: u64,
    /// Text lines in the patch; absent for an untracked file beyond the reader's size limit.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lines: Option<ChangedLines>,
}

#[derive(
    Debug, Copy, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ChangedLines {
    pub added: u64,
    pub removed: u64,
}

/// One commit in a Workspace's comparison. A Graph step's commits share the subject
/// prefix `lf <step>:`.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct WorkspaceCommit {
    pub sha: String,
    /// The commit's first parent: a step starting here compares against it.
    pub parent: String,
    pub subject: String,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct WorkspaceChangesSnapshot {
    pub base_commit: String,
    pub head_commit: String,
    /// The commits on head's first-parent line since base, oldest first,
    /// without merges.
    pub commits: Vec<WorkspaceCommit>,
    pub files: Vec<WorkspaceChangedFile>,
    pub scratch: Vec<String>,
    pub scratch_truncated: bool,
}

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct WorkspaceDiffSnapshot {
    pub base_commit: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub head_commit: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub path: Option<String>,
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

impl WorkspaceDiffSnapshot {
    pub fn from_patch_bytes(before: String, after: String, bytes: &[u8]) -> Self {
        Self::from_diff(before, Some(after), None, CheckoutDiff::from_bytes(bytes))
    }

    fn from_diff(
        base_commit: String,
        head_commit: Option<String>,
        path: Option<String>,
        diff: CheckoutDiff,
    ) -> Self {
        Self {
            base_commit,
            head_commit,
            path,
            patch: diff.patch,
            binary: diff.binary,
            truncated: diff.truncated,
        }
    }
}

impl WorkspaceChangedFile {
    pub fn states(&self) -> impl Iterator<Item = &'static str> {
        [
            (self.committed, "committed"),
            (self.staged, "staged"),
            (self.unstaged, "unstaged"),
            (self.untracked, "untracked"),
        ]
        .into_iter()
        .filter_map(|(present, state)| present.then_some(state))
    }
}

pub fn changes(
    record: &WorkspaceRecord,
    base: &str,
    head: Option<&str>,
) -> OpsResult<WorkspaceChangesSnapshot> {
    CheckoutComparison::resolve(record, base, head)?.changes()
}

pub fn diff(
    record: &WorkspaceRecord,
    path: Option<&str>,
    base: &str,
    head: Option<&str>,
    draft: Option<&str>,
) -> OpsResult<WorkspaceDiffSnapshot> {
    if head.is_some() && draft.is_some() {
        return Err(OpsError::message(
            "A commit comparison cannot include a working-tree draft",
        ));
    }
    let comparison = CheckoutComparison::resolve(record, base, head)?;
    let path = path.map(validate_workspace_relative_path).transpose()?;
    let diff = match draft {
        Some(draft) => comparison.draft_diff(
            path.as_deref()
                .ok_or_else(|| OpsError::message("Draft diff requires a path"))?,
            draft,
        )?,
        None => comparison.diff(path.as_deref())?,
    };
    Ok(WorkspaceDiffSnapshot::from_diff(
        comparison.base_commit,
        comparison.head_commit,
        path,
        diff,
    ))
}

pub(in crate::ops) fn checkout_summary(
    worktree: &Path,
    base: &str,
) -> OpsResult<(String, Vec<WorkspaceChangedFile>, CheckoutDiff)> {
    let comparison = CheckoutComparison::working_tree(worktree, base);
    let untracked = comparison.untracked()?;
    let (head, files) = comparison.inventory(&untracked)?;
    let patch = comparison.patch(None, &untracked)?;
    Ok((head, files, patch))
}

impl CheckoutComparison<'_> {
    fn changes(&self) -> OpsResult<WorkspaceChangesSnapshot> {
        let (head_commit, mut files) = self.inventory(&self.untracked()?)?;
        let counts = count_changes(&self.tracked_patch(None)?);
        for file in &mut files {
            let count = match counts.get(&file.path) {
                Some(count) => *count,
                None if file.untracked => untracked_changes(&self.worktree.join(&file.path)),
                None => PatchCount::empty(),
            };
            file.changes = count.stops;
            file.lines = count.lines;
        }
        let commits = git_output(
            self.worktree,
            &[
                "log",
                "--reverse",
                "--first-parent",
                "--no-merges",
                "--format=%H%x1f%P%x1f%s",
                &format!("{}..{head_commit}", self.base_commit),
            ],
        )?
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\u{1f}');
            Some(WorkspaceCommit {
                sha: fields.next()?.to_string(),
                parent: fields.next()?.to_string(),
                subject: fields.next()?.to_string(),
            })
        })
        .collect();
        let (scratch, scratch_truncated) = if self.head_commit.is_none() {
            crate::git::scratch::paths(self.worktree)?
        } else {
            (Vec::new(), false)
        };
        Ok(WorkspaceChangesSnapshot {
            base_commit: self.base_commit.clone(),
            head_commit,
            commits,
            files,
            scratch,
            scratch_truncated,
        })
    }

    // Prompts only need the paths and their states. Changes adds counts from the full patch.
    fn inventory(&self, untracked: &[String]) -> OpsResult<(String, Vec<WorkspaceChangedFile>)> {
        let head = match &self.head_commit {
            Some(head) => head.clone(),
            None => git_output(self.worktree, &["rev-parse", "HEAD"])?
                .trim()
                .to_owned(),
        };
        let mut net = self.net_changed_paths()?;
        // A fixed interval has only committed changes. Only the working tree
        // needs separate reads to attribute a path to one or more layers.
        let fixed = self.head_commit.is_some();
        let paths = |args: &[&str]| -> OpsResult<HashSet<String>> {
            if fixed {
                return Ok(HashSet::new());
            }
            Ok(git_paths(self.worktree, args)?.into_iter().collect())
        };
        let committed = paths(&[
            "diff",
            "--name-only",
            "-z",
            &format!("{}..{head}", self.base_commit),
        ])?;
        let staged = paths(&["diff", "--cached", "--name-only", "-z"])?;
        let unstaged = paths(&["diff", "--name-only", "-z"])?;
        for path in untracked {
            net.entry(path.clone()).or_insert(None);
        }
        let untracked: HashSet<_> = untracked.iter().collect();
        let files = net
            .into_iter()
            .map(|(path, old_path)| WorkspaceChangedFile {
                committed: fixed || committed.contains(&path),
                staged: staged.contains(&path),
                unstaged: unstaged.contains(&path),
                untracked: untracked.contains(&path),
                path,
                old_path,
                changes: 0,
                lines: None,
            })
            .collect();
        Ok((head, files))
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct PatchCount {
    stops: u64,
    lines: Option<ChangedLines>,
}

impl PatchCount {
    fn empty() -> Self {
        Self {
            stops: 0,
            lines: Some(ChangedLines {
                added: 0,
                removed: 0,
            }),
        }
    }
}

/// Each tracked file's runs of changed lines, from the patch the Diff reads:
/// with its usual context, since Git aligns some changes differently without.
/// A file with no hunks (binary, a pure rename) is absent.
fn count_changes(patch: &[u8]) -> BTreeMap<String, PatchCount> {
    let mut counts = BTreeMap::new();
    let mut old_path = None::<String>;
    let mut path = None::<String>;
    // Lines left in the current hunk, old and new side.
    let (mut old, mut new) = (0u64, 0u64);
    let mut previous = b' ';
    let mut count = PatchCount::empty();
    for line in patch.split(|byte| *byte == b'\n') {
        if old > 0 || new > 0 {
            match line.first() {
                Some(b'-') => old = old.saturating_sub(1),
                Some(b'+') => new = new.saturating_sub(1),
                Some(b' ') => {
                    old = old.saturating_sub(1);
                    new = new.saturating_sub(1);
                }
                _ => continue,
            }
            let kind = line[0];
            let starts = kind != b' ' && (previous == b' ' || (kind == b'-' && previous == b'+'));
            if kind != b' ' {
                count.stops += u64::from(starts);
                if let Some(lines) = &mut count.lines {
                    lines.added += u64::from(kind == b'+');
                    lines.removed += u64::from(kind == b'-');
                }
            }
            previous = kind;
        } else if line.starts_with(b"diff --git ") {
            if let Some(name) = path.take().or(old_path.take()) {
                counts.insert(name, count);
            }
            count = PatchCount::empty();
        } else if let Some(name) = line.strip_prefix(b"--- ") {
            old_path = patch_path(name).strip_prefix("a/").map(str::to_owned);
        } else if let Some(name) = line.strip_prefix(b"+++ ") {
            path = patch_path(name).strip_prefix("b/").map(str::to_owned);
        } else if line.starts_with(b"@@ ") {
            (old, new) = hunk_lengths(line);
            previous = b' ';
        }
    }
    if let Some(name) = path.or(old_path) {
        counts.insert(name, count);
    }
    counts
}

/// A path as Git writes it: C-quoted when it holds
/// unusual bytes, followed by a tab when it holds a space.
fn patch_path(name: &[u8]) -> String {
    let name = name.strip_suffix(b"\t").unwrap_or(name);
    let Some(quoted) = name
        .strip_prefix(b"\"")
        .and_then(|name| name.strip_suffix(b"\""))
    else {
        return String::from_utf8_lossy(name).into_owned();
    };
    let mut bytes = Vec::with_capacity(quoted.len());
    let mut rest = quoted.iter().copied();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(digit @ b'0'..=b'7') => {
                let mut value = digit - b'0';
                for _ in 0..2 {
                    if let Some(next) = rest.next() {
                        value = value.wrapping_mul(8).wrapping_add(next.wrapping_sub(b'0'));
                    }
                }
                bytes.push(value);
            }
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The old and new line counts of `@@ -a[,b] +c[,d] @@`; a missing count is 1.
fn hunk_lengths(header: &[u8]) -> (u64, u64) {
    let header = String::from_utf8_lossy(header);
    let mut sides = header.split(' ').skip(1).take(2);
    let mut length = || {
        let side = sides.next().and_then(|side| side.get(1..)).unwrap_or("");
        side.split_once(',')
            .map_or(Ok(1), |(_, count)| count.parse())
            .unwrap_or(0)
    };
    (length(), length())
}

/// An untracked file reads as one addition, unless it is empty or binary (a
/// NUL in Git's first 8,000 bytes), when there is nothing to step to.
fn untracked_changes(path: &Path) -> PatchCount {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return PatchCount {
                stops: 1,
                lines: Some(ChangedLines {
                    added: 1,
                    removed: 0,
                }),
            }
        }
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return PatchCount::empty(),
    };
    let limit = if metadata.len() > MAX_FILE_BYTES as u64 {
        8_000
    } else {
        MAX_FILE_BYTES + 1
    };
    let Ok((size, bytes)) = crate::observe::file_bytes(path, limit) else {
        return PatchCount::empty();
    };
    if bytes.is_empty() || bytes.iter().take(8_000).any(|b| *b == 0) {
        return PatchCount::empty();
    }
    let lines =
        (size == bytes.len() as u64 && size <= MAX_FILE_BYTES as u64).then(|| ChangedLines {
            added: bytes.iter().filter(|b| **b == b'\n').count() as u64
                + u64::from(!bytes.ends_with(b"\n")),
            removed: 0,
        });
    PatchCount { stops: 1, lines }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| git_output(repo.path(), args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        repo
    }

    #[test]
    fn workspace_changes_offer_first_parent_commits_without_merges() {
        let repo = repository();
        let git = |args: &[&str]| git_output(repo.path(), args).unwrap().trim().to_string();
        let commit = |file: &str, subject: &str| {
            std::fs::write(repo.path().join(file), subject).unwrap();
            git(&["add", "."]);
            git(&["commit", "-qm", subject]);
            git(&["rev-parse", "HEAD"])
        };
        let base = commit("base.txt", "base");
        git(&["checkout", "-qb", "task"]);
        let before = commit("task.txt", "lf implement: before");
        git(&["checkout", "-q", "main"]);
        commit("main.txt", "main moves on");
        git(&["checkout", "-q", "task"]);
        git(&["merge", "-q", "--no-edit", "main"]);
        let merge = git(&["rev-parse", "HEAD"]);
        let after = commit("task.txt", "lf implement: after");
        let comparison = CheckoutComparison::working_tree(repo.path(), &base);
        let changes = comparison.changes().unwrap();
        // Neither the merge nor main's commit is offered; the commit after the
        // merge compares against the merge, so it cannot fold into `before`.
        assert_eq!(
            changes.commits,
            [
                WorkspaceCommit {
                    sha: before,
                    parent: base,
                    subject: "lf implement: before".to_string()
                },
                WorkspaceCommit {
                    sha: after,
                    parent: merge,
                    subject: "lf implement: after".to_string()
                },
            ]
        );
    }

    #[test]
    fn workspace_changes_count_each_files_stops_before_any_patch_is_read() {
        let repo = repository();
        let git = |args: &[&str]| git_output(repo.path(), args).unwrap().trim().to_string();
        let lines = |numbers: &[&str]| numbers.join("\n") + "\n";
        let file =
            |name: &str, content: &str| std::fs::write(repo.path().join(name), content).unwrap();
        let ten = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];
        file("edited.txt", &lines(&ten));
        file("with space.txt", &lines(&ten));
        file("old name.txt", &lines(&ten));
        file("removed.txt", &lines(&["a", "b"]));
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        // Two runs: the first line, and the last line replaced with one added.
        file(
            "edited.txt",
            &lines(&[
                "one", "2", "3", "4", "5", "6", "7", "8", "9", "ten", "eleven",
            ]),
        );
        file(
            "with space.txt",
            &lines(&["1", "2", "3", "4", "five", "6", "7", "8", "9", "10"]),
        );
        git(&["mv", "old name.txt", "renamed.txt"]);
        git(&["rm", "-q", "removed.txt"]);
        file("binary.bin", "\0\u{1}\u{2}");
        git(&["add", "binary.bin"]);
        file("new.txt", &lines(&["a", "b", "c"]));
        file("empty.txt", "");
        let comparison = CheckoutComparison::working_tree(repo.path(), &base);
        let changes = comparison.changes().unwrap();
        let counts = changes
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.changes))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            counts,
            BTreeMap::from([
                ("binary.bin", 0),
                ("edited.txt", 2),
                ("empty.txt", 0),
                ("new.txt", 1),
                ("removed.txt", 1),
                ("renamed.txt", 0),
                ("with space.txt", 1),
            ])
        );
        // The Diff's patch holds the same stops; Swift parses the checked-in copy.
        let diff = comparison.diff(None).unwrap();
        let nonzero = counts
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(path, count)| (path.to_string(), *count))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            count_changes(diff.patch.as_bytes())
                .into_iter()
                .map(|(p, c)| (p, c.stops))
                .collect::<BTreeMap<_, _>>(),
            nonzero
        );
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/review/change_counts.patch");
        assert_eq!(
            count_changes(&std::fs::read(fixture).unwrap())
                .into_iter()
                .map(|(p, c)| (p, c.stops))
                .collect::<BTreeMap<_, _>>(),
            nonzero
        );
        let adjacent =
            b"diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n+new\n-old\n+again\n-more\n";
        // A removal right after additions starts a new stop, as the Diff reads it.
        let count = count_changes(adjacent)["x"];
        let quoted = b"diff --git a/x b/x\n--- \"a/na\\303\\257ve\"\n+++ \"b/na\\303\\257ve\"\n@@ -1 +1 @@\n-old\n+new\n";
        assert_eq!(count_changes(quoted)["naïve"].stops, 1);
        assert_eq!(count.stops, 3);
        assert_eq!(
            count.lines,
            Some(ChangedLines {
                added: 2,
                removed: 2
            })
        );
    }

    #[test]
    fn commit_comparisons_exclude_only_the_root_lf_directory() {
        let repo = repository();
        let root = repo.path();
        let git = |args: &[&str]| git_output(root, args).unwrap().trim().to_string();
        std::fs::create_dir(root.join(".lf")).unwrap();
        std::fs::write(root.join(".lf/note"), "before\n").unwrap();
        std::fs::write(root.join(".lf/move"), "move me\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);

        std::fs::write(root.join(".lf/note"), "after\n").unwrap();
        git(&["mv", ".lf/move", "moved.txt"]);
        std::fs::write(root.join(".lfrc"), "config\n").unwrap();
        std::fs::create_dir_all(root.join("sub/.lf")).unwrap();
        std::fs::write(root.join("sub/.lf/note"), "nested\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "move a file out of .lf"]);

        let committed = CheckoutComparison {
            worktree: root,
            base_commit: base.clone(),
            head_commit: Some(resolve_file_base(root, &base, "head").unwrap()),
        };
        let files = committed.changes().unwrap().files;
        assert_eq!(
            files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            [".lfrc", "moved.txt", "sub/.lf/note"]
        );
        assert_eq!(files[1].old_path, None);
        assert_eq!(files[1].lines.unwrap().added, 1);
        let patch = committed.diff(None).unwrap().patch;
        assert!(!patch.contains("a/.lf/"));
        assert!(patch.contains("+++ b/sub/.lf/note"));
        let moved = committed.diff(Some("moved.txt")).unwrap();
        assert!(moved.patch.contains("--- /dev/null\n+++ b/moved.txt"));

        let working = CheckoutComparison::working_tree(root, &base);
        assert!(working
            .changes()
            .unwrap()
            .files
            .iter()
            .any(|file| file.path == ".lf/note"));
        assert!(working.diff(None).unwrap().patch.contains("+++ b/.lf/note"));
    }

    #[test]
    fn workspace_files_compare_net_parent_head_and_revisioned_drafts() {
        let repo = repository();
        let git = |args: &[&str]| git_output(repo.path(), args).unwrap().trim().to_string();
        std::fs::write(repo.path().join("cancelled.txt"), "base\n").unwrap();
        std::fs::write(repo.path().join("old.txt"), "rename me\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "fixture"]);
        let parent = git(&["rev-parse", "HEAD"]);
        std::fs::write(repo.path().join("cancelled.txt"), "committed\n").unwrap();
        git(&["mv", "old.txt", "new.txt"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "fixture"]);
        std::fs::write(repo.path().join("cancelled.txt"), "base\n").unwrap();
        crate::git::scratch::ensure(repo.path()).unwrap();
        std::fs::create_dir_all(repo.path().join(".lf/scratch/nested")).unwrap();
        std::fs::write(
            repo.path().join(".lf/scratch/nested/notes.md"),
            "\u{feff}notes\r\n",
        )
        .unwrap();
        let comparison = CheckoutComparison::working_tree(repo.path(), &parent);
        let changes = comparison.changes().unwrap();
        assert!(!changes
            .files
            .iter()
            .any(|file| file.path == "cancelled.txt"));
        let renamed = changes
            .files
            .iter()
            .find(|file| file.path == "new.txt")
            .unwrap();
        assert_eq!(renamed.old_path.as_deref(), Some("old.txt"));
        assert_eq!(changes.scratch, [".lf/scratch/nested/notes.md"]);
        let patch = comparison.diff(Some("new.txt")).unwrap();
        assert!(patch.patch.contains("rename from old.txt"));
        let head = resolve_file_base(repo.path(), &parent, "head").unwrap();
        let committed = CheckoutComparison {
            worktree: repo.path(),
            base_commit: parent.clone(),
            head_commit: Some(head.clone()),
        };
        let committed_files = committed.changes().unwrap();
        assert_eq!(
            committed_files.commits,
            [WorkspaceCommit {
                sha: head.clone(),
                parent: parent.clone(),
                subject: "fixture".to_string()
            }]
        );
        assert!(committed_files
            .files
            .iter()
            .any(|file| file.path == "cancelled.txt"));
        assert!(committed_files
            .files
            .iter()
            .all(|file| file.states().eq(["committed"])));
        let committed_patch = committed.diff(None).unwrap();
        assert!(committed_patch.patch.contains("+committed"));
        assert!(!committed_patch
            .patch
            .contains(".lf/scratch/nested/notes.md"));
        let head_comparison = CheckoutComparison::working_tree(repo.path(), &head);
        let head_changes = head_comparison.changes().unwrap();
        assert!(head_changes
            .files
            .iter()
            .any(|file| file.path == "cancelled.txt"));
        assert!(!head_changes.files.iter().any(|file| file.path == "new.txt"));
        let draft = comparison.draft_diff("new.txt", "local draft\n").unwrap();
        assert!(draft.patch.contains("--- a/old.txt\n+++ b/new.txt\n"));
        assert!(draft.patch.contains("-rename me"));
        assert!(draft.patch.contains("+local draft"));
        let quoted = comparison
            .draft_diff("new.txt", "Binary files differ\n")
            .unwrap();
        assert!(!quoted.binary);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("new.txt")).unwrap(),
            "rename me\n"
        );
    }

    #[test]
    fn checkout_file_diff_preserves_renames_and_includes_untracked_files() {
        let repo = repository();
        let root = repo.path();
        let git = |args: &[&str]| git_output(root, args).unwrap();
        std::fs::write(root.join("before"), "original\n").unwrap();
        std::fs::write(root.join("stable"), "unchanged\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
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
    fn turn_patch_truncation_only_applies_past_the_limit() {
        let bytes = vec![b'x'; MAX_FILE_BYTES + 1];
        let patch =
            |bytes: &[u8]| WorkspaceDiffSnapshot::from_patch_bytes("a".into(), "b".into(), bytes);
        assert!(!patch(&bytes[..MAX_FILE_BYTES]).truncated);
        let diff = patch(&bytes);
        assert!(diff.truncated);
        assert_eq!(diff.patch.len(), MAX_FILE_BYTES);
    }
}
