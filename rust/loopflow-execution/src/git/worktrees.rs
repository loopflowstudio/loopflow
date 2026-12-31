use crate::error::GitError;
use crate::git::worktree_name::WorktreeName;
use crate::git::{
    acquire_worktree_lease, current_branch, delete_local_branch_at, get_default_branch,
    git_mutation, git_stdout, git_stdout_bytes, is_clean, locate, rev_parse, worktree_remove_owned,
    Located,
};
use crate::naming::git_user;
use loopflow_storage::sqlite::workspaces::WorkspaceRecord;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeSegment(String);

impl WorktreeSegment {
    pub fn parse(raw: &str) -> Result<Self, PlacementError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(PlacementError::EmptySegment);
        }
        // Keep the sibling suffix and branch leaf unambiguous and shell-safe.
        if trimmed.contains('.') {
            return Err(PlacementError::DotsReserved(trimmed.to_string()));
        }
        Ok(Self(crate::naming::sanitize_for_branch(trimmed)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlacementStrategy {
    Create,
    CheckoutExisting,
    UseExistingWorktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlacementPlan {
    pub base_ref: String,
    pub branch: String,
    pub worktree_path: PathBuf,
    pub strategy: PlacementStrategy,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PlacementError {
    #[error("worktree segment cannot be empty")]
    EmptySegment,
    #[error("\"{0}\" is not a flat worktree name. Use a hyphen instead of a dot.")]
    DotsReserved(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum PullRequestState {
    Open,
    Closed,
    Merged,
}

/// Why prune removes a checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum WorktreePruneReason {
    Merged,
    ClosedPullRequest,
    /// A Done or Abandoned Task owns the checkout or its branch.
    FinishedTask {
        #[serde(deserialize_with = "Option::deserialize")]
        task: Option<String>,
    },
    /// No Task or PR, and neither HEAD nor its notes changed for this many days.
    Stale {
        days: u64,
    },
    /// `--all`: no unfinished Task or running process holds it.
    Unowned,
    /// Its Task moved to another Machine, which checked out the pushed branch.
    Moved {
        task: String,
        machine: String,
    },
}

impl std::fmt::Display for WorktreePruneReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Merged => write!(f, "PR merged"),
            Self::ClosedPullRequest => write!(f, "PR closed"),
            Self::FinishedTask { task: Some(task) } => write!(f, "Task {task} finished"),
            Self::FinishedTask { task: None } => write!(f, "branch of a finished Task"),
            Self::Stale { days } => write!(f, "no Task or PR, untouched for {days} days"),
            Self::Unowned => write!(f, "no unfinished Task"),
            Self::Moved { task, machine } => write!(f, "Task {task} runs on {machine}"),
        }
    }
}

/// Why prune keeps a checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum WorktreeKeepReason {
    /// The checkout running prune.
    Current,
    DefaultBranch,
    Persistent,
    UnfinishedTask {
        #[serde(deserialize_with = "Option::deserialize")]
        task: Option<String>,
    },
    UnfinishedTaskBranch,
    /// A running process has a file or directory open inside it.
    InUse,
    RunningSession {
        session: String,
    },
    DormantSession {
        session: String,
    },
    /// Tracked and non-ignored changes.
    Dirty {
        files: usize,
    },
    OpenPullRequest,
    PullRequestUnknown,
    Detached,
    /// HEAD moved or notes changed within the stale window.
    Recent {
        days: u64,
    },
}

impl WorktreeKeepReason {
    /// Kept by default, removed by `--all`.
    pub fn releasable(&self) -> bool {
        matches!(
            self,
            Self::Dirty { .. }
                | Self::OpenPullRequest
                | Self::PullRequestUnknown
                | Self::Detached
                | Self::Recent { .. }
        )
    }
}

impl std::fmt::Display for WorktreeKeepReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Current => write!(f, "current checkout"),
            Self::DefaultBranch => write!(f, "default branch"),
            Self::Persistent => write!(f, "persistent"),
            Self::UnfinishedTask { task: Some(task) } => write!(f, "Task {task} is unfinished"),
            Self::UnfinishedTask { task: None } => write!(f, "an unfinished Task's checkout"),
            Self::UnfinishedTaskBranch => write!(f, "branch of an unfinished Task"),
            Self::RunningSession { session } => write!(f, "Session {session} is running"),
            Self::DormantSession { session } => write!(f, "Session {session} can be resumed"),
            Self::InUse => write!(f, "in use by a running process"),
            Self::Dirty { files: 1 } => write!(f, "dirty: 1 source change"),
            Self::Dirty { files } => write!(f, "dirty: {files} source changes"),
            Self::OpenPullRequest => write!(f, "open PR"),
            Self::PullRequestUnknown => write!(f, "GitHub PR state unavailable"),
            Self::Detached => write!(f, "detached HEAD"),
            Self::Recent { days } => write!(f, "no Task or PR, touched {days} days ago"),
        }
    }
}

/// What this machine's Task registries and processes hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeOwnership {
    /// Unfinished Tasks' checkouts, with the Task's identifier when known.
    pub unfinished_checkouts: HashMap<PathBuf, Option<String>>,
    /// Checkouts of unfinished Tasks another Machine now owns: the Task's
    /// identifier and that Machine's name.
    pub departed_checkouts: HashMap<PathBuf, (String, String)>,
    /// Done or Abandoned Tasks' checkouts, with the Task's identifier.
    pub finished_checkouts: HashMap<PathBuf, String>,
    /// Branches named by an unfinished Task.
    pub live_branches: HashSet<String>,
    /// Branches named only by Done or Abandoned Tasks.
    pub finished_branches: HashSet<String>,
    pub running_session_checkouts: HashMap<PathBuf, String>,
    pub dormant_session_checkouts: HashMap<PathBuf, String>,
    /// Paths a running process holds open.
    pub process_paths: HashSet<PathBuf>,
}

impl WorktreeOwnership {
    pub(crate) fn running_session(&self, path: &Path) -> Option<&String> {
        held_by(path, &self.running_session_checkouts)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorktreePruneTarget {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    #[serde(flatten)]
    pub reason: WorktreePruneReason,
    /// Tracked and non-ignored changes when listed; only `--all` removes them.
    pub source_changes: usize,
    /// The ref recording unpushed commits or source changes, once removed.
    pub saved_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorktreePruneRetained {
    pub path: PathBuf,
    pub branch: Option<String>,
    #[serde(flatten)]
    pub reason: WorktreeKeepReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorktreePruneFailure {
    pub target: WorktreePruneTarget,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WorktreePruneReport {
    pub candidates: Vec<WorktreePruneTarget>,
    pub removed: Vec<WorktreePruneTarget>,
    pub retained: Vec<WorktreePruneRetained>,
    pub failed: Vec<WorktreePruneFailure>,
}

/// A named Git worktree and its checked-out branch.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

impl From<PlacementPlan> for Worktree {
    fn from(plan: PlacementPlan) -> Self {
        Self {
            path: plan.worktree_path,
            branch: plan.branch,
        }
    }
}

fn not_a_repository(repo: &Path) -> GitError {
    GitError::CommandFailed {
        command: "git rev-parse --git-common-dir".to_owned(),
        stderr: format!("not a git repository: {}", repo.display()),
    }
}

pub fn git_common_dir(repo: &Path) -> Result<PathBuf, GitError> {
    match locate(repo)? {
        Located::Found(layout) => Ok(layout.common_dir),
        Located::NotARepository => Err(not_a_repository(repo)),
        Located::AskGit => common_dir_from_git(repo),
    }
}

fn common_dir_from_git(repo: &Path) -> Result<PathBuf, GitError> {
    let output = crate::observe::git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if !output.status.success() {
        return Err(GitError::CommandFailed {
            command: "git rev-parse --git-common-dir".to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        });
    }
    let bytes = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    let common_dir = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
    if common_dir.is_absolute() {
        Ok(common_dir)
    } else {
        Err(GitError::CommandFailed {
            command: "git rev-parse --git-common-dir".to_string(),
            stderr: format!(
                "Git reported non-absolute common dir {}",
                common_dir.display()
            ),
        })
    }
}

pub fn main_repo_root(repo: &Path) -> Result<PathBuf, GitError> {
    let location = locate(repo)?;
    match location {
        Located::NotARepository => return Err(not_a_repository(repo)),
        // Primary checkouts include submodules and separate Git directories.
        Located::Found(layout) if layout.git_dir == layout.common_dir => return Ok(layout.root),
        Located::Found(mut layout) if layout.common_dir.ends_with(".git") => {
            layout.common_dir.pop();
            return Ok(layout.common_dir);
        }
        Located::Found(_) | Located::AskGit => {}
    }
    let worktrees = list_porcelain(repo)?;
    // A bare or separate Git directory can appear first instead of a checkout.
    if let Some((path, _)) = worktrees
        .first()
        .filter(|(path, _)| path.join(".git").exists())
    {
        return Ok(path.clone());
    }
    // A linked checkout already identified on disk cannot be the primary.
    if matches!(location, Located::AskGit)
        && crate::git::absolute_git_dir(repo)? == common_dir_from_git(repo)?
    {
        if let Ok(root) = crate::git::worktree_root(repo) {
            return Ok(root);
        }
    }
    let default = get_default_branch(repo)?;
    worktrees
        .iter()
        .find(|(path, branch)| branch.as_deref() == Some(&default) && path.join(".git").exists())
        .or_else(|| {
            worktrees
                .iter()
                .find(|(path, _)| path.join(".git").exists())
        })
        .map(|(path, _)| path.clone())
        .ok_or_else(|| GitError::CommandFailed {
            command: "git worktree list --porcelain".to_string(),
            stderr: "repository has no working checkout; create one before launching work"
                .to_string(),
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegisteredWorktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub bare: bool,
    pub prunable: bool,
}

/// Older installations kept a detached warm checkout alongside the named
/// worktrees. Recognize it in listings after switching to managed placement.
pub(crate) fn legacy_ready_path(worktrees: &[RegisteredWorktree]) -> Option<PathBuf> {
    let main = &worktrees.first()?.path;
    let mut parents = worktrees
        .iter()
        .filter(|wt| &wt.path != main && wt.branch.is_some() && wt.path.is_dir())
        .filter_map(|wt| wt.path.parent());
    if let (Some(first), Some(second)) = (parents.next(), parents.next()) {
        if first == second && Some(first) != main.parent() && parents.all(|p| p == first) {
            return Some(first.join("ready"));
        }
    }
    let repo_name = main.file_name().and_then(|n| n.to_str()).unwrap_or("repo");
    Some(
        main.parent()
            .unwrap_or(main)
            .join(format!("{repo_name}.ready")),
    )
}

pub(crate) fn is_detached_ready_worktree(
    wt: &RegisteredWorktree,
    legacy_ready: Option<&Path>,
) -> bool {
    wt.branch.is_none()
        && (wt.path.file_name() == Some(std::ffi::OsStr::new(".ready"))
            || legacy_ready == Some(wt.path.as_path()))
}

fn short_hash(value: &str, chars: usize) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut hash = hex::encode(digest);
    hash.truncate(chars);
    hash
}

/// Stable flat placement name for a Wave worktree. Nested locators keep a
/// readable prefix and a hash of the complete slug so sanitization cannot
/// collapse distinct Waves onto one checkout.
pub fn wave_agent_segment(wave: &str) -> Result<WorktreeSegment, PlacementError> {
    let readable = crate::naming::sanitize_for_branch(wave).replace('.', "-");
    let name = if wave.contains('/') {
        format!("wave-{readable}-{}", short_hash(wave, 8))
    } else {
        format!("wave-{readable}")
    };
    WorktreeSegment::parse(&name)
}

/// Extract the suffix from a named sibling worktree directory.
///
/// Given a path like `../loopflow.my-feature`, returns `Some("my-feature")`.
/// Returns `None` if not in a worktree (i.e., in the main repo).
pub fn sibling_worktree_name(repo: &Path) -> Option<String> {
    let main_repo = main_repo_root(repo).ok()?;
    sibling_worktree_name_with_main(repo, &main_repo)
}

/// Extract the sibling suffix using an already-resolved main repo path.
///
/// Use this to avoid repeatedly shelling out to git when iterating many worktrees.
/// Only recognizes sibling worktrees (e.g., `../repo.feature`) — the worktree must
/// share the same parent directory as the main repo. Worktrees elsewhere (e.g.,
/// `.claude/worktrees/`) return `None`.
pub fn sibling_worktree_name_with_main(repo: &Path, main_repo: &Path) -> Option<String> {
    if repo == main_repo {
        return None;
    }

    // Only recognize sibling worktrees: same parent directory as main repo.
    // Canonicalize to resolve symlinks (macOS: /tmp → /private/tmp).
    let repo_parent = repo.parent()?.canonicalize().ok()?;
    let main_parent = main_repo.parent()?.canonicalize().ok()?;
    if repo_parent != main_parent {
        return None;
    }

    let main_name = main_repo.file_name()?.to_str()?;
    let dir_name = repo.file_name()?.to_str()?;
    let prefix = format!("{main_name}.");
    let short_name = dir_name.strip_prefix(&prefix)?;

    (!short_name.is_empty()).then(|| short_name.to_string())
}

pub fn branch_exists(repo: &Path, branch: &str) -> Result<bool, GitError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .output()?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(GitError::CommandFailed {
            command: format!("git show-ref --verify refs/heads/{branch}"),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }),
    }
}

pub fn list_porcelain(repo: &Path) -> Result<Vec<(PathBuf, Option<String>)>, GitError> {
    Ok(listed_checkouts(repo)?
        .map(|wt| (wt.path, wt.branch))
        .collect())
}

fn listed_checkouts(repo: &Path) -> Result<impl Iterator<Item = RegisteredWorktree>, GitError> {
    let items = registered_worktrees(repo)?;
    // Git lists the main checkout first. The ready checkout belongs to no
    // Task, so no listing, placement or cleanup sees it.
    let ready = legacy_ready_path(&items);
    Ok(items
        .into_iter()
        .filter(move |wt| !is_detached_ready_worktree(wt, ready.as_deref())))
}

pub(crate) fn registered_worktrees(repo: &Path) -> Result<Vec<RegisteredWorktree>, GitError> {
    let stdout = git_stdout_bytes(repo, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(parse_worktree_list(&stdout))
}

pub(crate) fn parse_worktree_list(bytes: &[u8]) -> Vec<RegisteredWorktree> {
    let mut worktrees = Vec::new();
    let mut current: Option<RegisteredWorktree> = None;
    for field in bytes.split(|&b| b == 0) {
        if field.is_empty() {
            if let Some(wt) = current.take() {
                worktrees.push(wt);
            }
            continue;
        }
        if let Some(path) = field.strip_prefix(b"worktree ") {
            if let Some(wt) = current.take() {
                worktrees.push(wt);
            }
            current = Some(RegisteredWorktree {
                path: PathBuf::from(std::ffi::OsStr::from_bytes(path)),
                branch: None,
                bare: false,
                prunable: false,
            });
        } else if let Some(wt) = current.as_mut() {
            if let Some(reference) = field.strip_prefix(b"branch ") {
                let reference = String::from_utf8_lossy(reference);
                let branch = reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(&reference)
                    .to_owned();
                wt.branch = Some(branch);
            } else if field == b"bare" {
                wt.bare = true;
            } else if field == b"prunable" || field.starts_with(b"prunable ") {
                wt.prunable = true;
            }
        }
    }
    if let Some(wt) = current {
        worktrees.push(wt);
    }
    worktrees
}

// ---- Ready checkout ----

/// Move the ready checkout to `destination` on a new `branch` at `base`, and
/// start making the next. False leaves `destination` untouched.
fn take_ready_checkout(
    main: &Path,
    workspace: &WorkspaceRecord,
    base: &str,
    force: bool,
) -> Result<bool, GitError> {
    let destination = &workspace.path;
    let ready = destination.with_file_name(".ready");
    if !ready.join(".git").is_file()
        || !std::fs::symlink_metadata(&ready).is_ok_and(|meta| meta.is_dir())
        || !current_branch(&ready).is_ok_and(|branch| branch.is_none())
        || !is_clean(&ready).unwrap_or(false)
    {
        return Ok(false);
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(main).args(["worktree", "move"]);
    if force {
        // Replace a stale destination registration, never a locked checkout.
        cmd.arg("--force");
    }
    let moved = cmd.arg(&ready).arg(destination).output();
    if !moved.as_ref().is_ok_and(|output| output.status.success()) {
        tracing::warn!(ready = %ready.display(), output = ?moved, "ready checkout was not taken");
        return Ok(false);
    }
    // A failing post-checkout hook can leave both a branch and local files.
    // Report that failure and retain the checkout, just as a cold add does.
    run_checkout_command(
        destination,
        destination,
        &[
            "switch",
            "--quiet",
            "--no-track",
            "-c",
            &workspace.branch,
            base,
        ],
    )?;
    prepare_ready_checkout(main, &ready);
    Ok(true)
}

/// Start making the ready checkout unless one exists, in its own session so it
/// outlives this process, from `origin/<default>` as the last fetch left it.
/// `--force` replaces the registration a hand-deleted one leaves behind.
pub(crate) fn prepare_ready_checkout(main: &Path, ready: &Path) {
    if ready.symlink_metadata().is_ok() {
        return;
    }
    let base = match crate::git::integration_base(main) {
        Ok(base) => base,
        Err(error) => {
            tracing::warn!(%error, "no base for the ready checkout");
            return;
        }
    };
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            r#"git -C "$1" worktree add --quiet --force --detach "$2" "$3" >/dev/null 2>&1 &"#,
            "sh",
        ])
        .arg(main)
        .arg(ready)
        .arg(&base)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and runs between fork and exec.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    // The shell exits once Git is started; Git is nobody's child here.
    if let Err(error) = command.status() {
        tracing::warn!(%error, "ready checkout was not started");
    }
}

/// Parse GitHub owner/repo from the origin remote URL.
pub(crate) fn github_repo_nwo(repo: &Path) -> Option<(String, String)> {
    github_origin(repo).ok().flatten()
}

fn github_origin(repo: &Path) -> Result<Option<(String, String)>, RemoteFailure> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["config", "--get", "remote.origin.url"])
        .output()
        .map_err(|error| RemoteFailure::unavailable(error.to_string()))?;
    match output.status.code() {
        Some(0) => Ok(github_nwo(String::from_utf8_lossy(&output.stdout).trim())),
        Some(1) => Ok(None), // No origin configured.
        _ => Err(RemoteFailure::unavailable("could not read origin")),
    }
}

/// Owner and name of a GitHub remote URL, in its SSH, `ssh://` or HTTPS form.
pub fn github_nwo(url: &str) -> Option<(String, String)> {
    let path = [
        "git@github.com:",
        "ssh://git@github.com/",
        "https://github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    (!name.contains('/')).then(|| (owner.to_string(), name.to_string()))
}

/// Maximum wait for a Git or GitHub remote request.
const REMOTE_LIMIT: Duration = Duration::from_secs(10);

/// Bound parallel Git processes when inspecting checkouts and branches.
const GIT_WORKERS: usize = 16;

/// Branches asked of GitHub in one request. One request for 53 branches took
/// 1.1 s; four of this size, side by side, took 0.65 s.
const GITHUB_BRANCHES_PER_REQUEST: usize = 16;

/// Why a remote gave no usable answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteFailure {
    /// `gh` needs a login (it exits 4), or the token was refused.
    Auth { detail: String },
    /// GitHub refused the request for its rate limit.
    RateLimited { detail: String },
    /// It was stopped at its limit.
    TimedOut,
    /// It failed, could not start, or answered something unreadable.
    Unavailable { detail: String },
}

impl std::fmt::Display for RemoteFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auth { detail } => write!(f, "authentication failed: {detail}"),
            Self::RateLimited { detail } => write!(f, "rate limited: {detail}"),
            Self::TimedOut => write!(f, "timed out after {}s", REMOTE_LIMIT.as_secs()),
            Self::Unavailable { detail } => write!(f, "unavailable: {detail}"),
        }
    }
}

impl RemoteFailure {
    fn unavailable(detail: impl Into<String>) -> Self {
        Self::Unavailable {
            detail: detail.into(),
        }
    }

    /// Name a failed command's cause from its exit code and output.
    ///
    /// GraphQL reports a rate limit inside a JSON body on stdout; REST and
    /// secondary limits say so on stderr.
    fn classify(code: Option<i32>, stdout: &str, stderr: &str) -> Self {
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("no error output")
            .to_string();
        let lowered = format!("{stdout}\n{stderr}").to_lowercase();
        if lowered.contains("rate limit") || stdout.contains("RATE_LIMITED") {
            Self::RateLimited { detail }
        } else if code == Some(4)
            || lowered.contains("bad credentials")
            || lowered.contains("gh auth login")
        {
            Self::Auth { detail }
        } else {
            Self::Unavailable { detail }
        }
    }
}

/// Run a remote command to completion or stop it at the limit.
fn remote_stdout(command: &mut Command, limit: Duration) -> Result<String, RemoteFailure> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| RemoteFailure::unavailable(error.to_string()))?;
    // A transport helper can outlive its stopped parent and keep the pipes
    // open, so the readers are never joined.
    let stdout = read_in_background(child.stdout.take().expect("stdout is piped"));
    let stderr = read_in_background(child.stderr.take().expect("stderr is piped"));
    let deadline = Instant::now() + limit;
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let (Ok(stdout), Ok(stderr)) = (
        stdout.recv_timeout(remaining()),
        stderr.recv_timeout(remaining()),
    ) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(RemoteFailure::TimedOut);
    };
    let [stdout, stderr] =
        [stdout, stderr].map(|bytes| String::from_utf8_lossy(&bytes).to_string());
    let status = child
        .wait()
        .map_err(|error| RemoteFailure::unavailable(error.to_string()))?;
    if status.success() {
        Ok(stdout)
    } else {
        Err(RemoteFailure::classify(status.code(), &stdout, &stderr))
    }
}

fn read_in_background(mut pipe: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    receiver
}

/// Apply `work` to every item on a bounded set of threads, keeping input order.
fn concurrently<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut indexed = thread::scope(|scope| {
        let workers: Vec<_> = (0..items.len().min(GIT_WORKERS))
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            return done;
                        };
                        done.push((index, work(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("listing worker panicked"))
            .collect::<Vec<_>>()
    });
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, result)| result).collect()
}

/// Head of every local branch, in one Git process.
pub(crate) fn branch_heads(repo: &Path) -> HashMap<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "for-each-ref",
            "--format=%(refname)%00%(objectname)",
            "refs/heads",
        ])
        .output();
    let Ok(output) = output else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (name, head) = line.split_once('\0')?;
            Some((
                name.strip_prefix("refs/heads/")?.to_string(),
                head.to_string(),
            ))
        })
        .collect()
}

/// One GitHub PR whose head branch has a given name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestNode {
    pub number: u64,
    pub head: String,
    pub state: PullRequestState,
}

/// The PR that speaks for one branch head: an open PR wins over a merged
/// one, and a merged one over a closed one. Branch names are reusable, so
/// only PRs at this exact head count.
pub(crate) fn head_pull_request<'a>(
    nodes: &'a [PullRequestNode],
    head: &str,
) -> Option<&'a PullRequestNode> {
    let at = |state| {
        nodes
            .iter()
            .find(|node| node.head == head && node.state == state)
    };
    at(PullRequestState::Open)
        .or_else(|| at(PullRequestState::Merged))
        .or_else(|| at(PullRequestState::Closed))
}

/// Every PR GitHub has for each named branch, or why GitHub could not say.
pub(crate) fn github_pull_requests(
    repo: &Path,
    branches: &[String],
) -> Result<HashMap<String, Vec<PullRequestNode>>, RemoteFailure> {
    let origin = github_origin(repo)?
        .ok_or_else(|| RemoteFailure::unavailable("origin is not a GitHub repository"))?;
    pull_requests_for_origin(repo, branches, origin)
}

fn pull_requests_for_origin(
    repo: &Path,
    branches: &[String],
    (owner, name): (String, String),
) -> Result<HashMap<String, Vec<PullRequestNode>>, RemoteFailure> {
    let requests: Vec<_> = branches.chunks(GITHUB_BRANCHES_PER_REQUEST).collect();
    whole_github_answer(concurrently(&requests, |branches| {
        github_request(repo, &owner, &name, branches)
    }))
}

/// GitHub's GraphQL budget for this account; reading it costs none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphqlBudget {
    pub remaining: u64,
    pub limit: u64,
    /// Unix seconds when the budget refills.
    pub reset: i64,
}

pub(crate) fn github_graphql_budget(repo: &Path) -> Result<GraphqlBudget, RemoteFailure> {
    let stdout = remote_stdout(
        Command::new("gh")
            .current_dir(repo)
            .args(["api", "rate_limit"]),
        REMOTE_LIMIT,
    )?;
    parse_graphql_budget(&stdout).ok_or_else(|| RemoteFailure::classify(Some(0), &stdout, ""))
}

fn parse_graphql_budget(response: &str) -> Option<GraphqlBudget> {
    let value = serde_json::from_str::<serde_json::Value>(response).ok()?;
    let graphql = value.pointer("/resources/graphql")?;
    Some(GraphqlBudget {
        remaining: graphql.get("remaining")?.as_u64()?,
        limit: graphql.get("limit")?.as_u64()?,
        reset: graphql.get("reset")?.as_i64()?,
    })
}

/// Every request's answer as one, or the failure that leaves all of it unknown.
///
/// A partial answer would make unanswered branches appear to have no PRs.
fn whole_github_answer(
    answers: Vec<Result<HashMap<String, Vec<PullRequestNode>>, RemoteFailure>>,
) -> Result<HashMap<String, Vec<PullRequestNode>>, RemoteFailure> {
    if answers.contains(&Err(RemoteFailure::TimedOut)) {
        return Err(RemoteFailure::TimedOut);
    }
    let mut whole = HashMap::new();
    for answer in answers {
        whole.extend(answer?);
    }
    Ok(whole)
}

fn github_request(
    repo: &Path,
    owner: &str,
    name: &str,
    branches: &[String],
) -> Result<HashMap<String, Vec<PullRequestNode>>, RemoteFailure> {
    let mut fields = String::new();
    for (i, branch) in branches.iter().enumerate() {
        let escaped = branch.replace('\\', "\\\\").replace('"', "\\\"");
        fields.push_str(&format!(
            "b{i}: pullRequests(first: 100, headRefName: \"{escaped}\", orderBy: {{ field: UPDATED_AT, direction: DESC }}) {{ pageInfo {{ hasNextPage }} nodes {{ number headRefOid state }} }}\n"
        ));
    }
    let query =
        format!("query {{ repository(owner: \"{owner}\", name: \"{name}\") {{ {fields} }} }}");

    let stdout = remote_stdout(
        Command::new("gh").current_dir(repo).args([
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
        ]),
        REMOTE_LIMIT,
    )?;

    parse_pull_request_nodes(&stdout, branches)
        .ok_or_else(|| RemoteFailure::classify(Some(0), &stdout, ""))
}

/// Every branch's PRs. A branch without an answer leaves the whole answer
/// unknown: no answer is not evidence of no open PR.
fn parse_pull_request_nodes(
    response: &str,
    branches: &[String],
) -> Option<HashMap<String, Vec<PullRequestNode>>> {
    let value = serde_json::from_str::<serde_json::Value>(response).ok()?;
    if value.get("errors").is_some() {
        return None;
    }
    let repository = value.pointer("/data/repository")?;
    branches
        .iter()
        .enumerate()
        .map(|(index, branch)| {
            let page = repository.get(format!("b{index}"))?;
            if page.pointer("/pageInfo/hasNextPage")?.as_bool()? {
                return None;
            }
            let nodes = page
                .get("nodes")?
                .as_array()?
                .iter()
                .map(|node| {
                    Some(PullRequestNode {
                        number: node.get("number")?.as_u64()?,
                        head: node.get("headRefOid")?.as_str()?.to_string(),
                        state: match node.get("state")?.as_str()? {
                            "OPEN" => PullRequestState::Open,
                            "MERGED" => PullRequestState::Merged,
                            "CLOSED" => PullRequestState::Closed,
                            _ => return None,
                        },
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some((branch.clone(), nodes))
        })
        .collect()
}

/// Every origin branch and its head.
pub fn remote_heads(repo: &Path) -> Result<HashMap<String, String>, RemoteFailure> {
    let stdout = remote_stdout(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["ls-remote", "--heads", "origin"]),
        REMOTE_LIMIT,
    )?;
    Ok(stdout
        .lines()
        .filter_map(|line| {
            let (object, name) = line.split_once('\t')?;
            Some((
                name.strip_prefix("refs/heads/")?.to_string(),
                object.to_string(),
            ))
        })
        .collect())
}

fn prune_stale_worktree_metadata(repo: &Path) -> Result<(), GitError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "prune"])
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(GitError::CommandFailed {
        command: "git worktree prune".to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

/// Days without a commit or note edit before an unowned checkout is stale.
const STALE_DAYS: u64 = 7;

fn source_changes(path: &Path) -> Result<usize, GitError> {
    let status = git_stdout(
        path,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
    )?;
    Ok(status.split('\0').filter(|entry| !entry.is_empty()).count())
}

/// When HEAD last moved in this checkout: its reflog, else the commit date.
fn days_since_checkout_changed(path: &Path) -> Result<u64, GitError> {
    let moved = git_stdout(
        path,
        &["log", "-g", "-1", "--date=unix", "--format=%gd", "HEAD"],
    )
    .ok()
    .and_then(|entry| {
        entry
            .trim()
            .strip_prefix("HEAD@{")?
            .strip_suffix('}')?
            .parse::<u64>()
            .ok()
    });
    let moved = match moved {
        Some(seconds) => seconds,
        None => {
            let committed = git_stdout(path, &["show", "-s", "--format=%ct", "HEAD"])?;
            committed
                .trim()
                .parse()
                .map_err(|_| GitError::CommandFailed {
                    command: "git show -s --format=%ct HEAD".to_string(),
                    stderr: format!("unreadable commit time {committed:?}"),
                })?
        }
    };
    let note = crate::git::scratch::latest_edit(path)?
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |age| age.as_secs());
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    Ok(now.saturating_sub(moved.max(note)) / (24 * 60 * 60))
}

/// Whether any remote-tracking ref already contains `commit`.
fn is_published(repo: &Path, commit: &str) -> Result<bool, GitError> {
    let containing = git_stdout(
        repo,
        &[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "--contains",
            commit,
            "refs/remotes",
        ],
    )?;
    Ok(!containing.trim().is_empty())
}

/// Record what removal would otherwise lose, source changes or a head no remote
/// has, as `refs/lf/pruned/<branch>/<commit>`.
fn save_unpublished(repo: &Path, target: &WorktreePruneTarget) -> Result<Option<String>, GitError> {
    let commit = if target.source_changes > 0 {
        crate::git::snapshot_source_changes(&target.path)?
    } else if is_published(repo, &target.head)? {
        return Ok(None);
    } else {
        target.head.clone()
    };
    // A branch is already a valid ref name; a directory may not be.
    let name = target.branch.clone().unwrap_or_else(|| {
        let directory = target
            .path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        crate::naming::sanitize_for_branch(directory.trim_start_matches('.'))
    });
    let short = &commit[..commit.len().min(12)];
    let reference = format!("refs/lf/pruned/{name}/{short}");
    git_stdout(repo, &["update-ref", &reference, &commit])?;
    Ok(Some(reference))
}

pub(crate) fn require_no_running_session(path: &Path, closing: &[String]) -> Result<(), GitError> {
    let ownership = crate::ops::workspace::session_ownership(
        &crate::store::default_db_path(),
        &crate::store::production_database_path(),
        closing,
    )
    .map_err(|error| GitError::CommandFailed {
        command: "inspect worktree Sessions".into(),
        stderr: format!("{error:#}"),
    })?;
    if let Some(session) = ownership.running_session(path) {
        return Err(GitError::CommandFailed {
            command: "remove worktree".into(),
            stderr: format!(
                "Session {session} is running in this worktree; stop it before removing"
            ),
        });
    }
    Ok(())
}

/// Remove the checkout and its branch, returning the ref that saved its work.
fn remove_worktree_target(
    repo: &Path,
    target: &WorktreePruneTarget,
    before_remove: impl Fn(&Path),
) -> Result<Option<String>, GitError> {
    let lease = acquire_worktree_lease(repo, &target.path, "worktree pruning")?;
    // A process may have entered the checkout during the remote lookup.
    let paths = super::build_cleanup::running_paths().map_err(|error| GitError::CommandFailed {
        command: "inspect running processes".into(),
        stderr: error.to_string(),
    })?;
    require_no_running_session(&target.path, &[])?;
    if held_by(&target.path, paths.iter().map(|path| (path, ()))).is_some() {
        return Err(GitError::CommandFailed {
            command: "prune worktree".into(),
            stderr: format!("{} is in use", target.path.display()),
        });
    }
    if current_branch(&target.path)? != target.branch
        || rev_parse(&target.path, "HEAD")? != target.head
        || source_changes(&target.path)? != target.source_changes
    {
        return Err(GitError::CommandFailed {
            command: "prune worktree".to_string(),
            stderr: format!("{} changed since listing; retained", target.path.display()),
        });
    }
    let saved_ref = save_unpublished(repo, target)?;
    if let Some(branch) = &target.branch {
        super::scratch::save_pruned(&target.path, branch).map_err(|error| GitError::CommandFailed {
            command: "prune worktree".to_owned(),
            stderr: format!(
                "could not save {}: {error:#}. Checkout retained. To discard it, use lf worktree rm --force {branch}",
                target.path.join(super::scratch::DIRECTORY).display()
            ),
        })?;
    }
    before_remove(&target.path);
    worktree_remove_owned(repo, &target.path, true, &lease)?;
    if let Some(branch) = &target.branch {
        delete_local_branch_at(repo, branch, &target.head)?;
    }
    Ok(saved_ref)
}

/// The first holder of `path` or of a path inside it.
fn held_by<'a, V>(path: &Path, holders: impl IntoIterator<Item = (&'a PathBuf, V)>) -> Option<V> {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    holders.into_iter().find_map(|(held, value)| {
        let held = held.canonicalize().unwrap_or_else(|_| held.clone());
        (held == path || held.starts_with(&path)).then_some(value)
    })
}

#[derive(Debug)]
enum PruneVerdict {
    Keep(WorktreeKeepReason),
    Remove(WorktreePruneTarget),
}

enum LocalCheckout {
    Held(WorktreeKeepReason),
    Available { source_changes: usize },
}

fn inspect_checkout(
    path: &Path,
    branch: Option<&str>,
    current_path: &Path,
    default_branch: &str,
    ownership: &WorktreeOwnership,
) -> Result<LocalCheckout, GitError> {
    use WorktreeKeepReason as Keep;
    // The release registry still lists a departed Task's checkout and branch
    // as unfinished, so departure outranks both.
    let departed = held_by(path, &ownership.departed_checkouts);
    let held = if path == current_path {
        Some(Keep::Current)
    } else if branch == Some(default_branch) {
        Some(Keep::DefaultBranch)
    } else if is_persistent_worktree(path)? {
        Some(Keep::Persistent)
    } else if let Some(task) =
        held_by(path, &ownership.unfinished_checkouts).filter(|_| departed.is_none())
    {
        Some(Keep::UnfinishedTask { task: task.clone() })
    } else if departed.is_none()
        && branch.is_some_and(|branch| ownership.live_branches.contains(branch))
    {
        Some(Keep::UnfinishedTaskBranch)
    } else if let Some(session) = ownership.running_session(path) {
        Some(Keep::RunningSession {
            session: session.clone(),
        })
    } else if held_by(path, ownership.process_paths.iter().map(|path| (path, ()))).is_some() {
        Some(Keep::InUse)
    } else {
        None
    };
    match held {
        Some(reason) => Ok(LocalCheckout::Held(reason)),
        None => Ok(LocalCheckout::Available {
            source_changes: source_changes(path)?,
        }),
    }
}

fn classify(
    path: &Path,
    branch: Option<&str>,
    local: &LocalCheckout,
    pulls: Option<&[PullRequestNode]>,
    ownership: &WorktreeOwnership,
    all: bool,
) -> Result<PruneVerdict, GitError> {
    use WorktreeKeepReason as Keep;
    let source_changes = match local {
        LocalCheckout::Held(reason) => return Ok(PruneVerdict::Keep(reason.clone())),
        LocalCheckout::Available { source_changes } => *source_changes,
    };
    let departed = held_by(path, &ownership.departed_checkouts).cloned();
    // Match PR evidence against the exact HEAD removal will recheck.
    let head = rev_parse(path, "HEAD");
    let pull_request = head
        .as_ref()
        .ok()
        .and_then(|head| head_pull_request(pulls?, head))
        .map(|pr| pr.state);
    let finished_task = held_by(path, &ownership.finished_checkouts).cloned();
    let finished = finished_task.is_some()
        || branch.is_some_and(|branch| ownership.finished_branches.contains(branch));
    let verdict = if source_changes > 0 {
        Err(Keep::Dirty {
            files: source_changes,
        })
    } else if branch.is_none() {
        Err(Keep::Detached)
    } else if pulls.is_none() {
        Err(Keep::PullRequestUnknown)
    } else if pulls.is_some_and(|nodes| nodes.iter().any(|pr| pr.state == PullRequestState::Open)) {
        Err(Keep::OpenPullRequest)
    } else if let Some((task, machine)) = departed {
        Ok(WorktreePruneReason::Moved { task, machine })
    } else if pull_request == Some(PullRequestState::Merged) {
        Ok(WorktreePruneReason::Merged)
    } else if pull_request == Some(PullRequestState::Closed) {
        Ok(WorktreePruneReason::ClosedPullRequest)
    } else if finished {
        Ok(WorktreePruneReason::FinishedTask {
            task: finished_task,
        })
    } else {
        match days_since_checkout_changed(path)? {
            days if days >= STALE_DAYS => Ok(WorktreePruneReason::Stale { days }),
            days => Err(Keep::Recent { days }),
        }
    };
    // Finishing or moving work releases a dormant checkout. Age and --all do not.
    if matches!(verdict, Ok(WorktreePruneReason::Stale { .. }) | Err(_)) {
        if let Some(session) = held_by(path, &ownership.dormant_session_checkouts) {
            return Ok(PruneVerdict::Keep(Keep::DormantSession {
                session: session.clone(),
            }));
        }
    }
    let reason = match verdict {
        Ok(reason) => reason,
        Err(_) if all => WorktreePruneReason::Unowned,
        Err(reason) => return Ok(PruneVerdict::Keep(reason)),
    };
    Ok(PruneVerdict::Remove(WorktreePruneTarget {
        path: path.to_owned(),
        branch: branch.map(str::to_owned),
        head: head?,
        reason,
        source_changes,
        saved_ref: None,
    }))
}

/// Remove checkouts no unfinished Task, running process or open work explains.
///
/// A checkout is removed when its PR merged or closed, its Task finished, or,
/// with no Task or PR, its HEAD and scratch notes have been idle for
/// [`STALE_DAYS`]. Uncommitted source changes retain it. `all` removes every
/// checkout except the current one, the default branch, persistent checkouts,
/// unfinished Tasks' checkouts and those a running process or Session holds.
/// Dormant Sessions protect against age and `all` until work finishes or moves.
/// Unpushed commits and source changes are saved under `refs/lf/pruned/` before removal.
pub fn prune_worktrees(
    repo: &Path,
    current_path: &Path,
    ownership: &WorktreeOwnership,
    all: bool,
    dry_run: bool,
) -> Result<WorktreePruneReport, GitError> {
    prune_worktrees_with(repo, current_path, ownership, all, dry_run, |_| {})
}

pub(crate) fn prune_worktrees_with(
    repo: &Path,
    current_path: &Path,
    ownership: &WorktreeOwnership,
    all: bool,
    dry_run: bool,
    before_remove: impl Fn(&Path),
) -> Result<WorktreePruneReport, GitError> {
    if !dry_run {
        prune_stale_worktree_metadata(repo)?;
    }
    let checkouts: Vec<_> = listed_checkouts(repo)?
        .filter(|wt| !wt.prunable)
        .map(|wt| (wt.path, wt.branch))
        .collect();
    let default_branch = get_default_branch(repo)?;
    let local = concurrently(&checkouts, |(path, branch)| {
        inspect_checkout(
            path,
            branch.as_deref(),
            current_path,
            &default_branch,
            ownership,
        )
    })
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let inspected: Vec<_> = checkouts.iter().zip(local).collect();
    let branches: Vec<_> = inspected
        .iter()
        .filter_map(|((_, branch), local)| match local {
            LocalCheckout::Available { source_changes: 0 } => branch.clone(),
            _ => None,
        })
        .collect();
    let pull_requests = if branches.is_empty() {
        Some(HashMap::new())
    } else {
        github_origin(repo)
            .and_then(|origin| match origin {
                None => Ok(HashMap::new()),
                Some(origin) => pull_requests_for_origin(repo, &branches, origin),
            })
            .inspect_err(|_| {
                tracing::warn!(repo = %repo.display(), "GitHub PR state unavailable");
            })
            .ok()
    };
    let verdicts = concurrently(&inspected, |((path, branch), local)| {
        let pulls = pull_requests.as_ref().map(|map| {
            branch
                .as_ref()
                .and_then(|branch| map.get(branch))
                .map_or(&[][..], Vec::as_slice)
        });
        classify(path, branch.as_deref(), local, pulls, ownership, all)
    });
    let mut report = WorktreePruneReport::default();
    for ((path, branch), verdict) in checkouts.into_iter().zip(verdicts) {
        match verdict? {
            PruneVerdict::Keep(reason) => report.retained.push(WorktreePruneRetained {
                path,
                branch,
                reason,
            }),
            PruneVerdict::Remove(target) => report.candidates.push(target),
        }
    }

    if dry_run {
        return Ok(report);
    }

    for target in report.candidates.clone() {
        match remove_worktree_target(repo, &target, &before_remove) {
            Ok(saved_ref) => report.removed.push(WorktreePruneTarget {
                saved_ref,
                ..target
            }),
            Err(error) => report.failed.push(WorktreePruneFailure {
                target,
                error: error.to_string(),
            }),
        }
    }
    Ok(report)
}

pub(crate) fn plan_branch_placement(
    repo: &Path,
    segment: WorktreeSegment,
    branch: Option<&str>,
    planned_path: PathBuf,
) -> Result<PlacementPlan, GitError> {
    let branch = match branch {
        Some(branch) => branch.to_owned(),
        None => WorktreeName::new(&git_user(repo)?, segment)
            .expect("git_user returns a nonempty branch-safe author")
            .branch(),
    };
    let base_ref = get_default_branch(repo)?;

    let existing_worktree_path =
        list_porcelain(repo)?
            .into_iter()
            .find_map(|(path, existing_branch)| {
                (existing_branch.as_deref() == Some(&branch)).then_some(path)
            });
    let strategy = if existing_worktree_path.is_some() {
        PlacementStrategy::UseExistingWorktree
    } else if branch_exists(repo, &branch)? || rev_parse(repo, &format!("origin/{branch}")).is_ok()
    {
        PlacementStrategy::CheckoutExisting
    } else {
        PlacementStrategy::Create
    };

    Ok(PlacementPlan {
        base_ref,
        branch,
        worktree_path: existing_worktree_path.unwrap_or(planned_path),
        strategy,
    })
}

pub(crate) fn checkout_path_exists(path: &Path) -> std::io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum WorktreeBranch<'a> {
    New { start_point: &'a str },
    TrackOrigin,
    Existing,
}

#[derive(Debug)]
pub(crate) enum CheckoutPurpose {
    Placement,
    Restore { fetch_from_origin: bool },
}

pub(crate) fn materialize_workspace(
    main: &Path,
    workspace: &WorkspaceRecord,
    branch: WorktreeBranch<'_>,
    purpose: CheckoutPurpose,
) -> Result<(), GitError> {
    let path = &workspace.path;
    if checkout_path_exists(path)? {
        return Err(GitError::CommandFailed {
            command: "git worktree add".to_string(),
            stderr: format!("worktree path already exists: {}", path.display()),
        });
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let restore = matches!(purpose, CheckoutPurpose::Restore { .. });
    checkout_branch(main, workspace, branch, restore)?;
    super::mark_lf_created(path);
    super::scratch::ensure(path)?;
    use super::scratch::OriginBackup;
    let origin = match purpose {
        CheckoutPurpose::Placement if matches!(branch, WorktreeBranch::New { .. }) => {
            OriginBackup::Skip
        }
        CheckoutPurpose::Restore {
            fetch_from_origin: false,
        } => OriginBackup::Cached,
        _ => OriginBackup::Fetch,
    };
    super::scratch::restore_if_empty(path, origin);
    Ok(())
}

fn checkout_branch(
    main: &Path,
    workspace: &WorkspaceRecord,
    mode: WorktreeBranch<'_>,
    force: bool,
) -> Result<(), GitError> {
    let branch = workspace.branch.as_str();
    let path = workspace.path.to_string_lossy();
    let mut args = vec!["worktree", "add"];
    if force {
        args.push("--force");
    }
    let remote;
    match mode {
        WorktreeBranch::New { start_point } => {
            if branch_exists(main, branch)? {
                return Err(GitError::CommandFailed {
                    command: "git worktree add".into(),
                    stderr: format!("branch exists without worktree: {branch}"),
                });
            }
            if take_ready_checkout(main, workspace, start_point, force)? {
                return Ok(());
            }
            args.extend(["--no-track", "-b", branch, &path, start_point]);
        }
        WorktreeBranch::TrackOrigin => {
            remote = format!("origin/{branch}");
            args.extend(["--track", "-b", branch, &path, &remote]);
        }
        WorktreeBranch::Existing => args.extend([path.as_ref(), branch]),
    }
    run_checkout_command(main, &workspace.path, &args)
}

fn run_checkout_command(repo: &Path, path: &Path, args: &[&str]) -> Result<(), GitError> {
    git_mutation(repo, args).map_err(|error| match error {
        GitError::CommandFailed { command, stderr } if path.join(".git").exists() => {
            GitError::CommandFailed {
                command,
                stderr: format!("Checkout retained at {}; Git checkout/setup failed. Repair the reported failure before continuing.\n{stderr}", path.display()),
            }
        }
        error => error,
    })
}

/// Persistent branches keep their checkout and local plans after delivery.
pub fn is_persistent_worktree(repo: &Path) -> Result<bool, GitError> {
    Ok(current_branch_config(repo, "loopflow-persistent", &["--bool"])?.as_deref() == Some("true"))
}

/// Keep `branch`'s checkout and local plans after delivery.
pub fn mark_persistent(repo: &Path, branch: &str) -> Result<(), GitError> {
    set_branch_config(repo, branch, "loopflow-persistent", "true")
}

/// The branch this checkout was stacked on by `lf wt create --stack`, while
/// that branch still exists locally. A deleted base leaves the checkout
/// following the default branch again.
pub fn stacked_base(repo: &Path) -> Result<Option<String>, GitError> {
    match current_branch_config(repo, "loopflow-base", &[])? {
        Some(base) if branch_exists(repo, &base)? => Ok(Some(base)),
        _ => Ok(None),
    }
}

/// Record that `branch` builds on `base`, so [`stacked_base`] finds it.
pub fn record_stacked_base(repo: &Path, branch: &str, base: &str) -> Result<(), GitError> {
    set_branch_config(repo, branch, "loopflow-base", base)
}

pub(crate) fn clear_stacked_base(repo: &Path, branch: &str) -> Result<(), GitError> {
    let key = format!("branch.{branch}.loopflow-base");
    let args = ["config", "--unset-all", &key];
    let output = super::run_git(repo, &args)?;
    if output.status.code() == Some(5) {
        return Ok(()); // The branch already follows the default.
    }
    super::successful_stdout(&args, output).map(|_| ())
}

/// `branch.<current>.<key>` from Git config; `None` when detached or unset.
fn current_branch_config(
    repo: &Path,
    key: &str,
    options: &[&str],
) -> Result<Option<String>, GitError> {
    let Some(branch) = current_branch(repo)? else {
        return Ok(None);
    };
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("config")
        .args(options)
        .args(["--get", &format!("branch.{branch}.{key}")])
        .output()?;
    match output.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        )),
        Some(1) => Ok(None),
        _ => Err(GitError::CommandFailed {
            command: format!("read branch.{branch}.{key}"),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }),
    }
}

fn set_branch_config(repo: &Path, branch: &str, key: &str, value: &str) -> Result<(), GitError> {
    git_stdout(repo, &["config", &format!("branch.{branch}.{key}"), value]).map(|_| ())
}

pub(crate) fn agent_base_ref(main_repo: &Path) -> Result<String, GitError> {
    let base = crate::git::integration_base(main_repo)?;
    match crate::git::fetch_tracking_ref(main_repo, &base) {
        Ok(()) => Ok(base),
        Err(_) if rev_parse(main_repo, &base).is_ok() => Ok(base),
        Err(_) => get_default_branch(main_repo),
    }
}

pub fn schedule_upstream_sync(worktree: PathBuf, branch: String) {
    thread::spawn(move || {
        // Don't block the caller on network/auth issues. Retry in the background.
        for backoff_secs in [0_u64, 2, 5, 15, 30, 60] {
            if backoff_secs > 0 {
                thread::sleep(Duration::from_secs(backoff_secs));
            }
            if crate::git::origin_branch(&worktree)
                .ok()
                .flatten()
                .as_deref()
                == Some(branch.as_str())
            {
                return;
            }
            if push_branch_with_upstream(&worktree, &branch).is_ok() {
                return;
            }
        }
    });
}

pub fn push_branch_with_upstream(worktree: &Path, branch: &str) -> Result<(), GitError> {
    let status = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .args(["push", "-u", "origin", branch])
        // This push can outlive the CLI. Capture pipes would close on exit,
        // killing Git with SIGPIPE before it records the upstream locally.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(GitError::CommandFailed {
            command: format!("git push -u origin {branch}"),
            stderr: format!("background push exited with {status}"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        git_common_dir, head_pull_request, main_repo_root, parse_graphql_budget,
        parse_pull_request_nodes, plan_branch_placement, remote_stdout, wave_agent_segment,
        whole_github_answer, GraphqlBudget, PlacementError, PlacementStrategy, PullRequestNode,
        PullRequestState, RemoteFailure, WorktreePruneReason, WorktreeSegment,
    };
    use crate::git::tests::init_repo;
    use crate::observe::thread_spawns;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    fn git(repo: &Path, args: &[&str]) {
        crate::git::git_mutation(repo, args).unwrap();
    }

    fn assert_checkout(path: &Path, main: &Path, common: &Path) {
        let before = thread_spawns();
        assert_eq!(main_repo_root(path).unwrap(), main.canonicalize().unwrap());
        assert_eq!(
            git_common_dir(path).unwrap(),
            common.canonicalize().unwrap()
        );
        assert_eq!(thread_spawns(), before, "discovery spawned Git at {path:?}");
    }

    #[test]
    fn discovery_skips_incomplete_directories_but_stops_at_a_dangling_gitfile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested");
        fs::create_dir(&path).unwrap();
        let absent = || {
            let before = thread_spawns();
            assert!(main_repo_root(&path).is_err());
            assert!(git_common_dir(&path).is_err());
            assert_eq!(thread_spawns(), before);
        };
        absent();
        let dot = path.join(".git");
        fs::create_dir_all(dot.join("objects")).unwrap();
        absent();

        git(dir.path(), &["init", "-b", "main"]);
        assert_checkout(&path, dir.path(), &dir.path().join(".git"));
        fs::remove_dir_all(&dot).unwrap();
        fs::write(&dot, "gitdir: missing\n").unwrap();
        absent();
    }

    #[test]
    fn discovery_preserves_git_layouts_and_missing_checkouts() {
        let repo = init_repo();
        git(repo.path(), &["commit", "--allow-empty", "-m", "initial"]);
        let common = repo.path().join(".git");
        let nested = repo.path().join("nested directory");
        fs::create_dir(&nested).unwrap();
        assert_checkout(&nested, repo.path(), &common);
        assert_eq!(
            main_repo_root(&common.join("refs")).unwrap(),
            repo.path().canonicalize().unwrap()
        );

        let other = tempfile::tempdir().unwrap();
        let checkout = other.path().join("linked checkout");
        git(
            repo.path(),
            &["worktree", "add", "--detach", checkout.to_str().unwrap()],
        );
        let alias = other.path().join("alias");
        std::os::unix::fs::symlink(&checkout, &alias).unwrap();
        assert_checkout(&checkout, repo.path(), &common);
        assert_checkout(&alias, repo.path(), &common);
        fs::remove_dir_all(&checkout).unwrap();
        assert!(git_common_dir(&checkout).is_err());
        assert!(git_common_dir(&alias).is_err());
        assert!(matches!(
            main_repo_root(&alias),
            Err(super::GitError::Io(_))
        ));

        // Absence was not cached: a new repository at the same path is fresh.
        fs::create_dir(&checkout).unwrap();
        git(&checkout, &["init", "-b", "main"]);
        assert_checkout(&alias, &checkout, &checkout.join(".git"));
    }

    #[test]
    fn discovery_resolves_submodules_to_their_own_checkout() {
        let repo = init_repo();
        let source = init_repo();
        git(source.path(), &["commit", "--allow-empty", "-m", "initial"]);
        git(
            repo.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                source.path().to_str().unwrap(),
                "module",
            ],
        );
        let module = repo.path().join("module");
        assert_checkout(&module, &module, &repo.path().join(".git/modules/module"));
    }

    #[test]
    fn discovery_uses_registered_checkouts_for_bare_and_separate_metadata() {
        let repo = init_repo();
        git(repo.path(), &["commit", "--allow-empty", "-m", "initial"]);
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("bare.git");
        git(
            repo.path(),
            &["clone", "--bare", ".", bare.to_str().unwrap()],
        );
        let separate = dir.path().join("separate");
        git(
            repo.path(),
            &["init", "--separate-git-dir", separate.to_str().unwrap()],
        );
        assert_checkout(repo.path(), repo.path(), &separate);

        for metadata in [bare, separate] {
            git(&metadata, &["worktree", "add", "--detach", "../linked"]);
            let linked = dir.path().join("linked").canonicalize().unwrap();
            for path in [&metadata, &metadata.join("refs"), &linked] {
                assert_eq!(
                    git_common_dir(path).unwrap(),
                    metadata.canonicalize().unwrap()
                );
                assert_eq!(main_repo_root(path).unwrap(), linked);
            }
            git(&metadata, &["worktree", "remove", "../linked"]);
        }
    }

    #[test]
    fn discovery_honors_git_dir() {
        // Isolate the override from concurrent Git tests.
        if let Some(expected) = std::env::var_os("LOOPFLOW_TEST_GIT_ROOT") {
            let root = Path::new(&expected);
            assert_eq!(main_repo_root(Path::new(".")).unwrap(), root);
            assert_eq!(git_common_dir(Path::new(".")).unwrap(), root.join(".git"));
            return;
        }
        let repo = init_repo();
        let other = init_repo();
        let root = repo.path().canonicalize().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .current_dir(other.path())
            .env("LOOPFLOW_TEST_GIT_ROOT", &root)
            .env("GIT_DIR", root.join(".git"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn pull_request_state_follows_current_heads() {
        let response = serde_json::json!({
            "data": {
                "repository": {
                    "b0": {
                        "pageInfo": {"hasNextPage": false},
                        "nodes": [
                            {"number": 3, "headRefOid": "current", "state": "OPEN"},
                            {"number": 2, "headRefOid": "previous", "state": "MERGED"}
                        ]
                    },
                    "b1": {"pageInfo": {"hasNextPage": false}, "nodes": [{"number": 1, "headRefOid": "closed", "state": "CLOSED"}]}
                }
            }
        });
        let branches = vec![
            "jack-heart/product".to_string(),
            "jack-heart/closed".to_string(),
        ];
        let nodes = parse_pull_request_nodes(&response.to_string(), &branches).unwrap();
        let product = &nodes["jack-heart/product"];

        assert_eq!(
            head_pull_request(product, "current").map(|node| node.state),
            Some(PullRequestState::Open)
        );
        assert_eq!(
            head_pull_request(product, "previous").map(|node| node.state),
            Some(PullRequestState::Merged)
        );
        assert_eq!(head_pull_request(product, "elsewhere"), None);
        assert_eq!(
            head_pull_request(&nodes["jack-heart/closed"], "closed").map(|node| node.state),
            Some(PullRequestState::Closed)
        );
        assert_eq!(
            parse_pull_request_nodes(
                &response.to_string(),
                &[
                    branches[0].clone(),
                    branches[1].clone(),
                    "unanswered".to_string()
                ]
            ),
            None
        );
    }

    #[test]
    fn incomplete_github_pages_cannot_release_a_checkout() {
        for response in [
            serde_json::json!({"data":{"repository":{"b0":{"nodes":[],"pageInfo":{"hasNextPage":true}}}}}),
            serde_json::json!({"data":{"repository":{"b0":{"nodes":[]}}}}),
            serde_json::json!({"errors":[{"message":"failed"}],"data":{"repository":{"b0":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}}),
        ] {
            assert!(parse_pull_request_nodes(&response.to_string(), &["review".into()]).is_none());
        }
    }

    #[test]
    fn github_remotes_parse_in_every_url_form() {
        for url in [
            "git@github.com:loopflowstudio/loopflow.git",
            "ssh://git@github.com/loopflowstudio/loopflow",
            "https://github.com/loopflowstudio/loopflow.git",
        ] {
            assert_eq!(
                super::github_nwo(url),
                Some(("loopflowstudio".into(), "loopflow".into()))
            );
        }
        assert_eq!(super::github_nwo("git@gitlab.com:team/repo.git"), None);
    }

    #[test]
    fn a_github_request_without_an_answer_leaves_every_branch_unknown() {
        let node = PullRequestNode {
            number: 1,
            head: "head".to_string(),
            state: PullRequestState::Open,
        };
        let answered = |branch: &str| Ok(HashMap::from([(branch.to_string(), vec![node.clone()])]));
        let unavailable = || RemoteFailure::Unavailable {
            detail: "down".to_string(),
        };

        assert_eq!(
            whole_github_answer(vec![answered("first"), answered("second")]),
            Ok(HashMap::from([
                ("first".to_string(), vec![node.clone()]),
                ("second".to_string(), vec![node.clone()]),
            ]))
        );
        assert_eq!(
            whole_github_answer(vec![answered("first"), Err(unavailable())]),
            Err(unavailable())
        );
        assert_eq!(
            whole_github_answer(vec![
                Err(unavailable()),
                answered("second"),
                Err(RemoteFailure::TimedOut),
            ]),
            Err(RemoteFailure::TimedOut)
        );
    }

    #[test]
    fn unanswered_remote_stops_at_its_limit() {
        let started = std::time::Instant::now();
        let answer = remote_stdout(
            Command::new("sh").args(["-c", "sleep 30; echo late"]),
            Duration::from_millis(200),
        );
        assert_eq!(answer, Err(RemoteFailure::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            remote_stdout(Command::new("echo").arg("answer"), Duration::from_secs(10)),
            Ok("answer\n".to_string())
        );
        assert_eq!(
            remote_stdout(&mut Command::new("false"), Duration::from_secs(10)),
            Err(RemoteFailure::Unavailable {
                detail: "no error output".to_string()
            })
        );
    }

    #[test]
    fn remote_failures_name_their_cause() {
        let run = |script: &str| {
            remote_stdout(
                Command::new("sh").args(["-c", script]),
                Duration::from_secs(10),
            )
            .unwrap_err()
            .to_string()
        };

        assert!(run("echo 'To get started, run: gh auth login' >&2; exit 4")
            .starts_with("authentication failed: To get started"));
        assert!(run("echo 'gh: Bad credentials (HTTP 401)' >&2; exit 1")
            .starts_with("authentication failed: gh: Bad credentials"));
        assert!(run(r#"echo '{"errors":[{"type":"RATE_LIMITED"}]}'; echo 'gh: API rate limit exceeded' >&2; exit 1"#)
            .starts_with("rate limited"));
        assert_eq!(
            run("echo 'fatal: unable to access' >&2; exit 128"),
            "unavailable: fatal: unable to access"
        );
    }

    #[test]
    fn graphql_budget_reads_the_rate_limit_resource() {
        let response = serde_json::json!({
            "resources": {"graphql": {"limit": 5000, "remaining": 4921, "reset": 1792530300}}
        });
        assert_eq!(
            parse_graphql_budget(&response.to_string()),
            Some(GraphqlBudget {
                remaining: 4921,
                limit: 5000,
                reset: 1792530300
            })
        );
    }

    #[test]
    fn prune_keeps_a_moved_task_while_its_branch_has_an_open_review() {
        let fixture = loopflow_test_support::TestRepo::new();
        let path = fixture.create_named_worktree("moved");
        let mut ownership = super::WorktreeOwnership::default();
        ownership
            .departed_checkouts
            .insert(path.clone(), ("INF-1".into(), "mini".into()));
        let local =
            super::inspect_checkout(&path, Some("moved"), fixture.path(), "main", &ownership)
                .unwrap();
        let classify = |pulls| {
            super::classify(&path, Some("moved"), &local, pulls, &ownership, false).unwrap()
        };
        let open = [PullRequestNode {
            number: 1,
            head: "earlier".into(),
            state: PullRequestState::Open,
        }];
        assert!(matches!(
            classify(Some(&open)),
            super::PruneVerdict::Keep(super::WorktreeKeepReason::OpenPullRequest)
        ));
        assert!(matches!(
            classify(None),
            super::PruneVerdict::Keep(super::WorktreeKeepReason::PullRequestUnknown)
        ));
        assert!(matches!(
            classify(Some(&[])),
            super::PruneVerdict::Remove(_)
        ));
    }

    #[test]
    fn live_checkout_survives_removal_even_when_reserved_after_listing() {
        use crate::ops::{wt, NullProgress};
        let ledger = crate::journal::TestLedgerGuard::new();
        let store =
            crate::store::opening::open_ephemeral(&ledger.home().join("loopflow.db")).unwrap();
        let fixture = loopflow_test_support::TestRepo::new();
        let repo = fixture.path();
        let path = fixture.create_named_worktree("topic");
        git(&path, &["push", "origin", "topic"]);
        let target = super::WorktreePruneTarget {
            branch: Some("topic".into()),
            head: fixture.head_sha(),
            path: path.clone(),
            reason: WorktreePruneReason::Merged,
            source_changes: 0,
            saved_ref: None,
        };
        let deletion = wt::prepare_delete(repo, "topic", true).unwrap();
        // No process has the checkout open. A live launcher reserved a Session
        // during remote lookup and has yet to record the agent PID.
        let nested = path.join("nested");
        fs::create_dir(&nested).unwrap();
        let launcher = store.test_lf_process();
        store.test_session("late", &crate::session_record::new_artifact_key());
        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET agent_process_id='agent-late' WHERE id='late'",
                [],
            )
            .unwrap();
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET cwd=?1,agent_started_at=?2,
             attached_lf_process_id=?3,attached_pid=?4,attached_os_started_at=?2 WHERE id='late'",
                rusqlite::params![nested.to_str().unwrap(), started, launcher, pid],
            )
            .unwrap();
        let refused = |error: String| assert!(error.contains("Session late"), "{error}");
        refused(
            super::remove_worktree_target(repo, &target, |_| {})
                .unwrap_err()
                .to_string(),
        );
        refused(
            wt::apply_delete(deletion, &NullProgress)
                .unwrap_err()
                .to_string(),
        );
        refused(
            wt::release_checkout(repo, "topic", &path)
                .unwrap_err()
                .to_string(),
        );
        for scope in [None, Some("wave"), Some("repository")] {
            store.conn.lock().unwrap().execute(
                "UPDATE agent_sessions SET agent_pid=?1,agent_os_started_at=?2,primary_scope=?3 WHERE id='late'",
                rusqlite::params![pid,started,scope],
            ).unwrap();
            for force in [false, true] {
                refused(
                    wt::delete_worktree(repo, "topic", force, &NullProgress)
                        .unwrap_err()
                        .to_string(),
                );
            }
        }
        assert!(path.exists());
        assert_eq!(crate::git::rev_parse(repo, "topic").unwrap(), target.head);
        assert_eq!(
            crate::git::rev_parse(fixture.bare_path(), "topic").unwrap(),
            target.head
        );
        store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET completed_at=unixepoch() WHERE id='late'",
                [],
            )
            .unwrap();
        wt::release_checkout(repo, "topic", &path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn prune_rechecks_the_checkout_before_removing_it() {
        for change in [
            "commit",
            "branch",
            "tracked",
            "untracked",
            "symlink",
            "opened",
        ] {
            let fixture = loopflow_test_support::TestRepo::new();
            let path = fixture.create_named_worktree("finished");
            fs::write(path.join("work.txt"), "delivered").unwrap();
            git(&path, &["add", "."]);
            git(&path, &["commit", "-qm", "delivered"]);
            let target = super::WorktreePruneTarget {
                branch: Some("finished".to_string()),
                head: crate::git::rev_parse(&path, "HEAD").unwrap(),
                path: path.clone(),
                reason: WorktreePruneReason::Merged,
                source_changes: 0,
                saved_ref: None,
            };
            let _held =
                (change == "opened").then(|| fs::File::open(path.join("work.txt")).unwrap());
            match change {
                "opened" => (),
                "commit" => git(&path, &["commit", "--allow-empty", "-qm", "more work"]),
                "branch" => git(&path, &["checkout", "-b", "new-work"]),
                "tracked" => fs::write(path.join("work.txt"), "unfinished").unwrap(),
                "untracked" => fs::write(path.join("notes.txt"), "unfinished").unwrap(),
                "symlink" => {
                    // Ignore the symlink itself so prune reaches scratch backup.
                    crate::git::exclude(&path, "/.lf/scratch").unwrap();
                    fs::create_dir_all(path.join(".lf")).unwrap();
                    std::os::unix::fs::symlink(fixture.path(), path.join(".lf/scratch")).unwrap();
                }
                _ => unreachable!(),
            }
            let error = super::remove_worktree_target(fixture.path(), &target, |_| {}).unwrap_err();
            if change == "symlink" {
                assert!(
                    error.to_string().contains("lf worktree rm --force"),
                    "{error}"
                );
            }
            assert!(path.exists());
            assert!(crate::git::rev_parse(fixture.path(), "finished").is_ok());
            if matches!(change, "tracked" | "untracked") {
                let file = if change == "tracked" {
                    "work.txt"
                } else {
                    "notes.txt"
                };
                assert_eq!(fs::read_to_string(path.join(file)).unwrap(), "unfinished");
            }
        }
    }

    #[test]
    fn prune_preserves_protected_terminal_checkouts() {
        let fixture = loopflow_test_support::TestRepo::new();
        let path = fixture.create_named_worktree("protected");
        // Path protection also includes a process holding a nested directory.
        fs::create_dir(path.join("nested")).unwrap();
        let nested = path.join("nested");
        assert!(super::held_by(&path, [(&nested, ())]).is_some());
        let target = super::WorktreePruneTarget {
            branch: Some("protected".to_string()),
            head: crate::git::rev_parse(&path, "HEAD").unwrap(),
            path: path.clone(),
            reason: WorktreePruneReason::Merged,
            source_changes: 0,
            saved_ref: None,
        };
        let _lease =
            crate::git::acquire_worktree_lease(fixture.path(), &path, "live operation").unwrap();
        assert!(super::remove_worktree_target(fixture.path(), &target, |_| {}).is_err());
        assert!(path.exists());
    }

    #[test]
    fn worktree_segment_rejects_dots() {
        let err = WorktreeSegment::parse("api.v2").unwrap_err();
        assert_eq!(err, PlacementError::DotsReserved("api.v2".to_string()));
    }

    #[test]
    fn main_placement_creates_flat_branch() {
        let repo = init_repo();
        let segment = WorktreeSegment::parse("child").unwrap();
        let plan =
            plan_branch_placement(repo.path(), segment, None, repo.path().join("child")).unwrap();

        assert_eq!(plan.branch, "loopflow/child");
        assert_eq!(plan.base_ref, "main");
        assert_eq!(plan.strategy, PlacementStrategy::Create);
    }

    #[test]
    fn persistence_uses_git_boolean_values() {
        let repo = init_repo();
        git(repo.path(), &["commit", "--allow-empty", "-m", "initial"]);
        for (value, expected) in [("yes", true), ("off", false)] {
            git(
                repo.path(),
                &["config", "branch.main.loopflow-persistent", value],
            );
            assert_eq!(
                super::is_persistent_worktree(repo.path()).unwrap(),
                expected
            );
        }
        git(
            repo.path(),
            &["config", "branch.main.loopflow-persistent", "invalid"],
        );
        assert!(super::is_persistent_worktree(repo.path()).is_err());
    }

    #[test]
    fn nested_wave_segments_cannot_collapse_into_flat_slugs() {
        let nested = wave_agent_segment("platform/security").unwrap();
        let flat = wave_agent_segment("platform-security").unwrap();

        assert_ne!(nested, flat);
        assert!(nested.as_str().starts_with("wave-platform-security-"));
    }
}
