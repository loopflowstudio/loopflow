pub mod build_cleanup;
pub(crate) mod read;
pub mod scratch;
pub mod turn_snapshots;
pub mod worktree_name;
pub mod worktrees;

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

use loopflow_model::contract::ChangedLines;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::GitError;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MergeResult {
    pub success: bool,
    pub conflicts: Option<Vec<PathBuf>>,
    pub new_head: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BranchInfo {
    pub old_branch: String,
    pub old_head: String,
    pub new_branch: String,
}

/// Exclusive access to a worktree path during creation or deletion.
#[derive(Debug)]
pub(crate) struct WorktreeLease {
    path: PathBuf,
    file: File,
}

/// Where a checkout keeps its Git metadata, read from disk the way Git finds
/// it. Listings ask this of every checkout; reading two files is far cheaper
/// than starting `git`. Layouts this does not recognize are left to Git.
#[derive(Debug)]
struct GitLayout {
    root: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
}

#[derive(Debug)]
enum Located {
    Found(GitLayout),
    NotARepository,
    AskGit,
}

fn locate(repo: &Path) -> io::Result<Located> {
    let repo = repo.canonicalize()?;
    // The environment can point Git elsewhere; then only Git knows.
    if [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_CEILING_DIRECTORIES",
        "GIT_WORK_TREE",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        return Ok(Located::AskGit);
    }

    // A missing checkout fails above. Unreadable metadata in an existing
    // checkout needs Git's interpretation.
    Ok(locate_on_disk(&repo).unwrap_or(Located::AskGit))
}

/// Check the index containing this directory, including when a standalone
/// launch starts below the worktree root. Never follow the settings symlink.
pub(crate) fn is_path_tracked(directory: &Path, name: &Path) -> io::Result<bool> {
    match locate(directory)? {
        Located::NotARepository => Ok(false),
        Located::Found(layout) if std::env::var_os("GIT_INDEX_FILE").is_none() => {
            let directory = directory.canonicalize()?;
            let relative = directory
                .strip_prefix(&layout.root)
                .map_err(io::Error::other)?
                .join(name);
            crate::observe::tracked(Some(&layout.git_dir.join("index")), &layout.root, &relative)
        }
        _ => crate::observe::tracked(None, directory, name),
    }
}

fn locate_on_disk(repo: &Path) -> io::Result<Located> {
    use crate::observe::{read_to_string, try_exists, try_file_type, try_is_dir, try_is_file};

    for root in repo.ancestors() {
        // Inside Git metadata (including a bare repository), Git chooses
        // among registered working checkouts.
        if try_is_file(&root.join("HEAD"))? && try_is_dir(&root.join("objects"))? {
            return Ok(Located::AskGit);
        }
        let dot = root.join(".git");
        let Some(marker) = try_file_type(&dot)? else {
            continue;
        };
        let git_dir = if marker.is_dir() {
            dot
        } else if marker.is_file() {
            let link = read_to_string(&dot)?;
            let Some(target) = link.strip_prefix("gitdir: ") else {
                return Ok(Located::NotARepository);
            };
            root.join(target.trim_end_matches(['\r', '\n']))
        } else {
            continue;
        };
        let common_dir = match read_to_string(&git_dir.join("commondir")) {
            Ok(relative) => git_dir.join(relative.trim_end_matches(['\r', '\n'])),
            Err(error) if error.kind() == io::ErrorKind::NotFound => git_dir.clone(),
            Err(error) => return Err(error),
        };
        if !try_is_file(&git_dir.join("HEAD"))?
            || !try_is_dir(&common_dir.join("objects"))?
            || !try_is_dir(&common_dir.join("refs"))?
        {
            // Git walks past an incomplete directory, but a gitfile
            // explicitly selects its target even when that target is gone.
            if marker.is_dir() {
                continue;
            }
            return Ok(Located::NotARepository);
        }
        if try_exists(&common_dir.join("reftable"))? {
            return Ok(Located::AskGit);
        }
        let canonical = git_dir.canonicalize()?;
        let common_dir = if common_dir == git_dir {
            canonical.clone()
        } else {
            common_dir.canonicalize()?
        };
        return Ok(Located::Found(GitLayout {
            root: root.to_owned(),
            git_dir: canonical,
            common_dir,
        }));
    }
    Ok(Located::NotARepository)
}

impl GitLayout {
    /// The commit HEAD names, through at most one branch.
    fn head(&self) -> Option<String> {
        let head = crate::observe::read_to_string(&self.git_dir.join("HEAD")).ok()?;
        let head = head.trim_end();
        let Some(name) = head.strip_prefix("ref: ") else {
            return object_id(head);
        };
        if !name.starts_with("refs/heads/") || name.contains("..") {
            return None;
        }
        // Branches are shared; a checkout keeps only its own pseudo-refs.
        match crate::observe::read_to_string(&self.common_dir.join(name)) {
            Ok(sha) => return object_id(sha.trim_end()),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return None,
            Err(_) => {}
        }
        crate::observe::read_to_string(&self.common_dir.join("packed-refs"))
            .ok()?
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find(|(_, packed_name)| *packed_name == name)
            .and_then(|(sha, _)| object_id(sha))
    }
}

fn object_id(text: &str) -> Option<String> {
    (matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| text.to_string())
}

fn run_git(repo: &Path, args: &[&str]) -> Result<Output, GitError> {
    Ok(crate::observe::git(repo, args)?)
}

fn git_command(repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).args(args);
    command
}

// Mutations must execute even when the caller is observing repository state.
pub(crate) fn git_mutation(repo: &Path, args: &[&str]) -> Result<(), GitError> {
    successful_output(args, git_command(repo, args).output()?).map(|_| ())
}

fn run_git_inheriting(
    repo: &Path,
    args: &[&str],
    inherit: &impl Fn(&mut Command),
) -> Result<Output, GitError> {
    let mut command = git_command(repo, args);
    inherit(&mut command);
    Ok(command.output()?)
}

pub fn git_stdout(repo: &Path, args: &[&str]) -> Result<String, GitError> {
    Ok(String::from_utf8_lossy(&git_stdout_bytes(repo, args)?).into_owned())
}

pub(crate) fn git_stdout_bytes(repo: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    successful_output(args, run_git(repo, args)?)
}

fn successful_stdout(args: &[&str], output: Output) -> Result<String, GitError> {
    Ok(String::from_utf8_lossy(&successful_output(args, output)?).into_owned())
}

fn successful_output(args: &[&str], output: Output) -> Result<Vec<u8>, GitError> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let diagnostic = [stderr.trim(), stdout.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(GitError::CommandFailed {
            command: format!("git {}", args.join(" ")),
            stderr: if diagnostic.is_empty() {
                format!("failed with {} (no output)", output.status)
            } else {
                diagnostic
            },
        });
    }
    Ok(output.stdout)
}

pub(crate) fn git_stdout_inheriting(
    repo: &Path,
    args: &[&str],
    inherit: &impl Fn(&mut Command),
) -> Result<String, GitError> {
    successful_stdout(args, run_git_inheriting(repo, args, inherit)?)
}

pub(crate) fn find_worktree_for_branch(
    repo: &Path,
    branch: &str,
) -> Result<Option<PathBuf>, GitError> {
    Ok(worktrees::registered_worktrees(repo)?
        .into_iter()
        .find_map(|wt| (wt.branch.as_deref() == Some(branch)).then_some(wt.path)))
}

fn list_conflicts(repo: &Path) -> Result<Vec<PathBuf>, GitError> {
    let output = git_stdout(repo, &["diff", "--name-only", "--diff-filter=U"])?;
    let conflicts = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    Ok(conflicts)
}

/// Fetch a remote ref (e.g., "origin/main").
pub fn fetch(repo: &Path, remote: &str, refspec: &str) -> Result<(), GitError> {
    git_mutation(repo, &["fetch", remote, refspec])
}

pub(crate) fn has_origin(repo: &Path) -> Result<bool, GitError> {
    let output = run_git(repo, &["config", "--get", "remote.origin.url"])?;
    Ok(output.status.success() && !String::from_utf8_lossy(&output.stdout).trim().is_empty())
}

/// Check if `commit` is an ancestor of `descendant`.
/// Returns true if commit is fully merged into descendant.
pub fn is_ancestor(repo: &Path, commit: &str, descendant: &str) -> Result<bool, GitError> {
    let output = run_git(repo, &["merge-base", "--is-ancestor", commit, descendant])?;
    if output.status.success() {
        return Ok(true);
    }
    if output.status.code() == Some(1) {
        return Ok(false);
    }
    Err(GitError::CommandFailed {
        command: format!("git merge-base --is-ancestor {commit} {descendant}"),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

/// Whether a stacked merge of `target` must compare from the recorded `fork`
/// rather than from shared history: the fork is not in the target's history
/// (a squash-landed parent), or the target is in HEAD's history but its
/// changes since the fork are not. A child detached with `lf sync main` keeps
/// its parent's commits and reverts their changes, so restacking it would
/// otherwise look current. Changes that conflict with HEAD are the child's own
/// edits and leave the merge as Git sees it.
pub fn stack_needs_fork_comparison(
    worktree: &Path,
    fork: &str,
    target: &str,
) -> Result<bool, GitError> {
    if !is_ancestor(worktree, fork, target)? {
        return Ok(true);
    }
    if !is_ancestor(worktree, target, "HEAD")? {
        return Ok(false);
    }
    let merge_base = format!("--merge-base={fork}");
    let output = run_git(
        worktree,
        &["merge-tree", "--write-tree", &merge_base, "HEAD", target],
    )?;
    if !output.status.success() {
        return Ok(false);
    }
    let merged = String::from_utf8_lossy(&output.stdout);
    let head_tree = rev_parse(worktree, "HEAD^{tree}")?;
    Ok(merged.lines().next().map(str::trim) != Some(head_tree.as_str()))
}

/// Whether this repo holds `revision` as a commit object.
pub fn commit_exists(repo: &Path, revision: &str) -> Result<bool, GitError> {
    let object = format!("{revision}^{{commit}}");
    let output = run_git(repo, &["cat-file", "-e", &object])?;
    Ok(output.status.success())
}

/// Commits reachable from `to` but not `from`, oldest first.
pub fn commits_between(
    repo: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<(String, String)>, GitError> {
    let range = format!("{from}..{to}");
    let stdout = git_stdout(repo, &["log", "--reverse", "--format=%H%x00%s", &range])?;
    Ok(stdout
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .map(|(revision, subject)| (revision.to_string(), subject.to_string()))
        .collect())
}

/// Find the merge-base (common ancestor) of two refs.
pub fn merge_base(repo: &Path, a: &str, b: &str) -> Result<String, GitError> {
    git_stdout(repo, &["merge-base", a, b]).map(|s| s.trim().to_string())
}

/// Checkout a ref (branch, tag, or commit).
pub fn checkout(repo: &Path, ref_name: &str) -> Result<(), GitError> {
    git_stdout(repo, &["checkout", ref_name])?;
    Ok(())
}

/// Stash the working tree including untracked files. Returns `true` when
/// something was stashed, `false` when the tree was already clean.
pub fn stash_including_untracked(repo: &Path) -> Result<bool, GitError> {
    if is_clean(repo)? {
        return Ok(false);
    }
    git_stdout(
        repo,
        &[
            "stash",
            "push",
            "--include-untracked",
            "-m",
            "lf-rotate-carry",
        ],
    )?;
    Ok(true)
}

/// Reapply the most recent stash and drop it.
pub fn stash_pop(repo: &Path) -> Result<(), GitError> {
    git_stdout(repo, &["stash", "pop"])?;
    Ok(())
}

pub fn ref_exists(repo: &Path, ref_name: &str) -> Result<bool, GitError> {
    Ok(ref_tip(repo, ref_name)?.is_some())
}

pub(crate) fn ref_tip(repo: &Path, ref_name: &str) -> Result<Option<String>, GitError> {
    let output = run_git(repo, &["rev-parse", "--verify", "--quiet", ref_name])?;
    Ok(output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
}

/// Push and set upstream tracking.
pub fn push_with_upstream(repo: &Path, remote: &str, branch: &str) -> Result<(), GitError> {
    git_mutation(repo, &["push", "-u", remote, branch])
}

pub fn delete_local_branch(repo: &Path, branch: &str) -> Result<(), GitError> {
    git_mutation(repo, &["branch", "-D", branch])
}

/// Delete only the local ref observed by a completed-work cleanup.
pub(crate) fn delete_local_branch_at(
    repo: &Path,
    branch: &str,
    head: &str,
) -> Result<(), GitError> {
    if worktrees::list_porcelain(repo)?
        .iter()
        .any(|(_, checked_out)| checked_out.as_deref() == Some(branch))
    {
        return Err(GitError::CommandFailed {
            command: format!("delete local branch {branch}"),
            stderr: "branch is checked out; retained".to_string(),
        });
    }
    let reference = format!("refs/heads/{branch}");
    git_stdout(repo, &["update-ref", "-d", &reference, head])?;
    Ok(())
}

/// Get current branch name. Returns None if in detached HEAD state.
pub fn current_branch(repo: &Path) -> Result<Option<String>, GitError> {
    let output = run_git(repo, &["symbolic-ref", "--short", "HEAD"])?;
    if output.status.success() {
        Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ))
    } else {
        // Detached HEAD
        Ok(None)
    }
}

/// Get the branch this checkout tracks on `origin`.
pub fn origin_branch(repo: &Path) -> Result<Option<String>, GitError> {
    let output = run_git(
        repo,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )?;
    if !output.status.success() {
        return Ok(None);
    }
    let upstream = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(upstream
        .strip_prefix("origin/")
        .filter(|branch| !branch.is_empty())
        .map(str::to_string))
}

pub(crate) fn observed_worktree_root(cwd: &Path) -> Option<PathBuf> {
    use crate::observe;

    let dir = observe::try_canonicalize(cwd).ok()??;
    loopflow_storage::address::worktree_root_with(&dir, |marker| {
        match observe::try_file_type(marker) {
            Ok(Some(kind)) if kind.is_dir() => observe::is_file(&marker.join("HEAD")),
            Ok(Some(kind)) if kind.is_file() => {
                const PREFIX: &[u8] = b"gitdir:";
                observe::file_bytes(marker, PREFIX.len()).is_ok_and(|(_, bytes)| bytes == PREFIX)
            }
            _ => false,
        }
    })
}

/// Resolve the root of the working tree containing `repo`.
///
/// Reads the filesystem instead of launching Git: Session and Task readers
/// resolve every recorded checkout on each read.
pub fn worktree_root(repo: &Path) -> Result<PathBuf, GitError> {
    loopflow_storage::address::worktree_root(&repo.canonicalize()?).ok_or_else(|| {
        GitError::CommandFailed {
            command: "git rev-parse --show-toplevel".to_string(),
            stderr: format!("not a git work tree: {}", repo.display()),
        }
    })
}

/// Prefer advertised remote defaults, then existing local branch conventions.
pub fn get_default_branch(repo: &Path) -> Result<String, GitError> {
    let defaults = git_stdout(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname) %(symref)",
            "refs/remotes",
            "refs/heads",
        ],
    )?;
    let heads: Vec<_> = defaults
        .lines()
        .filter_map(|line| {
            let (name, target) = line.split_once(' ')?;
            let remote = name.strip_prefix("refs/remotes/")?.strip_suffix("/HEAD")?;
            let branch = target.strip_prefix(&format!("refs/remotes/{remote}/"))?;
            Some((remote, branch))
        })
        .collect();
    if let Some((_, branch)) = heads.iter().find(|(remote, _)| *remote == "origin") {
        return Ok((*branch).to_string());
    }
    if let Some((_, branch)) = heads
        .first()
        .filter(|(_, branch)| heads.iter().all(|(_, other)| other == branch))
    {
        return Ok((*branch).to_string());
    }
    let configured = run_git(repo, &["config", "--get", "init.defaultBranch"])?;
    let configured = String::from_utf8_lossy(&configured.stdout);
    for candidate in [configured.trim(), "main", "master"] {
        let reference = format!("refs/heads/{candidate} ");
        if defaults.lines().any(|line| line == reference) {
            return Ok(candidate.to_string());
        }
    }
    // Without an advertised default or conventional branch, the primary
    // checkout is the repository's existing starting point, even when unborn.
    let worktrees = git_stdout(repo, &["worktree", "list", "--porcelain"])?;
    if let Some(branch) = worktrees.split("\n\n").next().and_then(|entry| {
        entry
            .lines()
            .find_map(|line| line.strip_prefix("branch refs/heads/"))
    }) {
        return Ok(branch.to_string());
    }
    Ok("main".to_string())
}

/// The default branch's Git upstream, or the local branch when none is configured.
pub fn integration_base(repo: &Path) -> Result<String, GitError> {
    default_branch_upstream(repo, &get_default_branch(repo)?)
}

pub(crate) fn default_branch_upstream(repo: &Path, branch: &str) -> Result<String, GitError> {
    let local_ref = format!("refs/heads/{branch}");
    let upstream = git_stdout(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname) %(upstream)",
            &local_ref,
        ],
    )?;
    let upstream = upstream
        .lines()
        .find_map(|line| {
            let (reference, target) = line.split_once(' ')?;
            (reference == local_ref).then_some(target)
        })
        .unwrap_or_default();
    if !upstream.is_empty() {
        return Ok(upstream
            .strip_prefix("refs/remotes/")
            .unwrap_or(upstream)
            .to_string());
    }
    // A fetched default can exist before a local tracking branch is created.
    let origin = format!("origin/{branch}");
    if rev_parse(repo, &format!("refs/remotes/{origin}")).is_ok() {
        return Ok(origin);
    }
    let remotes = git_stdout(repo, &["remote"])?;
    let candidates: Vec<_> = remotes
        .lines()
        .map(|remote| format!("{remote}/{branch}"))
        .filter(|reference| rev_parse(repo, &format!("refs/remotes/{reference}")).is_ok())
        .collect();
    if candidates.len() == 1 {
        return Ok(candidates[0].clone());
    }
    Ok(branch.to_owned())
}

/// Refresh a remote-tracking ref; local branch and commit targets need no network.
pub(crate) fn fetch_tracking_ref(repo: &Path, reference: &str) -> Result<(), GitError> {
    let resolved = run_git(repo, &["rev-parse", "--symbolic-full-name", reference])?;
    if resolved.status.success()
        && String::from_utf8_lossy(&resolved.stdout)
            .trim()
            .starts_with("refs/heads/")
    {
        return Ok(());
    }
    let reference = reference.strip_prefix("refs/remotes/").unwrap_or(reference);
    let remotes = git_stdout(repo, &["remote"])?;
    let mut remotes: Vec<_> = remotes.lines().collect();
    remotes.sort_by_key(|remote| std::cmp::Reverse(remote.len()));
    for remote in remotes {
        if let Some(branch) = reference.strip_prefix(&format!("{remote}/")) {
            return fetch(repo, remote, branch);
        }
    }
    Ok(())
}

/// Return true if working tree is clean.
pub fn is_clean(repo: &Path) -> Result<bool, GitError> {
    let output = run_git(repo, &["status", "--porcelain"])?;
    if !output.status.success() {
        return Err(GitError::CommandFailed {
            command: "git status --porcelain".to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().is_empty())
}

/// Compare this index to HEAD without interpreting filenames in Git's output.
pub(crate) fn has_staged_changes(
    repo: &Path,
    inherit: &impl Fn(&mut Command),
) -> Result<bool, GitError> {
    let args = ["diff", "--cached", "--quiet"];
    let output = run_git_inheriting(repo, &args, inherit)?;
    if output.status.code() == Some(1) {
        return Ok(true);
    }
    successful_stdout(&args, output).map(|_| false)
}

/// Stage all changes.
pub fn stage_all(repo: &Path) -> Result<(), GitError> {
    scratch::exclude(repo)?;
    git_mutation(repo, &["add", "-A"])
}

/// Committer identity used when the environment configures none.
///
/// Headless hosts (GitHub Actions runners, the self-hosted cron Mac) have no
/// `user.name`/`user.email`, so `git commit` refuses with "empty ident name".
/// Automated commits are correctly attributed to loopflow rather than a person.
const FALLBACK_COMMITTER_NAME: &str = "loopflow";
const FALLBACK_COMMITTER_EMAIL: &str = "loopflow@users.noreply.github.com";

/// Return true if the repo has both a `user.name` and `user.email` configured.
///
/// A developer's local commits keep their own identity; only a truly absent
/// identity (empty output or non-zero exit) is treated as missing.
fn has_git_identity(repo: &Path) -> bool {
    let configured = |key: &str| -> bool {
        run_git(repo, &["config", key])
            .map(|out| {
                out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty()
            })
            .unwrap_or(false)
    };
    configured("user.name") && configured("user.email")
}

/// Use the configured identity, falling back to Loopflow for headless commits.
pub fn commit(repo: &Path, message: &str, inherit: &impl Fn(&mut Command)) -> Result<(), GitError> {
    if has_git_identity(repo) {
        git_stdout_inheriting(repo, &["commit", "-m", message], inherit)?;
    } else {
        git_stdout_inheriting(
            repo,
            &[
                "-c",
                &format!("user.name={FALLBACK_COMMITTER_NAME}"),
                "-c",
                &format!("user.email={FALLBACK_COMMITTER_EMAIL}"),
                "commit",
                "-m",
                message,
            ],
            inherit,
        )?;
    }
    Ok(())
}

fn commit_tree(
    repo: &Path,
    tree: &str,
    parent: Option<&str>,
    message: &str,
) -> Result<String, GitError> {
    let name = format!("user.name={FALLBACK_COMMITTER_NAME}");
    let email = format!("user.email={FALLBACK_COMMITTER_EMAIL}");
    let mut args = Vec::new();
    if !has_git_identity(repo) {
        args.extend(["-c", &name, "-c", &email]);
    }
    args.extend(["commit-tree", "--no-gpg-sign", tree, "-m", message]);
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    Ok(git_stdout(repo, &args)?.trim().to_string())
}

/// `--numstat -z` writes added, deleted and path separated by tabs. An
/// empty path introduces a rename with two more NUL-terminated fields.
pub(crate) fn parse_numstat<T>(
    numstat: &str,
    file: impl Fn(String, Option<String>, Option<ChangedLines>) -> T,
) -> Result<Vec<T>, GitError> {
    let invalid = || GitError::Io("invalid git diff --numstat record".into());
    let mut fields = numstat.split_terminator('\0');
    let mut files = Vec::new();
    while let Some(record) = fields.next() {
        let (added, rest) = record.split_once('\t').ok_or_else(invalid)?;
        let (removed, path) = rest.split_once('\t').ok_or_else(invalid)?;
        let lines = match (added, removed) {
            ("-", "-") => None,
            _ => Some(ChangedLines {
                added: added.parse().map_err(|_| invalid())?,
                removed: removed.parse().map_err(|_| invalid())?,
            }),
        };
        let (old_path, path) = if path.is_empty() {
            let old = fields.next().ok_or_else(invalid)?;
            (Some(old.to_owned()), fields.next().ok_or_else(invalid)?)
        } else {
            (None, path)
        };
        files.push(file(path.to_owned(), old_path, lines));
    }
    Ok(files)
}

/// Patch flags pinned against Machine configuration (`color.diff`, external
/// drivers, `diff.noprefix`, `diff.mnemonicPrefix`), so the counts and the Diff
/// read the same patch.
pub(crate) const PINNED_PATCH_FLAGS: [&str; 4] = [
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// Commit a checkout's source changes, untracked included, onto HEAD without
/// touching its index, worktree or branch. Returns the commit.
pub(crate) fn snapshot_source_changes(path: &Path) -> Result<String, GitError> {
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    let current = git_stdout(
        path,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?;
    let with_index = |command: &mut Command| {
        command.env("GIT_INDEX_FILE", &index);
    };
    if fs::copy(current.trim(), &index).is_err() {
        git_stdout_inheriting(path, &["read-tree", "HEAD"], &with_index)?;
    }
    git_stdout_inheriting(path, &["add", "-A"], &with_index)?;
    let tree = git_stdout_inheriting(path, &["write-tree"], &with_index)?;
    let message = format!("lf worktree prune: source changes in {}", path.display());
    commit_tree(path, tree.trim(), Some("HEAD"), &message)
}

/// Fetch origin/main_branch and reset the local branch to that exact commit.
///
/// This helper discards unpublished branch history. Ordinary
/// checkout refreshes use `ops::checkout::refresh_main` to preserve local work.
///
/// If `main_branch` is checked out in any worktree, that worktree is reset to
/// `origin/main_branch` (dirty state is stashed first and popped afterward).
/// Resetting via `git update-ref` alone would advance the ref while leaving
/// the main worktree's index and working tree at the old commit, which
/// produces a phantom-dirty `git status` until the next checkout.
///
/// Returns true if up-to-date or updated, false if the local branch can't be
/// synced.
pub fn sync_main(repo: &Path, main_branch: &str) -> Result<bool, GitError> {
    let output = run_git(repo, &["fetch", "origin", main_branch])?;
    if !output.status.success() {
        return Err(GitError::CommandFailed {
            command: format!("git fetch origin {}", main_branch),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        });
    }

    let origin_ref = format!("origin/{}", main_branch);
    let local_ref = format!("refs/heads/{}", main_branch);

    // Prefer resetting inside whichever worktree has the branch checked out,
    // so HEAD, index, and working tree stay in lockstep.
    let target = if current_branch(repo)? == Some(main_branch.to_string()) {
        Some(repo.to_path_buf())
    } else {
        find_worktree_for_branch(repo, main_branch)?
    };

    if let Some(main_worktree) = target {
        return reset_worktree_to(&main_worktree, &origin_ref);
    }

    // Branch isn't checked out anywhere — safe to move the ref directly.
    let output = run_git(repo, &["update-ref", &local_ref, &origin_ref])?;
    if !output.status.success() {
        tracing::warn!(
            "Failed to update local {} to match {}",
            main_branch,
            origin_ref
        );
    }
    Ok(output.status.success())
}

/// Reset `worktree` to `target_ref`, preserving genuine local-only edits.
///
/// Dirty state is stashed before the hard reset. The stash is only popped back
/// when the dirty paths are disjoint from the paths the reset itself rewrites
/// (`HEAD..target_ref`). Popping a stash across an *overlapping* reset — e.g.
/// when the default branch just absorbed a merge that rewrote the same files —
/// does a 3-way merge that can silently resurrect stale content and revert the
/// merged work. When the paths overlap we leave the edits in a named stash for
/// deliberate recovery rather than corrupt the freshly-synced tree.
fn reset_worktree_to(worktree: &Path, target_ref: &str) -> Result<bool, GitError> {
    let status = run_git(worktree, &["status", "--porcelain"])?;
    let dirty_paths = if status.status.success() {
        porcelain_paths(&String::from_utf8_lossy(&status.stdout))
    } else {
        Vec::new()
    };

    let mut stashed = false;
    if !dirty_paths.is_empty() {
        let stash = run_git(
            worktree,
            &[
                "stash",
                "push",
                "--include-untracked",
                "-m",
                "sync_main: auto-stash",
            ],
        )?;
        stashed = stash.status.success();
        if !stashed {
            // Stash can fail during a conflicted merge or with odd index state.
            // Log and continue — the reset will clear the bad state.
            tracing::warn!(
                "sync_main: stash failed in {}: {}",
                worktree.display(),
                String::from_utf8_lossy(&stash.stderr).trim()
            );
        }
    }

    // Capture what the reset will rewrite while HEAD still points at the old tip.
    let changed = changed_paths(worktree, target_ref);

    let reset = run_git(worktree, &["reset", "--hard", target_ref])?;
    let ok = reset.status.success();

    if stashed {
        if dirty_paths.iter().any(|p| changed.contains(p)) {
            tracing::warn!(
                "sync_main: {} had local edits to paths the default branch also \
                 rewrote; left them in a stash (\"sync_main: auto-stash\") rather than \
                 popping over the synced tree. Recover with `git stash pop`.",
                worktree.display()
            );
        } else {
            let pop = run_git(worktree, &["stash", "pop"])?;
            if !pop.status.success() {
                tracing::warn!(
                    "sync_main: stash pop failed in {}; stash preserved",
                    worktree.display()
                );
            }
        }
    }

    Ok(ok)
}

/// Paths reported by `git status --porcelain`, including both sides of a rename.
fn porcelain_paths(output: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in output.lines() {
        if line.len() < 4 {
            continue;
        }
        let rest = &line[3..];
        match rest.split_once(" -> ") {
            Some((from, to)) => {
                paths.push(unquote_path(from));
                paths.push(unquote_path(to));
            }
            None => paths.push(unquote_path(rest)),
        }
    }
    paths
}

/// Paths that differ between the worktree's current `HEAD` and `target_ref`.
/// Returns empty on any git failure — callers treat "unknown" as "no overlap".
fn changed_paths(worktree: &Path, target_ref: &str) -> Vec<String> {
    let Ok(output) = run_git(worktree, &["diff", "--name-only", "HEAD", target_ref]) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn unquote_path(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(trimmed)
        .to_string()
}

fn normalized_worktree_path(repo: &Path, path: &Path) -> PathBuf {
    if let Ok(path) = path.canonicalize() {
        return path;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        repo.join(path)
    };
    let Some(name) = absolute.file_name() else {
        return absolute;
    };
    absolute
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .map(|parent| parent.join(name))
        .unwrap_or(absolute)
}

fn worktree_lease_path(repo: &Path, path: &Path) -> Result<PathBuf, GitError> {
    let common_dir = git_stdout(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let lock_dir = PathBuf::from(common_dir.trim())
        .join("loopflow")
        .join("worktree-locks");
    fs::create_dir_all(&lock_dir)?;
    let path = normalized_worktree_path(repo, path);
    let digest = hex::encode(Sha256::digest(path.as_os_str().as_encoded_bytes()));
    Ok(lock_dir.join(format!("{digest}.lock")))
}

pub(crate) fn acquire_worktree_lease(
    repo: &Path,
    path: &Path,
    owner: &str,
) -> Result<WorktreeLease, GitError> {
    acquire_worktree_lease_wait(repo, path, owner, Duration::ZERO)
}

pub(crate) fn acquire_worktree_lease_wait(
    repo: &Path,
    path: &Path,
    owner: &str,
    timeout: Duration,
) -> Result<WorktreeLease, GitError> {
    let lock_path = worktree_lease_path(repo, path)?;
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)?;
    let deadline = Instant::now() + timeout;
    while let Err(error) = fs2::FileExt::try_lock_exclusive(&file) {
        if error.kind() == std::io::ErrorKind::WouldBlock {
            if Instant::now() < deadline {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            let active_owner = fs::read_to_string(&lock_path)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "another active operation".to_string());
            return Err(GitError::CommandFailed {
                command: "acquire worktree lease".to_string(),
                stderr: format!(
                    "{} is owned by {active_owner}",
                    normalized_worktree_path(repo, path).display()
                ),
            });
        }
        return Err(error.into());
    }
    file.set_len(0)?;
    file.write_all(owner.as_bytes())?;
    file.write_all(b"\n")?;
    file.flush()?;
    Ok(WorktreeLease {
        path: normalized_worktree_path(repo, path),
        file,
    })
}

pub fn worktree_remove(repo: &Path, path: &Path, force: bool) -> Result<(), GitError> {
    let lease = acquire_worktree_lease(repo, path, "worktree removal")?;
    worktree_remove_owned(repo, path, force, &lease)
}

pub(crate) fn worktree_remove_owned(
    repo: &Path,
    path: &Path,
    force: bool,
    lease: &WorktreeLease,
) -> Result<(), GitError> {
    let path = normalized_worktree_path(repo, path);
    if lease.path != path {
        return Err(GitError::CommandFailed {
            command: "remove owned worktree".to_string(),
            stderr: format!("lease does not own {}", path.display()),
        });
    }
    let path_str = path.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(path_str.as_ref());
    let fd = lease.file.as_raw_fd();
    let output = run_git_inheriting(repo, &args, &|command| {
        // SAFETY: the lease outlives the launch, and fcntl is async-signal-safe.
        // Git holds the lease until removal finishes even if lf exits first.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    })?;
    if !output.status.success() {
        return Err(GitError::CommandFailed {
            command: format!("git {}", args.join(" ")),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        });
    }
    Ok(())
}

/// Admin-dir file recording that lf created a worktree. Git removes it with
/// the worktree; the working tree never sees it.
const LF_CREATED_MARKER: &str = "loopflow-created";

/// Record that lf just created the worktree at `path`. Every creation calls
/// this; a checkout lf adopted stays unmarked and keeps Claude's own dialog.
pub(crate) fn mark_lf_created(path: &Path) {
    if let Err(error) = _write_lf_created(path) {
        tracing::warn!(path = %path.display(), %error, "failed to mark worktree as lf-created");
    }
}

fn _write_lf_created(path: &Path) -> Result<(), GitError> {
    let marker = git_stdout(path, &["rev-parse", "--git-path", LF_CREATED_MARKER])?;
    fs::write(path.join(marker.trim()), "")?;
    Ok(())
}

/// The real-path root of the worktree containing `cwd`, when lf created it.
/// Git resolves symlinks in `--show-toplevel`, matching Claude's config keys.
pub(crate) fn lf_created_worktree(cwd: &Path) -> Option<PathBuf> {
    let output = git_stdout(
        cwd,
        &[
            "rev-parse",
            "--show-toplevel",
            "--git-path",
            LF_CREATED_MARKER,
        ],
    )
    .ok()?;
    let mut lines = output.lines();
    let root = lines.next()?;
    cwd.join(lines.next()?)
        .is_file()
        .then(|| PathBuf::from(root))
}

/// Read a file's contents at a given revision.
/// Returns `None` if the path does not exist at that revision.
pub fn show_file(repo: &Path, rev: &str, path: &str) -> Result<Option<String>, GitError> {
    let output = run_git(repo, &["show", &format!("{rev}:{path}")])?;
    if output.status.success() {
        Ok(Some(String::from_utf8_lossy(&output.stdout).into_owned()))
    } else {
        Ok(None)
    }
}

/// Get the SHA for a ref (branch, tag, HEAD, etc.).
pub fn rev_parse(repo: &Path, refspec: &str) -> Result<String, GitError> {
    if refspec == "HEAD" {
        if let Ok(Located::Found(layout)) = locate(repo) {
            if let Some(sha) = layout.head() {
                return Ok(sha);
            }
        }
    }
    let sha = git_stdout(repo, &["rev-parse", refspec])?
        .trim()
        .to_string();
    Ok(sha)
}

/// Check if a branch has any commits not in target.
pub fn has_commits_beyond(repo: &Path, branch: &str, target: &str) -> Result<bool, GitError> {
    let branch_sha = rev_parse(repo, branch)?;
    let base_sha = merge_base(repo, branch, target)?;
    Ok(branch_sha != base_sha)
}

/// Merge one target tree, retaining branch history. A squash-landed stack uses
/// its recorded fork as the comparison base without adding synthetic ancestry.
pub fn merge(
    worktree: &Path,
    target: &str,
    fork_base: Option<&str>,
) -> Result<MergeResult, GitError> {
    if let Some(state) = intervention_state(worktree)? {
        return Err(GitError::CommandFailed {
            command: "git merge".to_string(),
            stderr: format!("refusing to merge while a {state} operation is in progress"),
        });
    }
    let target_sha = rev_parse(worktree, target)?;
    let target = target_sha.as_str();
    let comparison_base = match fork_base {
        Some(base) if stack_needs_fork_comparison(worktree, base, target)? => Some(base),
        _ => None,
    };
    if comparison_base.is_none() && is_ancestor(worktree, target, "HEAD")? {
        return Ok(MergeResult {
            success: true,
            conflicts: None,
            new_head: Some(rev_parse(worktree, "HEAD")?),
        });
    }
    let comparison = match comparison_base {
        Some(base) => {
            let tree = rev_parse(worktree, &format!("{target}^{{tree}}"))?;
            Some(
                git_stdout(
                    worktree,
                    &[
                        "commit-tree",
                        &tree,
                        "-p",
                        base,
                        "-m",
                        "lf sync: stack comparison tree",
                    ],
                )?
                .trim()
                .to_string(),
            )
        }
        _ => None,
    };
    let merge_target = comparison.as_deref().unwrap_or(target);
    let output = run_git(
        worktree,
        &[
            "-c",
            "rerere.enabled=true",
            "-c",
            "rerere.autoupdate=false",
            "merge",
            "--no-ff",
            "--no-commit",
            merge_target,
        ],
    )?;
    if intervention_state(worktree)? == Some("merge") {
        // Git has populated the index/worktree with its normal three-way merge.
        // Record the real target before either committing or handing off recovery.
        write_merge_target(worktree, target)?;
        if output.status.success() {
            return continue_merge(worktree, None);
        }
    } else if !output.status.success() {
        return Err(GitError::CommandFailed {
            command: "git merge".to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        });
    }
    let conflicts = list_conflicts(worktree)?;
    Ok(MergeResult {
        success: output.status.success(),
        conflicts: (!conflicts.is_empty()).then_some(conflicts),
        new_head: output
            .status
            .success()
            .then(|| rev_parse(worktree, "HEAD"))
            .transpose()?,
    })
}

fn write_merge_target(worktree: &Path, target: &str) -> Result<(), GitError> {
    let directory = absolute_git_dir(worktree)?;
    fs::write(directory.join("MERGE_HEAD"), format!("{target}\n"))?;
    fs::write(directory.join("MERGE_MSG"), format!("Merge {target}\n"))?;
    Ok(())
}

/// Stage the resolved conflict paths and complete an in-progress merge.
pub fn continue_merge(worktree: &Path, target: Option<&str>) -> Result<MergeResult, GitError> {
    if let Some(target) = target {
        // Also runs after owner death between Git's merge and target replacement.
        write_merge_target(worktree, target)?;
    }
    let conflicts = list_conflicts(worktree)?;
    if !conflicts.is_empty() {
        let output = Command::new("git")
            .arg("-C")
            .arg(worktree)
            .args(["add", "--"])
            .args(&conflicts)
            .output()?;
        if !output.status.success() {
            return Err(GitError::CommandFailed {
                command: "git add -- <resolved conflicts>".to_string(),
                stderr: String::from_utf8_lossy(&output.stderr).to_string(),
            });
        }
    }

    let output = run_git(
        worktree,
        &[
            "-c",
            "rerere.enabled=true",
            "-c",
            "rerere.autoupdate=false",
            "-c",
            "core.editor=true",
            "commit",
            "--no-edit",
        ],
    )?;
    if output.status.success() {
        return Ok(MergeResult {
            success: true,
            conflicts: None,
            new_head: Some(rev_parse(worktree, "HEAD")?),
        });
    }

    let conflicts = list_conflicts(worktree)?;
    Ok(MergeResult {
        success: false,
        conflicts: (!conflicts.is_empty()).then_some(conflicts),
        new_head: None,
    })
}

/// Conflict paths whose current resolution was not supplied by rerere.
///
/// Loopflow keeps rerere auto-staging disabled. An empty result while Git still
/// reports unmerged paths means every conflict path was populated from a
/// previously reviewed resolution and may be staged explicitly for continue.
pub fn rerere_remaining(worktree: &Path) -> Result<Vec<PathBuf>, GitError> {
    let output = run_git(
        worktree,
        &[
            "-c",
            "rerere.enabled=true",
            "-c",
            "rerere.autoupdate=false",
            "rerere",
            "remaining",
        ],
    )?;
    if !output.status.success() {
        return Err(GitError::CommandFailed {
            command: "git rerere remaining".to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(PathBuf::from)
        .collect())
}

/// Abort an in-progress merge and restore its original state.
pub fn abort_merge(worktree: &Path) -> Result<(), GitError> {
    git_stdout(worktree, &["merge", "--abort"])?;
    Ok(())
}

/// `Some(kind)` when the worktree is mid-rebase, merge, cherry-pick, revert, or
/// bisect — a crash boundary a Task recovery must not adopt. Reads the
/// worktree's own git dir (`git rev-parse --absolute-git-dir`) so linked
/// worktrees inspect their private state, not the shared main repo.
pub fn intervention_state(worktree: &Path) -> Result<Option<&'static str>, GitError> {
    let git_dir = absolute_git_dir(worktree)?;
    let present = |name: &str| std::fs::metadata(git_dir.join(name)).is_ok();
    if present("rebase-merge") || present("rebase-apply") {
        return Ok(Some("rebase"));
    }
    if present("MERGE_HEAD") {
        return Ok(Some("merge"));
    }
    if present("CHERRY_PICK_HEAD") {
        return Ok(Some("cherry-pick"));
    }
    if present("REVERT_HEAD") {
        return Ok(Some("revert"));
    }
    if present("BISECT_LOG") {
        return Ok(Some("bisect"));
    }
    Ok(None)
}

/// The checkout-relative `paths` git ignores, judged by `git check-ignore` at `root`.
/// Tracked paths are never ignored.
pub(crate) fn ignored_paths<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a str>,
) -> std::io::Result<HashSet<String>> {
    // File-backed input avoids a pipe deadlock for batches larger than a pipe buffer.
    let mut input = tempfile::tempfile()?;
    let mut empty = true;
    for path in paths {
        input.write_all(path.as_bytes())?;
        input.write_all(b"\0")?;
        empty = false;
    }
    if empty {
        return Ok(HashSet::new());
    }
    input.rewind()?;
    let output = Command::new("git")
        .current_dir(root)
        .args(["check-ignore", "--stdin", "-z"])
        .stdin(input)
        .output()?;
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(std::io::Error::other(format!(
            "cannot read ignored paths: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

pub fn absolute_git_dir(worktree: &Path) -> Result<PathBuf, GitError> {
    let raw = git_stdout(worktree, &["rev-parse", "--absolute-git-dir"])?;
    Ok(PathBuf::from(raw.trim()))
}

pub fn create_branch(worktree: &Path, name: &str) -> Result<BranchInfo, GitError> {
    let old_branch = git_stdout(worktree, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();
    let old_head = git_stdout(worktree, &["rev-parse", "HEAD"])?
        .trim()
        .to_string();
    git_stdout(worktree, &["checkout", "-b", name])?;

    Ok(BranchInfo {
        old_branch,
        old_head,
        new_branch: name.to_string(),
    })
}

/// List file paths changed between two commits.
pub fn diff_names(repo: &Path, old: &str, new: &str) -> Result<Vec<PathBuf>, GitError> {
    let output = git_stdout(repo, &["diff", "--name-only", old, new])?;
    Ok(output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .collect())
}

/// Add a Git ignore rule in `info/exclude`, shared by the repository's linked
/// worktrees.
///
/// # Errors
/// Returns the I/O failure when Git can't run or the exclude file can't be written.
pub fn exclude(repo_root: &Path, entry: &str) -> io::Result<()> {
    replace_exclude(repo_root, None, entry)
}

pub(crate) fn replace_exclude(
    repo_root: &Path,
    former: Option<&str>,
    entry: &str,
) -> io::Result<()> {
    let path = match worktrees::git_common_dir(repo_root) {
        Ok(common) => common.join("info/exclude"),
        // Outside a Git checkout nothing can commit the file.
        Err(GitError::CommandFailed { .. }) => return Ok(()),
        Err(error) => return Err(io::Error::other(error)),
    };
    let read = || match fs::read(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        result => result,
    };
    if updated_excludes(read()?, former, entry).is_some() {
        // Another worktree may install a different rule before we hold the lock.
        let _lock = crate::config::files::lock(&path).map_err(io::Error::other)?;
        if let Some(bytes) = updated_excludes(read()?, former, entry) {
            crate::config::files::atomic_write(&path, &bytes).map_err(io::Error::other)?;
        }
    }
    Ok(())
}

fn updated_excludes(mut bytes: Vec<u8>, former: Option<&str>, entry: &str) -> Option<Vec<u8>> {
    let lines = bytes.split_inclusive(|byte| *byte == b'\n');
    let matches = |line: &[u8], rule: &str| {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        line.strip_suffix(b"\r").unwrap_or(line) == rule.as_bytes()
    };
    // gitignore(5) already roots patterns with a middle slash. A trailing
    // slash alone doesn't count: target/ also matches nested directories.
    let equivalent = entry
        .strip_prefix('/')
        .filter(|rest| !rest.starts_with(['#', '!']) && rest.trim_end_matches('/').contains('/'));
    let same_rule =
        |line: &[u8]| matches(line, entry) || equivalent.is_some_and(|old| matches(line, old));
    let obsolete = |line: &[u8]| former.is_some_and(|old| matches(line, old));
    let mut last = None;
    let mut changed = false;
    for (index, line) in lines.clone().enumerate() {
        if same_rule(line) {
            changed |= last.is_some() || !matches(line, entry);
            last = Some(index);
        } else {
            changed |= obsolete(line);
        }
    }
    if changed {
        // Git's last match wins. Moving the rule past a negation changes it.
        let mut result = Vec::with_capacity(bytes.len() + 1);
        for (index, line) in lines.enumerate() {
            if Some(index) == last {
                if !matches(line, entry) {
                    result.push(b'/');
                }
                result.extend_from_slice(line);
            } else if !same_rule(line) && !obsolete(line) {
                result.extend_from_slice(line);
            }
        }
        bytes = result;
    } else if last.is_some() {
        return None;
    }
    if last.is_none() {
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend(entry.as_bytes());
        bytes.push(b'\n');
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn exclude_keeps_the_last_equivalent_rule_in_place() {
        let entry = "/.lf/prompts/";
        for first in ["", "/.lf/prompts/\n", ".lf/prompts/\n"] {
            let input = format!("{first}# keep\r\n.lf/prompts/\r\n!.lf/prompts/");
            let updated = updated_excludes(input.into_bytes(), None, entry).unwrap();
            assert_eq!(updated, b"# keep\r\n/.lf/prompts/\r\n!.lf/prompts/");
            assert_eq!(updated_excludes(updated, None, entry), None);
        }
    }

    #[test]
    fn exclude_preserves_rules_that_match_at_any_depth() {
        let updated = updated_excludes(b"target/".to_vec(), None, "/target/").unwrap();
        assert_eq!(updated, b"target/\n/target/\n");
    }

    #[test]
    fn exclude_preserves_comments_and_negations() {
        for rule in ["#local/logs", "!local/logs"] {
            let entry = format!("/{rule}");
            let updated = updated_excludes(rule.as_bytes().to_vec(), None, &entry).unwrap();
            assert_eq!(updated, format!("{rule}\n{entry}\n").as_bytes());
        }
    }

    #[test]
    fn exclude_both_prompt_spellings_leave_nested_files_visible() {
        for rule in [".lf/prompts/", crate::prompt::PROMPTS_EXCLUDE_ENTRY] {
            let repo = init_repo();
            let root = repo.path();
            fs::write(root.join(".git/info/exclude"), rule).unwrap();
            for dir in [".lf/prompts", "sub/.lf/prompts"] {
                fs::create_dir_all(root.join(dir)).unwrap();
                fs::write(root.join(dir).join("x"), "prompt").unwrap();
            }
            git_stdout(root, &["add", "-A"]).unwrap();
            assert_eq!(
                git_stdout(root, &["ls-files"]).unwrap().trim(),
                "sub/.lf/prompts/x"
            );
        }
    }

    #[test]
    fn numstat_preserves_path_separators_and_binary_renames() {
        let records = parse_numstat(
            "2\t1\tplain\tname\0-\t-\t\0old\tname\0new\nname\0",
            |path, old_path, lines| (path, old_path, lines),
        )
        .unwrap();
        assert_eq!(
            records,
            [
                (
                    "plain\tname".into(),
                    None,
                    Some(ChangedLines {
                        added: 2,
                        removed: 1
                    })
                ),
                ("new\nname".into(), Some("old\tname".into()), None),
            ]
        );
    }

    #[test]
    fn layout_read_from_disk_agrees_with_git() {
        let repo = init_repo();
        let main = repo.path();
        commit_file(main, "a", "one");
        let side = main.join("side");
        git_stdout(main, &["worktree", "add", "-b", "side", "side"]).unwrap();
        fs::create_dir_all(side.join("deep/er")).unwrap();
        let agree = |checkout: &Path| {
            let common = git_stdout(
                checkout,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .unwrap();
            let head = git_stdout(checkout, &["rev-parse", "HEAD"]).unwrap();
            let before = crate::observe::thread_spawns();
            assert_eq!(
                worktrees::git_common_dir(checkout).unwrap(),
                Path::new(common.trim())
            );
            assert_eq!(rev_parse(checkout, "HEAD").unwrap(), head.trim());
            assert_eq!(crate::observe::thread_spawns(), before);
        };
        agree(main);
        agree(&side.join("deep/er"));
        commit_file(&side, "a", "two");
        git_stdout(main, &["pack-refs", "--all"]).unwrap();
        agree(&side);
        git_stdout(main, &["checkout", "--detach"]).unwrap();
        agree(main);
    }

    pub(super) fn init_repo() -> TempDir {
        let dir = tempfile::tempdir().expect("create temp dir");
        git_stdout(dir.path(), &["init", "-b", "main"]).expect("git init");
        git_stdout(
            dir.path(),
            &["config", "user.email", "loopflow@example.com"],
        )
        .expect("set user.email");
        git_stdout(dir.path(), &["config", "user.name", "Loopflow"]).expect("set user.name");
        dir
    }

    fn commit_file(repo: &Path, name: &str, content: &str) {
        let path = repo.join(name);
        fs::write(&path, content).expect("write file");
        git_stdout(repo, &["add", name]).expect("git add");
        git_stdout(repo, &["commit", "-m", &format!("add {}", name)]).expect("git commit");
    }

    #[test]
    fn worktree_root_agrees_with_git_without_launching_it() {
        let repo = init_repo();
        commit_file(repo.path(), "a.txt", "a");
        let nested = repo.path().join("src/deep");
        fs::create_dir_all(&nested).expect("create nested dir");
        let linked = tempfile::tempdir().expect("create temp dir");
        let linked_root = linked.path().join("linked");
        git_stdout(
            repo.path(),
            &[
                "worktree",
                "add",
                "-b",
                "side",
                linked_root.to_str().unwrap(),
            ],
        )
        .expect("git worktree add");
        let alias = linked.path().join("alias");
        std::os::unix::fs::symlink(&nested, &alias).expect("symlink");

        for path in [
            repo.path(),
            nested.as_path(),
            linked_root.as_path(),
            alias.as_path(),
        ] {
            let expected = git_stdout(path, &["rev-parse", "--show-toplevel"]).expect("git root");
            assert_eq!(
                worktree_root(path).expect("root"),
                PathBuf::from(expected.trim())
            );
        }
        // Git's own directory, a plain directory and a retired checkout are not work trees.
        assert!(worktree_root(&repo.path().join(".git/refs")).is_err());
        assert!(worktree_root(linked.path()).is_err());
        assert!(worktree_root(&linked.path().join("retired")).is_err());
    }

    #[test]
    fn waiting_for_worktree_lease_never_displaces_its_owner() {
        let repo = init_repo();
        let lease = acquire_worktree_lease(repo.path(), repo.path(), "active repair").unwrap();
        let error = acquire_worktree_lease_wait(
            repo.path(),
            repo.path(),
            "cleanup",
            Duration::from_millis(50),
        )
        .unwrap_err();
        assert!(error.to_string().contains("owned by active repair"));
        assert!(repo.path().exists());
        drop(lease);
        assert!(acquire_worktree_lease(repo.path(), repo.path(), "cleanup").is_ok());
    }

    #[test]
    fn commit_supplies_fallback_identity_when_none_configured() {
        // Isolate from the developer's global/system git identity so the
        // no-identity path (as on a CI runner) is exercised deterministically.
        let _env =
            crate::test_ambient::EnvGuard::snapshot(&["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"]);
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_SYSTEM", "/dev/null");

        let dir = tempfile::tempdir().expect("create temp dir");
        git_stdout(dir.path(), &["init", "-b", "main"]).expect("git init");
        assert!(
            !has_git_identity(dir.path()),
            "test repo should start with no identity"
        );

        fs::write(dir.path().join("README.md"), "hello").expect("write file");
        stage_all(dir.path()).expect("stage");
        commit(dir.path(), "add readme", &|_| {})
            .expect("commit should succeed without configured identity");

        let email =
            git_stdout(dir.path(), &["log", "-1", "--format=%ae"]).expect("read author email");
        assert_eq!(email.trim(), FALLBACK_COMMITTER_EMAIL);
        let name =
            git_stdout(dir.path(), &["log", "-1", "--format=%an"]).expect("read author name");
        assert_eq!(name.trim(), FALLBACK_COMMITTER_NAME);
    }

    #[test]
    fn git_create_branch_records_old_state() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");

        let info = create_branch(repo.path(), "feature").expect("create branch");
        assert_eq!(info.old_branch, "main");
        assert_eq!(info.new_branch, "feature");
        assert!(!info.old_head.is_empty());
    }

    #[test]
    fn git_merge_succeeds_on_linear_history() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");
        create_branch(repo.path(), "feature").expect("create branch");
        commit_file(repo.path(), "feature.txt", "feature");

        git_stdout(repo.path(), &["checkout", "main"]).expect("checkout main");
        commit_file(repo.path(), "main.txt", "main");

        git_stdout(repo.path(), &["checkout", "feature"]).expect("checkout feature");
        let result = merge(repo.path(), "main", None).expect("merge");
        assert!(result.success);
        assert!(result.new_head.is_some());
    }

    #[test]
    fn git_merge_can_preserve_and_continue_conflicts() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "base\n");
        create_branch(repo.path(), "feature").expect("create branch");
        fs::write(repo.path().join("README.md"), "feature\n").expect("write feature");
        git_stdout(repo.path(), &["add", "README.md"]).expect("stage feature");
        git_stdout(repo.path(), &["commit", "-m", "feature change"]).expect("commit feature");

        git_stdout(repo.path(), &["checkout", "main"]).expect("checkout main");
        fs::write(repo.path().join("README.md"), "main\n").expect("write main");
        git_stdout(repo.path(), &["add", "README.md"]).expect("stage main");
        git_stdout(repo.path(), &["commit", "-m", "main change"]).expect("commit main");
        git_stdout(repo.path(), &["checkout", "feature"]).expect("checkout feature");

        let conflicted = merge(repo.path(), "main", None).expect("start manual merge");
        assert!(!conflicted.success);
        assert_eq!(conflicted.conflicts, Some(vec![PathBuf::from("README.md")]));
        assert_eq!(list_conflicts(repo.path()).unwrap().len(), 1);

        fs::write(repo.path().join("README.md"), "main\nfeature\n").expect("resolve conflict");
        let completed = continue_merge(repo.path(), None).expect("continue merge");
        assert!(completed.success);
        assert_eq!(
            current_branch(repo.path()).unwrap(),
            Some("feature".to_string())
        );
        assert_eq!(
            fs::read_to_string(repo.path().join("README.md")).unwrap(),
            "main\nfeature\n"
        );
    }

    #[test]
    fn git_is_ancestor_returns_true_when_merged() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");
        let base_commit = git_stdout(repo.path(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        create_branch(repo.path(), "feature").expect("create branch");
        commit_file(repo.path(), "feature.txt", "feature");

        // feature is ahead of base_commit, so base_commit is ancestor of feature
        assert!(is_ancestor(repo.path(), &base_commit, "feature").unwrap());

        // feature is not an ancestor of base_commit
        assert!(!is_ancestor(repo.path(), "feature", &base_commit).unwrap());
    }

    #[test]
    fn git_is_ancestor_after_merge() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");

        create_branch(repo.path(), "feature").expect("create branch");
        commit_file(repo.path(), "feature.txt", "feature");
        let feature_head = git_stdout(repo.path(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // Merge feature into main
        git_stdout(repo.path(), &["checkout", "main"]).expect("checkout main");
        git_stdout(repo.path(), &["merge", "feature", "--no-ff", "-m", "merge"]).expect("merge");

        // Now feature is an ancestor of main
        assert!(is_ancestor(repo.path(), &feature_head, "main").unwrap());
    }

    #[test]
    fn git_checkout_switches_branches() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");

        git_stdout(repo.path(), &["checkout", "-b", "feature"]).expect("create feature");
        assert_eq!(
            current_branch(repo.path()).unwrap(),
            Some("feature".to_string())
        );

        checkout(repo.path(), "main").expect("checkout main");
        assert_eq!(
            current_branch(repo.path()).unwrap(),
            Some("main".to_string())
        );
    }

    #[test]
    fn git_current_branch_detached_head() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");
        let commit = git_stdout(repo.path(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // Detach HEAD
        git_stdout(repo.path(), &["checkout", &commit]).expect("detach");
        assert_eq!(current_branch(repo.path()).unwrap(), None);
    }

    #[test]
    fn git_get_default_branch_falls_back_to_main() {
        let repo = init_repo();
        let branch = get_default_branch(repo.path()).expect("default branch");
        assert_eq!(branch, "main");
    }

    #[test]
    fn git_get_default_branch_uses_the_standalone_branch_without_main() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");
        git_stdout(repo.path(), &["branch", "-m", "demo"]).unwrap();
        assert_eq!(get_default_branch(repo.path()).unwrap(), "demo");
        git_stdout(repo.path(), &["branch", "main"]).unwrap();
        assert_eq!(get_default_branch(repo.path()).unwrap(), "main");
    }

    #[test]
    fn git_get_default_branch_prefers_existing_configured_branch() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");
        git_stdout(repo.path(), &["branch", "trunk"]).unwrap();
        git_stdout(repo.path(), &["config", "init.defaultBranch", "trunk"]).unwrap();
        assert_eq!(get_default_branch(repo.path()).unwrap(), "trunk");
    }

    #[test]
    fn git_is_clean_tracks_changes() {
        let repo = init_repo();
        assert!(is_clean(repo.path()).expect("clean repo"));

        let path = repo.path().join("dirty.txt");
        fs::write(&path, "dirty").expect("write file");
        assert!(!is_clean(repo.path()).expect("dirty repo"));
    }

    #[test]
    fn git_stage_all_and_commit() {
        let repo = init_repo();
        let path = repo.path().join("stage.txt");
        fs::write(&path, "staged").expect("write file");

        stage_all(repo.path()).expect("stage all");
        commit(repo.path(), "add staged", &|_| {}).expect("commit");
        assert!(is_clean(repo.path()).expect("clean after commit"));
    }

    #[test]
    fn git_push_with_upstream() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");

        let remote_dir = tempfile::tempdir().expect("remote dir");
        git_stdout(remote_dir.path(), &["init", "--bare"]).expect("init bare");
        git_stdout(
            repo.path(),
            &[
                "remote",
                "add",
                "origin",
                remote_dir.path().to_str().expect("remote path"),
            ],
        )
        .expect("add remote");

        git_stdout(repo.path(), &["checkout", "-b", "feature"]).expect("create feature");
        commit_file(repo.path(), "feature.txt", "feature");
        push_with_upstream(repo.path(), "origin", "feature").expect("push with upstream");

        // Verify upstream is set
        let tracking = git_stdout(
            repo.path(),
            &["rev-parse", "--abbrev-ref", "feature@{upstream}"],
        )
        .expect("get upstream");
        assert_eq!(tracking.trim(), "origin/feature");
        assert_eq!(
            origin_branch(repo.path()).unwrap().as_deref(),
            Some("feature")
        );
    }

    #[test]
    fn local_branch_deletion_retains_a_new_head() {
        let repo = loopflow_test_support::TestRepo::new();
        let path = repo.create_named_worktree("finished");
        let observed = rev_parse(&path, "HEAD").unwrap();
        std::fs::write(path.join("new-work"), "unpublished").unwrap();
        run_git(&path, &["add", "."]).unwrap();
        run_git(&path, &["commit", "-m", "new work"]).unwrap();
        let head = rev_parse(&path, "HEAD").unwrap();
        assert_ne!(head, observed);
        assert!(super::delete_local_branch_at(repo.path(), "finished", &head).is_err());
        worktree_remove(repo.path(), &path, false).unwrap();
        assert!(super::delete_local_branch_at(repo.path(), "finished", &observed).is_err());
        assert_eq!(rev_parse(repo.path(), "finished").unwrap(), head);
    }

    #[test]
    fn git_delete_local_branch() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");

        git_stdout(repo.path(), &["checkout", "-b", "feature"]).expect("create feature");
        commit_file(repo.path(), "feature.txt", "feature");
        checkout(repo.path(), "main").expect("checkout main");

        delete_local_branch(repo.path(), "feature").expect("delete branch");
    }

    #[test]
    fn git_rev_parse_returns_sha() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");

        let sha = rev_parse(repo.path(), "HEAD").expect("rev-parse HEAD");
        assert!(!sha.is_empty());
        assert!(sha.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn materialize_workspace_creates_a_branch_without_tracking_its_base() {
        let repo = init_repo();
        commit_file(repo.path(), "README.md", "hello");

        let parent = tempfile::tempdir().unwrap();
        let wt_path = parent.path().join("checkout with a trailing space ");
        git_stdout(repo.path(), &["config", "branch.autoSetupMerge", "always"]).unwrap();
        let store = crate::store::opening::open_ephemeral(&parent.path().join("db")).unwrap();
        let repo_id =
            crate::repository::location::ensure_repository(&store, repo.path().to_str().unwrap())
                .unwrap();
        let workspace = store
            .reserve_workspace(
                &repo_id,
                &wt_path,
                "new-feature",
                "main",
                "new-feature",
                None,
            )
            .unwrap();
        worktrees::materialize_workspace(
            repo.path(),
            &workspace,
            worktrees::WorktreeBranch::New {
                start_point: "main",
            },
            worktrees::CheckoutPurpose::Placement,
        )
        .expect("worktree add");

        assert_eq!(
            find_worktree_for_branch(repo.path(), "new-feature").unwrap(),
            Some(wt_path.canonicalize().unwrap())
        );

        // Verify branch was created
        let branch = current_branch(&wt_path).expect("get branch");
        assert_eq!(branch, Some("new-feature".to_string()));
        assert_eq!(
            git_stdout(
                &wt_path,
                &[
                    "for-each-ref",
                    "--format=%(upstream)",
                    "refs/heads/new-feature"
                ],
            )
            .unwrap()
            .trim(),
            ""
        );

        assert_eq!(
            lf_created_worktree(&wt_path),
            Some(wt_path.canonicalize().unwrap())
        );
        assert!(!wt_path.join(LF_CREATED_MARKER).exists());

        // Clean up
        worktree_remove(repo.path(), &wt_path, false).expect("remove worktree");
    }
}
