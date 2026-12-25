//! Local and remote holdings inspection before rental give-back.
//!
//! Discovers every registered repository, live Workspace, and linked Git
//! worktree on a Machine, plus live recorded processes across all harnesses.
//! Shared between `lf machine holdings` (unpushed/unknown gating) and
//! `checkout_scratch` (final note export).

use crate::git::worktrees::{
    git_common_dir, is_detached_ready_worktree, legacy_ready_path, registered_worktrees,
};
use crate::process::os_process::{began_before_boot, process_identity_evidence};
use crate::process::OsProcess;
use crate::store::ProcessIdentityEvidence;
use anyhow::{anyhow, Context};
use loopflow_model::durable::{Machine, TaskId};
use loopflow_storage::graph_process::RunOwner;
use loopflow_storage::rental::RemoteHoldings;
use loopflow_storage::sqlite::retention::Owner;
use loopflow_storage::sqlite::SqliteStore;
use loopflow_storage::StoreError;
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// Timeout for the remote `lf machine holdings` SSH probe.
const HOLDINGS_TIMEOUT: Duration = Duration::from_secs(30);

/// Inspect every registered repository, live Workspace, linked Git worktree,
/// and live recorded process on this Machine.
pub fn local_holdings(sqlite: &SqliteStore) -> anyhow::Result<RemoteHoldings> {
    local_holdings_with_home(sqlite, dirs::home_dir().as_deref())
}

fn local_holdings_with_home(
    sqlite: &SqliteStore,
    user_home: Option<&Path>,
) -> anyhow::Result<RemoteHoldings> {
    let mut unpushed = Vec::new();
    let mut unknown = Vec::new();
    let live_processes = count_live_processes(sqlite, &mut unknown)?;
    let inventory = discover_checkouts(sqlite, user_home)?;
    unknown.extend(inventory.unknown);

    let mut checked_out_heads: HashMap<PathBuf, BTreeSet<String>> = HashMap::new();
    for checkout in &inventory.checkouts {
        inspect_checkout_status(&checkout.path, &mut unpushed, &mut unknown);
        if let Some(head) = inspect_checkout_head(&checkout.path, &mut unpushed, &mut unknown) {
            if let Some(repo) = &checkout.repo {
                checked_out_heads
                    .entry(repo.clone())
                    .or_default()
                    .insert(head);
            }
        }
    }
    for repo in &inventory.inspected_repositories {
        let heads = checked_out_heads.get(repo);
        inspect_repo_branches(repo, heads, &mut unpushed, &mut unknown);
        inspect_repo_stashes(repo, &mut unpushed, &mut unknown);
        inspect_repo_pruned(repo, &mut unpushed, &mut unknown);
    }

    Ok(RemoteHoldings {
        live_processes,
        unpushed,
        unknown,
    })
}

pub(super) fn remote_holdings(machine: &Machine) -> anyhow::Result<RemoteHoldings> {
    let args = ["machine", "holdings", "--json"].map(str::to_owned);
    let stdout = crate::runtime::block_on(crate::machine::ssh::request_at(
        &machine.id,
        &machine.route,
        &args,
        None,
        HOLDINGS_TIMEOUT,
        &[],
        false,
    ))?;
    serde_json::from_slice(&stdout).context("invalid holdings response")
}

// ---------------------------------------------------------------------------
// Process liveness
// ---------------------------------------------------------------------------

fn count_live_processes(sqlite: &SqliteStore, unknown: &mut Vec<String>) -> anyhow::Result<usize> {
    let mut live = 0;

    for owner in sqlite.running_owners()? {
        // A reserved Graph step with no PID stands or falls with its parent
        // graph_run, which `running_owners` already checks.
        if owner.pid.is_none() && matches!(owner.owner, Owner::Run(RunOwner::GraphStep)) {
            continue;
        }
        count_recorded_owner(
            &format!("process {}", owner.id),
            owner.pid,
            owner.os_started_at,
            owner.started_at,
            &mut live,
            unknown,
        );
    }

    for identity in sqlite.reserved_session_agents()? {
        if began_before_boot(identity.started_at) {
            continue;
        }
        // Only the `lf` holder starts a reserved Session agent; with none, nothing will.
        if let Some(holder) = identity.holder.as_ref() {
            count_recorded_owner(
                &format!("reserved agent {} holder", identity.id),
                holder.pid,
                holder.os_started_at,
                None,
                &mut live,
                unknown,
            );
        }
    }

    Ok(live)
}

fn count_recorded_owner(
    label: &str,
    pid: Option<u32>,
    os_started_at: Option<i64>,
    started_at: Option<i64>,
    live: &mut usize,
    unknown: &mut Vec<String>,
) {
    if started_at.is_some_and(began_before_boot) {
        return;
    }
    match (pid, os_started_at) {
        (Some(pid), Some(os_started_at)) => match process_identity_evidence(pid, os_started_at) {
            ProcessIdentityEvidence::Live => *live += 1,
            ProcessIdentityEvidence::Dead => {}
            ProcessIdentityEvidence::Unknown => {
                unknown.push(format!("could not verify {label} (pid {pid})"));
            }
        },
        (Some(pid), None) => match OsProcess::read(pid) {
            Ok(Some(_)) => *live += 1,
            Ok(None) => {}
            Err(error) => {
                unknown.push(format!("could not verify {label} (pid {pid}): {error}"));
            }
        },
        // Post-boot reservation without a recorded PID yet.
        (None, _) => *live += 1,
    }
}

// ---------------------------------------------------------------------------
// Shared checkout inventory (local_holdings + checkout_scratch)
// ---------------------------------------------------------------------------

pub(super) struct DiscoveredCheckout {
    pub(super) repo: Option<PathBuf>,
    pub(super) path: PathBuf,
    pub(super) branch: Option<String>,
}

pub(super) struct CheckoutInventory {
    pub(super) inspected_repositories: BTreeSet<PathBuf>,
    pub(super) checkouts: Vec<DiscoveredCheckout>,
    pub(super) unknown: Vec<String>,
}

#[derive(Default)]
struct Candidates {
    repositories: BTreeSet<PathBuf>,
    extra_checkouts: BTreeSet<PathBuf>,
    unknown: Vec<String>,
}

impl Candidates {
    fn register(&mut self, path: &Path, registered: bool) -> bool {
        let dot_git = path.join(".git");
        // Check symlink_metadata first so a broken `.git` symlink is reported
        // as unknown rather than treated as an absent plain directory.
        match std::fs::symlink_metadata(&dot_git) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if registered {
                    self.unknown.push(format!(
                        "{} missing or unreadable git checkout",
                        path.display()
                    ));
                }
                return false;
            }
            Err(error) => {
                self.unknown.push(format!(
                    "{} could not inspect .git: {error}",
                    path.display()
                ));
                return true;
            }
        }
        let meta = match std::fs::metadata(&dot_git) {
            Ok(meta) => meta,
            Err(error) => {
                self.unknown.push(format!(
                    "{} could not inspect .git: {error}",
                    path.display()
                ));
                return true;
            }
        };
        let canonical = match path.canonicalize() {
            Ok(canonical) => canonical,
            Err(error) => {
                self.unknown.push(format!(
                    "{} could not resolve checkout path: {error}",
                    path.display()
                ));
                return true;
            }
        };
        if meta.is_dir() {
            self.repositories.insert(canonical);
        } else if meta.is_file() {
            match git_common_dir(&canonical)
                .map_err(|error| error.to_string())
                .and_then(|common| main_repo_from_common_dir(&common))
            {
                Ok(main_repo) => {
                    self.repositories.insert(main_repo);
                    self.extra_checkouts.insert(canonical);
                }
                Err(error) => {
                    self.unknown.push(format!(
                        "{} could not resolve git repository: {error}",
                        path.display()
                    ));
                }
            }
        } else {
            self.unknown
                .push(format!("{} unsupported .git entry", path.display()));
        }
        true
    }

    fn scan_repo_root(&mut self, root: &Path) {
        for path in child_dirs(root, true, &mut self.unknown) {
            self.register(&path, false);
        }
    }

    fn scan_workspace_root(&mut self, root: &Path) {
        for slot in child_dirs(root, true, &mut self.unknown) {
            if self.register(&slot, false) {
                continue;
            }
            for child in child_dirs(&slot, false, &mut self.unknown) {
                if child.file_name() == Some(OsStr::new(".ready"))
                    && !is_named_branch_checkout(&child)
                {
                    continue;
                }
                self.register(&child, false);
            }
        }
    }
}

pub(super) fn discover_checkouts(
    sqlite: &SqliteStore,
    user_home: Option<&Path>,
) -> anyhow::Result<CheckoutInventory> {
    let registered_repos = sqlite.repository_paths()?;
    let live_workspaces = sqlite.live_workspaces()?;
    let lf_home = sqlite.home_dir()?;

    let mut candidates = Candidates::default();
    for repo in &registered_repos {
        candidates.register(repo, true);
    }

    let (configured_repo_root, configured_workspaces_dir) =
        match crate::config::placement::global_settings_at(&lf_home) {
            Ok(config) => (config.repo_root, config.workspaces_dir),
            Err(error) => {
                candidates.unknown.push(format!(
                    "could not read global settings at {}: {error:#}",
                    lf_home.display()
                ));
                (None, None)
            }
        };

    let mut repo_roots = BTreeSet::new();
    if let Some(root) = configured_repo_root {
        match expand_with_home(&root, user_home) {
            Ok(path) => {
                repo_roots.insert(normalize_path(&path));
            }
            Err(error) => candidates.unknown.push(format!("{error:#}")),
        }
    }
    if let Some(home) = user_home {
        repo_roots.insert(normalize_path(&home.join("src")));
    }

    let mut workspace_roots = BTreeSet::new();
    if let Some(root) = configured_workspaces_dir {
        match expand_with_home(&root, user_home) {
            Ok(path) => {
                workspace_roots.insert(normalize_path(&path));
            }
            Err(error) => candidates.unknown.push(format!("{error:#}")),
        }
    }
    workspace_roots.insert(normalize_path(&lf_home.join("workspaces")));
    if let Some(home) = user_home {
        workspace_roots.insert(normalize_path(&home.join(".lf/workspaces")));
    }

    for root in &repo_roots {
        candidates.scan_repo_root(root);
    }
    for root in &workspace_roots {
        candidates.scan_workspace_root(root);
    }

    let mut missing_workspaces = Vec::new();
    for workspace in &live_workspaces {
        match workspace.path.try_exists() {
            Ok(true) => {
                candidates.register(&workspace.path, true);
            }
            Ok(false) => missing_workspaces.push(workspace),
            Err(error) => {
                candidates.unknown.push(format!(
                    "{} could not inspect live Workspace: {error}",
                    workspace.path.display()
                ));
            }
        }
    }

    let mut unknown = candidates.unknown;
    let mut inspected_repositories = BTreeSet::new();
    let mut prunable_paths = BTreeSet::new();
    let mut seen_checkouts = BTreeSet::new();
    let mut checkouts = Vec::new();

    for repo in &candidates.repositories {
        let worktrees = match registered_worktrees(repo) {
            Ok(worktrees) => worktrees,
            Err(error) => {
                unknown.push(format!(
                    "{} git worktree list failed: {error}",
                    repo.display()
                ));
                continue;
            }
        };
        inspected_repositories.insert(repo.clone());
        let legacy_ready = legacy_ready_path(&worktrees);
        for wt in worktrees {
            if wt.bare {
                continue;
            }
            if is_detached_ready_worktree(&wt, legacy_ready.as_deref()) {
                seen_checkouts.insert(normalize_path(&wt.path));
                continue;
            }
            if wt.prunable {
                prunable_paths.insert(normalize_path(&wt.path));
                unknown.push(format!("{} prunable worktree", wt.path.display()));
                continue;
            }
            match wt.path.join(".git").try_exists() {
                Ok(true) => {}
                Ok(false) => {
                    prunable_paths.insert(normalize_path(&wt.path));
                    unknown.push(format!("{} missing worktree", wt.path.display()));
                    continue;
                }
                Err(error) => {
                    prunable_paths.insert(normalize_path(&wt.path));
                    unknown.push(format!(
                        "{} could not inspect worktree: {error}",
                        wt.path.display()
                    ));
                    continue;
                }
            }
            let canonical = match wt.path.canonicalize() {
                Ok(path) => path,
                Err(error) => {
                    unknown.push(format!(
                        "{} could not resolve worktree path: {error}",
                        wt.path.display()
                    ));
                    continue;
                }
            };
            if seen_checkouts.insert(canonical.clone()) {
                checkouts.push(DiscoveredCheckout {
                    repo: Some(repo.clone()),
                    path: canonical,
                    branch: wt.branch,
                });
            }
        }
    }

    for extra in candidates.extra_checkouts {
        if !seen_checkouts.insert(extra.clone()) {
            continue;
        }
        let repo = git_common_dir(&extra)
            .ok()
            .and_then(|common| main_repo_from_common_dir(&common).ok());
        let branch = crate::git::current_branch(&extra).ok().flatten();
        checkouts.push(DiscoveredCheckout {
            repo,
            path: extra,
            branch,
        });
    }

    for workspace in missing_workspaces {
        let normalized = normalize_path(&workspace.path);
        if prunable_paths.contains(&normalized) {
            continue;
        }
        let repo_inspected = sqlite
            .repository_path(&workspace.repo_id)?
            .map(|path| normalize_path(Path::new(&path)))
            .is_some_and(|repo| inspected_repositories.contains(&repo));
        let cleanly_retired = if repo_inspected {
            match workspace.work_id.as_ref() {
                Some(task) if sqlite.task_move_in_flight(task)?.is_none() => {
                    let (here, ownership) = sqlite.saved_task_ownership(task)?;
                    ownership.owner_elsewhere(&here).is_some() || task_is_terminal(sqlite, task)?
                }
                _ => false,
            }
        } else {
            false
        };
        if !cleanly_retired {
            unknown.push(format!(
                "{} missing live Workspace",
                workspace.path.display()
            ));
        }
    }

    Ok(CheckoutInventory {
        inspected_repositories,
        checkouts,
        unknown,
    })
}

fn task_is_terminal(sqlite: &SqliteStore, task: &TaskId) -> anyhow::Result<bool> {
    match sqlite.task_state(task) {
        Ok(state) => Ok(state.is_terminal()),
        Err(StoreError::NotFound | StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

fn expand_with_home(path: &Path, user_home: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Ok(suffix) = path.strip_prefix("~") {
        let home = user_home
            .ok_or_else(|| anyhow!("home directory unavailable for {}", path.display()))?;
        Ok(home.join(suffix))
    } else {
        Ok(path.to_path_buf())
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    crate::store::canonicalize_with_missing_tail(path).unwrap_or_else(|_| path.to_path_buf())
}

fn is_dir_entry(path: &Path, unknown: &mut Vec<String>) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_dir(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            unknown.push(format!(
                "{} could not inspect directory: {error}",
                path.display()
            ));
            false
        }
    }
}

fn child_dirs(dir: &Path, missing_ok: bool, unknown: &mut Vec<String>) -> Vec<PathBuf> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if missing_ok && error.kind() == std::io::ErrorKind::NotFound => {
            return Vec::new();
        }
        Err(error) => {
            unknown.push(format!(
                "{} could not read directory: {error}",
                dir.display()
            ));
            return Vec::new();
        }
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                unknown.push(format!(
                    "{} could not read directory entry: {error}",
                    dir.display()
                ));
                continue;
            }
        };
        let path = entry.path();
        if is_dir_entry(&path, unknown) {
            dirs.push(path);
        }
    }
    dirs
}

fn main_repo_from_common_dir(common_dir: &Path) -> Result<PathBuf, String> {
    let candidate = if common_dir.file_name() == Some(OsStr::new(".git")) {
        common_dir.parent().unwrap_or(common_dir)
    } else {
        common_dir
    };
    candidate
        .canonicalize()
        .map_err(|error| format!("{}: {error}", candidate.display()))
}

// ---------------------------------------------------------------------------
// Per-checkout & per-repository git checks
// ---------------------------------------------------------------------------

fn inspect_checkout_status(path: &Path, unpushed: &mut Vec<String>, unknown: &mut Vec<String>) {
    let stdout = match git_stdout_bytes(
        path,
        &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
    ) {
        Ok(stdout) => stdout,
        Err(error) => {
            unknown.push(format!("{} git status failed: {error}", path.display()));
            return;
        }
    };
    let (dirty, untracked) = match parse_status_z(&stdout) {
        Ok(flags) => flags,
        Err(error) => {
            unknown.push(format!(
                "{} git status output invalid: {error}",
                path.display()
            ));
            return;
        }
    };
    if dirty {
        unpushed.push(format!("{} uncommitted changes", path.display()));
    }
    if untracked {
        unpushed.push(format!("{} untracked files", path.display()));
    }
}

fn parse_status_z(bytes: &[u8]) -> Result<(bool, bool), &'static str> {
    let mut dirty = false;
    let mut untracked = false;
    let mut entries = bytes.split(|&b| b == 0);
    while let Some(entry) = entries.next() {
        if entry.is_empty() {
            continue;
        }
        if entry.len() < 3 {
            return Err("truncated porcelain status entry");
        }
        let (x, y) = (entry[0], entry[1]);
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            // Rename/copy emits a second NUL-terminated original path.
            let _ = entries.next();
        }
        if x == b'?' && y == b'?' {
            untracked = true;
        } else if x != b'!' || y != b'!' {
            dirty = true;
        }
    }
    Ok((dirty, untracked))
}

fn inspect_checkout_head(
    path: &Path,
    unpushed: &mut Vec<String>,
    unknown: &mut Vec<String>,
) -> Option<String> {
    let head = match git_output(path, &["rev-parse", "--verify", "-q", "HEAD"]) {
        Ok(output) => output,
        Err(error) => {
            unknown.push(format!(
                "{} could not resolve HEAD: {error}",
                path.display()
            ));
            return None;
        }
    };
    if !head.status.success() {
        if is_unborn_head(path) {
            return None;
        }
        unknown.push(format!(
            "{} could not resolve HEAD: {}",
            path.display(),
            stderr_summary(&head.stderr, head.status)
        ));
        return None;
    }
    let sha = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    if sha.is_empty() {
        unknown.push(format!("{} empty HEAD revision", path.display()));
        return None;
    }
    match count_rev_list(path, &["HEAD", "--not", "--remotes"]) {
        Ok(0) => {}
        Ok(count) => unpushed.push(format!(
            "{} {count} commit(s) not on a remote",
            path.display()
        )),
        Err(error) => unknown.push(format!("{} git rev-list failed: {error}", path.display())),
    }
    Some(sha)
}

fn is_named_branch_checkout(path: &Path) -> bool {
    git_output(path, &["symbolic-ref", "-q", "HEAD"]).is_ok_and(|out| out.status.success())
}

fn is_unborn_head(path: &Path) -> bool {
    let Ok(symref) = git_stdout_bytes(path, &["symbolic-ref", "-q", "HEAD"]) else {
        return false;
    };
    let target = String::from_utf8_lossy(&symref);
    let target = target.trim();
    !target.is_empty()
        && git_output(path, &["show-ref", "--verify", "-q", target])
            .is_ok_and(|out| out.status.code() == Some(1))
}

fn inspect_repo_branches(
    repo: &Path,
    checked_out_heads: Option<&BTreeSet<String>>,
    unpushed: &mut Vec<String>,
    unknown: &mut Vec<String>,
) {
    let mut args = vec!["--branches", "--not", "--remotes"];
    if let Some(heads) = checked_out_heads {
        args.extend(heads.iter().map(String::as_str));
    }
    match count_rev_list(repo, &args) {
        Ok(0) => {}
        Ok(count) => unpushed.push(format!(
            "{} {count} commit(s) on local branch(es) not on a remote",
            repo.display()
        )),
        Err(error) => unknown.push(format!(
            "{} could not check local branches: {error}",
            repo.display()
        )),
    }
}

fn inspect_repo_stashes(repo: &Path, unpushed: &mut Vec<String>, unknown: &mut Vec<String>) {
    match git_output(repo, &["show-ref", "--verify", "-q", "refs/stash"]) {
        Ok(out) if out.status.code() == Some(1) => return,
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            unknown.push(format!(
                "{} could not check refs/stash: {}",
                repo.display(),
                stderr_summary(&out.stderr, out.status)
            ));
            return;
        }
        Err(error) => {
            unknown.push(format!(
                "{} could not check refs/stash: {error}",
                repo.display()
            ));
            return;
        }
    }
    match count_rev_list(repo, &["--walk-reflogs", "refs/stash"]) {
        Ok(count) => unpushed.push(format!("{} {} stash(es)", repo.display(), count.max(1))),
        Err(error) => unknown.push(format!(
            "{} could not check stashes: {error}",
            repo.display()
        )),
    }
}

fn inspect_repo_pruned(repo: &Path, unpushed: &mut Vec<String>, unknown: &mut Vec<String>) {
    match count_rev_list(repo, &["--glob=refs/lf/pruned/*", "--not", "--remotes"]) {
        Ok(0) => {}
        Ok(count) => unpushed.push(format!(
            "{} {count} commit(s) saved under refs/lf/pruned/",
            repo.display()
        )),
        Err(error) => unknown.push(format!(
            "{} could not check refs/lf/pruned/: {error}",
            repo.display()
        )),
    }
}

fn count_rev_list(repo: &Path, rev_args: &[&str]) -> Result<usize, String> {
    let mut args = Vec::with_capacity(rev_args.len() + 2);
    args.extend(["rev-list", "--count"]);
    args.extend_from_slice(rev_args);
    let stdout = git_stdout_bytes(repo, &args)?;
    String::from_utf8_lossy(&stdout)
        .trim()
        .parse::<usize>()
        .map_err(|error| format!("invalid commit count: {error}"))
}

fn git_output(path: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())
}

fn git_stdout_bytes(path: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git_output(path, args)?;
    if !output.status.success() {
        return Err(stderr_summary(&output.stderr, output.status));
    }
    Ok(output.stdout)
}

fn stderr_summary(stderr: &[u8], status: std::process::ExitStatus) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| status.to_string())
}

#[cfg(test)]
mod tests {
    use loopflow_model::durable::{MachineId, RepositoryId, TaskId};
    use loopflow_storage::sqlite::SqliteStore;
    use loopflow_storage::work::task::{LinearWritebackState, Observation, Task};
    use std::path::{Path, PathBuf};

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.com")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} in {} failed: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    struct RepoFixture {
        _root: tempfile::TempDir,
        home: PathBuf,
        store: SqliteStore,
        repo: PathBuf,
        repo_id: RepositoryId,
        worktree: PathBuf,
    }

    impl RepoFixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().join("home");
            let lf_home = home.join(".lf");
            let origin = root.path().join("origin.git");
            let repo = home.join("src/app");
            let worktree = lf_home.join("workspaces/app-slot/loo-570");
            std::fs::create_dir_all(&lf_home).unwrap();
            std::fs::create_dir_all(repo.parent().unwrap()).unwrap();
            std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();

            std::process::Command::new("git")
                .args(["init", "--bare", "-b", "main"])
                .arg(&origin)
                .status()
                .unwrap();
            std::process::Command::new("git")
                .args(["clone"])
                .arg(&origin)
                .arg(&repo)
                .status()
                .unwrap();
            std::fs::write(repo.join("README.md"), "hello\n").unwrap();
            git(&repo, &["add", "README.md"]);
            git(&repo, &["commit", "-m", "init"]);
            git(&repo, &["push", "-u", "origin", "main"]);
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-b",
                    "feature/loo-570",
                    worktree.to_str().unwrap(),
                ],
            );
            git(&worktree, &["push", "-u", "origin", "feature/loo-570"]);

            let store =
                crate::store::opening::open_ephemeral(&lf_home.join("loopflow.db")).unwrap();
            let canonical_repo = repo.canonicalize().unwrap();
            let canonical_wt = worktree.canonicalize().unwrap();
            let repo_id = RepositoryId::new();
            let inputs = store
                .repository_registration(&canonical_repo.to_string_lossy())
                .unwrap();
            assert!(store
                .register_repository(
                    &canonical_repo.to_string_lossy(),
                    &inputs,
                    &repo_id,
                    true,
                    None,
                )
                .unwrap());

            Self {
                _root: root,
                home,
                store,
                repo: canonical_repo,
                repo_id,
                worktree: canonical_wt,
            }
        }

        fn attach_task_workspace(
            &self,
            identifier: &str,
            state: Option<&str>,
            completed_at: Option<&str>,
        ) -> TaskId {
            let head = git(&self.worktree, &["rev-parse", "HEAD"]);
            let now = time::OffsetDateTime::now_utc();
            let task = TaskId::new();
            self.store.seed_unplaced_task(&Task {
                parent_task_id: None,
                id: task.clone(),
                revision: 0,
                identifier: identifier.into(),
                title: identifier.into(),
                description: String::new(),
                rank: 0,
                assignee: None,
                due_date: None,
                state: state.map(str::to_owned),
                completed_at: completed_at.map(str::to_owned),
                tracker_id: None,
                tracker_synced_at: None,
                tracker_writeback: LinearWritebackState::Current,
                wave_id: None,
                repository_id: self.repo_id.clone(),
                project_id: None,
                worktree: None,
                workspace_slug: String::new(),
                branch: "feature/loo-570".into(),
                base_commit: head.clone(),
                parent_pr_id: None,
                created_at: now,
                updated_at: now,
                observation: Observation::NotRequired,
            });
            crate::store::ownership::claim_task(&self.store, &task).unwrap();
            let ws = self
                .store
                .reserve_workspace(
                    &self.repo_id,
                    &self.worktree,
                    "feature/loo-570",
                    &head,
                    "loo-570",
                    None,
                )
                .unwrap();
            self.store
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE workspaces SET work_id=?1 WHERE id=?2",
                    rusqlite::params![task.as_str(), ws.id.as_str()],
                )
                .unwrap();
            task
        }
    }

    #[test]
    fn clean_linked_checkout_ignores_scratch_lf_refs_and_detached_ready_cache() {
        let fx = RepoFixture::new();
        // Exclude `.lf/scratch/` the same way Loopflow excludes checkout notes.
        crate::git::exclude(&fx.repo, ".lf/scratch/").unwrap();
        std::fs::create_dir_all(fx.worktree.join(".lf/scratch")).unwrap();
        std::fs::write(fx.worktree.join(".lf/scratch/plan.md"), "notes\n").unwrap();

        // Write an unpushed internal `refs/lf/scratch/*` commit (orphan/local commit).
        let tree = git(&fx.repo, &["rev-parse", "HEAD^{tree}"]);
        let lf_commit = git(
            &fx.repo,
            &["commit-tree", &tree, "-m", "internal scratch snapshot"],
        );
        git(
            &fx.repo,
            &["update-ref", "refs/lf/scratch/loo-570", &lf_commit],
        );

        // Add both modern `.ready` and legacy `~/src/app.ready` detached warm caches.
        let ready = fx.worktree.with_file_name(".ready");
        git(
            &fx.repo,
            &[
                "worktree",
                "add",
                "--detach",
                ready.to_str().unwrap(),
                "origin/main",
            ],
        );
        let legacy_ready = fx.home.join("src/app.ready");
        git(
            &fx.repo,
            &[
                "worktree",
                "add",
                "--detach",
                legacy_ready.to_str().unwrap(),
                "origin/main",
            ],
        );
        // Add a plain non-git directory beside the repo and workspaces.
        std::fs::create_dir_all(fx.home.join("src/notes-only")).unwrap();

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert_eq!(holdings.live_processes, 0);
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // Shared inventory also exports `.lf/scratch/` from the discovered linked checkout.
        let exported =
            crate::rental::recovery::checkout_scratch_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].branch, "feature/loo-570");
    }

    #[test]
    fn linked_checkout_dirty_untracked_commits_branches_and_stashes_are_detected() {
        // 1. Dirty tracked edit in linked checkout (main clone stays clean).
        let fx = RepoFixture::new();
        std::fs::write(fx.worktree.join("README.md"), "edited\n").unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("loo-570") && item.contains("uncommitted changes")),
            "{holdings:?}"
        );
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // 2. Untracked file in linked checkout, even with status.showUntrackedFiles=no.
        git(&fx.worktree, &["checkout", "--", "README.md"]);
        git(&fx.repo, &["config", "status.showUntrackedFiles", "no"]);
        std::fs::write(fx.worktree.join("new.txt"), "draft\n").unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("loo-570") && item.contains("untracked files")),
            "{holdings:?}"
        );

        // 3. Clean linked checkout with a local-only commit on a branch.
        git(&fx.worktree, &["add", "new.txt"]);
        git(&fx.worktree, &["commit", "-m", "local only"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings.unpushed.iter().any(
                |item| item.contains("loo-570") && item.contains("1 commit(s) not on a remote")
            ),
            "{holdings:?}"
        );

        // 4. Clean linked checkout on detached HEAD with a local-only commit.
        let sha = git(&fx.worktree, &["rev-parse", "HEAD"]);
        git(&fx.worktree, &["checkout", "--detach", &sha]);
        git(&fx.repo, &["branch", "-D", "feature/loo-570"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings.unpushed.iter().any(
                |item| item.contains("loo-570") && item.contains("1 commit(s) not on a remote")
            ),
            "{holdings:?}"
        );

        // 5. Unchecked-out local branch with local-only commit.
        git(&fx.repo, &["branch", "unpushed-branch", &sha]);
        git(&fx.worktree, &["checkout", "--detach", "origin/main"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("1 commit(s) on local branch(es) not on a remote")),
            "{holdings:?}"
        );
        git(&fx.repo, &["branch", "-D", "unpushed-branch"]);

        // 6. Git stash entry (refs/stash).
        std::fs::write(fx.worktree.join("README.md"), "stashed\n").unwrap();
        git(&fx.worktree, &["stash", "push", "-m", "saved edits"]);
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("1 stash(es)")),
            "{holdings:?}"
        );
    }

    #[test]
    fn departed_pruned_workspace_is_clean_while_prunable_and_active_vanished_are_unknown() {
        let fx = RepoFixture::new();
        let task = fx.attach_task_workspace("LOO-570", None, None);

        // Remove worktree cleanly while Task is still owned on this rental -> unknown!
        git(
            &fx.repo,
            &["worktree", "remove", fx.worktree.to_str().unwrap()],
        );
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("loo-570") && item.contains("missing live Workspace")),
            "{holdings:?}"
        );

        // Move Task to another Machine -> departed pruned Workspace is clean!
        let peer = MachineId::new();
        crate::store::machines::add_machine(&fx.store, &peer, "ssh://peer", "peer").unwrap();
        crate::store::ownership::move_claim(&fx.store, &task, &peer).unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // Delete a worktree directory directly (leaving it prunable in Git) -> unknown!
        let second = fx.worktree.with_file_name("loo-571");
        git(
            &fx.repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/loo-571",
                second.to_str().unwrap(),
            ],
        );
        std::fs::remove_dir_all(&second).unwrap();
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("loo-571") && item.contains("prunable worktree")),
            "{holdings:?}"
        );
    }

    #[test]
    fn completed_and_abandoned_tasks_with_removed_worktrees_return_clean() {
        // Completed Task whose worktree was removed cleanly by `lf wt prune`.
        let fx = RepoFixture::new();
        let completed =
            fx.attach_task_workspace("LOO-572", Some("completed"), Some("2026-12-15T15:00:00Z"));
        assert!(fx.store.task_state(&completed).unwrap().is_terminal());
        git(
            &fx.repo,
            &["worktree", "remove", fx.worktree.to_str().unwrap()],
        );
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // Abandoned Task whose worktree was removed cleanly while `workspaces.ended_at IS NULL`.
        let fx = RepoFixture::new();
        let abandoned = fx.attach_task_workspace("LOO-573", None, None);
        fx.store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE tasks SET abandoned_at=1700000000 WHERE id=?1",
                [abandoned.as_str()],
            )
            .unwrap();
        assert!(fx.store.task_state(&abandoned).unwrap().is_terminal());
        git(
            &fx.repo,
            &["worktree", "remove", fx.worktree.to_str().unwrap()],
        );
        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
    }

    #[test]
    fn depth_one_checkout_with_git_submodule_under_workspaces_dir_returns_clean() {
        let fx = RepoFixture::new();
        let sub_origin = fx._root.path().join("sub-origin.git");
        let sub_seed = fx._root.path().join("sub-seed");
        let depth_one = fx.home.join(".lf/workspaces/depth-one-checkout");
        let depth_one_origin = fx._root.path().join("depth-one-origin.git");

        std::process::Command::new("git")
            .args(["init", "--bare", "-b", "main"])
            .arg(&sub_origin)
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["clone"])
            .arg(&sub_origin)
            .arg(&sub_seed)
            .status()
            .unwrap();
        std::fs::write(sub_seed.join("lib.txt"), "sub\n").unwrap();
        git(&sub_seed, &["add", "lib.txt"]);
        git(&sub_seed, &["commit", "-m", "init submodule"]);
        git(&sub_seed, &["push", "-u", "origin", "main"]);

        std::process::Command::new("git")
            .args(["init", "--bare", "-b", "main"])
            .arg(&depth_one_origin)
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["clone"])
            .arg(&depth_one_origin)
            .arg(&depth_one)
            .status()
            .unwrap();
        std::fs::write(depth_one.join("README.md"), "top\n").unwrap();
        git(&depth_one, &["add", "README.md"]);
        git(&depth_one, &["commit", "-m", "init top"]);
        git(
            &depth_one,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                sub_origin.to_str().unwrap(),
                "vendor-sub",
            ],
        );
        git(&depth_one, &["commit", "-m", "add submodule"]);
        git(&depth_one, &["push", "-u", "origin", "main"]);

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
    }

    #[test]
    fn refs_lf_pruned_commits_refuse_give_back_while_scratch_and_turns_stay_clean() {
        let fx = RepoFixture::new();
        let tree = git(&fx.repo, &["rev-parse", "HEAD^{tree}"]);
        let scratch_commit = git(&fx.repo, &["commit-tree", &tree, "-m", "scratch snapshot"]);
        let turn_commit = git(&fx.repo, &["commit-tree", &tree, "-m", "turn snapshot"]);
        git(
            &fx.repo,
            &["update-ref", "refs/lf/scratch/loo-570", &scratch_commit],
        );
        git(
            &fx.repo,
            &[
                "update-ref",
                "refs/lf/pruned-scratch/loo-570",
                &scratch_commit,
            ],
        );
        git(
            &fx.repo,
            &["update-ref", "refs/lf/turns/loo-570/1", &turn_commit],
        );

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(holdings.unpushed.is_empty(), "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");

        // A `refs/lf/pruned/*` ref pointing at a local-only commit saved by `lf wt prune`
        // must refuse unforced give-back.
        let head = git(&fx.repo, &["rev-parse", "HEAD"]);
        let pruned_commit = git(
            &fx.repo,
            &["commit-tree", &tree, "-p", &head, "-m", "pruned local work"],
        );
        let short = &pruned_commit[..12];
        git(
            &fx.repo,
            &[
                "update-ref",
                &format!("refs/lf/pruned/feature/old-work/{short}"),
                &pruned_commit,
            ],
        );

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert!(
            holdings
                .unpushed
                .iter()
                .any(|item| item.contains("1 commit(s) saved under refs/lf/pruned/")),
            "{holdings:?}"
        );
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
    }

    #[test]
    fn broken_git_and_unreadable_directories_record_unknown_inventory() {
        use std::os::unix::fs::PermissionsExt;

        let fx = RepoFixture::new();
        // Corrupt `.git` pointer inside workspaces_dir.
        let broken = fx.home.join(".lf/workspaces/app-slot/broken-wt");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(".git"), "gitdir: /nonexistent/path\n").unwrap();

        // Unreadable directory under ~/src.
        let locked = fx.home.join("src/locked-dir");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();

        // Restore permissions before asserting so tempdir cleanup always succeeds.
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));

        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("broken-wt")),
            "{holdings:?}"
        );
        assert!(
            holdings
                .unknown
                .iter()
                .any(|item| item.contains("locked-dir")),
            "{holdings:?}"
        );
    }

    #[test]
    fn live_processes_count_non_claude_and_reserved_agents_and_skip_dead_owners() {
        let fx = RepoFixture::new();
        let pid = std::process::id();
        let started = crate::process::os_process::process_started_at(pid)
            .unwrap()
            .unwrap();

        // 1. Live non-Claude (`codex`) agent process.
        fx.store
            .test_session("codex-live", &crate::session_record::new_artifact_key());
        let codex_attachment = crate::process::attachment::claim_session_attachment(
            &fx.store,
            "codex-live",
            None,
            &fx.store.test_lf_process(),
        )
        .unwrap();
        fx.store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET provider='codex' WHERE id='codex-live'",
                [],
            )
            .unwrap();
        fx.store
            .record_agent_process_identity("codex-live", &codex_attachment, pid, started)
            .unwrap();

        // 2. Post-boot reserved mid-spawn agent with a live `lf` holder (agent_pid IS NULL).
        fx.store
            .test_session("reserved-live", &crate::session_record::new_artifact_key());
        let holder = fx.store.test_lf_process();
        crate::process::attachment::claim_session_attachment(
            &fx.store,
            "reserved-live",
            None,
            &holder,
        )
        .unwrap();
        fx.store
            .conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE agent_sessions SET attached_pid=?1, attached_os_started_at=?2 WHERE id='reserved-live'",
                rusqlite::params![pid, started],
            )
            .unwrap();

        // 3. Dead agent process (mismatched os_started_at).
        fx.store
            .test_session("dead-agent", &crate::session_record::new_artifact_key());
        let dead_attachment = crate::process::attachment::claim_session_attachment(
            &fx.store,
            "dead-agent",
            None,
            &fx.store.test_lf_process(),
        )
        .unwrap();
        fx.store
            .record_agent_process_identity("dead-agent", &dead_attachment, pid, started + 60)
            .unwrap();

        // 4. Orphaned reserved run_step (pid IS NULL) whose parent graph_run already died.
        let dead_run_id = fx.store.test_lf_process();
        let orphan_step_id = fx.store.test_lf_process();
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        {
            let conn = fx.store.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO run_attempts(lf_process_id,graph,compiled,started_at,pid,os_started_at)
                 VALUES(?1,'code','{}',?2,?3,?4)",
                rusqlite::params![dead_run_id.as_str(), now, pid, started + 60],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at)
                 VALUES((SELECT run_id FROM run_attempts WHERE lf_process_id=?1),?1,?2,0,'[]',?3)",
                rusqlite::params![dead_run_id.as_str(), orphan_step_id.as_str(), now],
            )
            .unwrap();
        }

        let holdings = super::local_holdings_with_home(&fx.store, Some(&fx.home)).unwrap();
        assert_eq!(holdings.live_processes, 2, "{holdings:?}");
        assert!(holdings.unknown.is_empty(), "{holdings:?}");
    }
}
