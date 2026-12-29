use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use loopflow_storage::sqlite::retention::{self, RetentionReport};
use serde::{Deserialize, Serialize};

use crate::git::{
    build_cleanup,
    worktrees::{self, WorktreeKeepReason, WorktreePruneReason},
};
use crate::ops::workspace;
use crate::store::{
    self,
    file_retention::{self, ScanBudget},
    retention::{HistoryPolicy, HistoryRetention},
};

#[derive(Debug, Serialize, Deserialize)]
pub struct MachineDiskReport {
    pub home: Vec<HomeEntry>,
    pub reclaimable_allocated_bytes: u64,
    pub history_policy: DiskPolicy,
    #[serde(deserialize_with = "Option::deserialize")]
    pub expired_history_rows: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub expired_captures: Option<Captures>,
    pub worktrees: Vec<Checkout>,
    pub builds: Vec<build_cleanup::BuildCleanupEntry>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub volume_free_bytes: Option<u64>,
    pub truncated: bool,
    pub warnings: Vec<String>,
    pub failures: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub store: Option<RetentionReport>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DiskPolicy {
    #[serde(deserialize_with = "Option::deserialize")]
    pub retention_days: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Captures {
    pub count: usize,
    pub allocated_bytes: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HomeEntry {
    pub name: String,
    pub allocated_bytes: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub reclaimable_bytes: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Checkout {
    pub path: PathBuf,
    #[serde(deserialize_with = "Option::deserialize")]
    pub branch: Option<String>,
    pub allocated_bytes: u64,
    pub build_allocated_bytes: u64,
    #[serde(flatten)]
    pub verdict: Verdict,
    #[serde(deserialize_with = "Option::deserialize")]
    pub outcome: Option<Outcome>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
#[non_exhaustive]
pub enum Verdict {
    Keep(WorktreeKeepReason),
    Prune(WorktreePruneReason),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Outcome {
    Removed,
    Failed,
}

#[derive(Default)]
struct Sizes {
    allocated: u64,
    builds: u64,
}

pub(super) struct Scan {
    budget: ScanBudget,
    seen: HashSet<(u64, u64)>,
    pub(super) truncated: bool,
    pub(super) warnings: Vec<String>,
    failures: Vec<String>,
}

impl Scan {
    pub(super) fn visit(&mut self) -> bool {
        self.truncated = self.truncated || !self.budget.visit();
        !self.truncated
    }

    pub(super) fn allocated_bytes(&mut self, meta: &fs::Metadata) -> Option<u64> {
        if meta.nlink() > 1 && !self.seen.insert((meta.dev(), meta.ino())) {
            return None;
        }
        Some(meta.blocks().saturating_mul(512))
    }

    pub(super) fn note<T, E: std::fmt::Display>(
        &mut self,
        path: &Path,
        result: Result<T, E>,
    ) -> Option<T> {
        result
            .map_err(|error| self.warnings.push(format!("{}: {error}", path.display())))
            .ok()
    }

    fn fail(&mut self, apply: bool, message: String) {
        if apply {
            self.failures.push(message);
        } else {
            self.warnings.push(message);
        }
    }

    fn step<T, E: std::fmt::Display>(
        &mut self,
        apply: bool,
        path: &Path,
        result: Result<T, E>,
    ) -> Option<T> {
        result
            .map_err(|error| self.fail(apply, format!("{}: {error}", path.display())))
            .ok()
    }

    pub(super) fn allocated(&mut self, root: &Path) -> u64 {
        self.sizes(root, &[]).allocated
    }

    fn sizes(&mut self, root: &Path, build_roots: &[PathBuf]) -> Sizes {
        let mut sizes = Sizes::default();
        let mut pending = vec![root.to_owned()];
        while let Some(path) = pending.pop() {
            if !self.visit() {
                break;
            }
            let Some(meta) = self.note(&path, path.symlink_metadata()) else {
                continue;
            };
            let Some(bytes) = self.allocated_bytes(&meta) else {
                continue;
            };
            sizes.allocated += bytes;
            let relative = path.strip_prefix(root).expect("walk stays under root");
            if build_roots.iter().any(|p| relative.starts_with(p)) {
                sizes.builds += bytes;
            }
            if meta.is_dir() {
                if let Some(entries) = self.note(&path, fs::read_dir(&path)) {
                    for entry in entries {
                        if pending.len() >= self.budget.remaining || self.budget.expired() {
                            self.truncated = true;
                            break;
                        }
                        if let Some(child) = self.note(&path, entry) {
                            pending.push(child.path());
                        }
                    }
                }
            }
        }
        sizes
    }

    fn repositories(&mut self, database: &Path, apply: bool) -> BTreeSet<PathBuf> {
        let mut repos = BTreeSet::new();
        for path in self
            .step(apply, database, retention::checkout_roots(database))
            .unwrap_or_default()
        {
            // Never let Git walk up from a retired checkout into an unrelated repo.
            if !path.is_absolute() || !path.join(".git").exists() {
                continue;
            }
            if let Some(main) = self.step(apply, &path, worktrees::main_repo_root(&path)) {
                repos.insert(main);
            }
        }
        repos
    }

    fn checkouts(
        &mut self,
        database: &Path,
        apply: bool,
        mut report: Option<&mut MachineDiskReport>,
    ) {
        let repos = self.repositories(database, apply);
        if repos.is_empty() {
            return;
        }
        let current = if report.is_some() {
            let Some(path) = self.step(apply, database, std::env::current_dir()) else {
                return;
            };
            Some(crate::repo::working_directory_in(&path).unwrap_or(path))
        } else {
            None
        };
        // A checkout under Home contributes to both breakdowns.
        self.seen.clear();
        let mut ownership = None;
        let registries = build_cleanup::registries();
        for repo in repos {
            // The server protects the primary checkout and skips the doctor's size walk.
            let mut sizes = HashMap::new();
            if current.is_some() {
                let Some(paths) = self.step(apply, &repo, worktrees::list_porcelain(&repo)) else {
                    continue;
                };
                for (path, _) in paths {
                    if path.is_dir() {
                        let mut roots = if path.join(".git").exists() {
                            self.note(&path, build_cleanup::cargo_targets(&path))
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        };
                        roots.extend(build_cleanup::NON_CARGO_ROOTS.map(PathBuf::from));
                        sizes.insert(path.clone(), self.sizes(&path, &roots));
                    }
                }
            }
            let current = current.as_deref().unwrap_or(&repo);
            // Only previews can reuse ownership. A Session may start during a long prune.
            if apply || ownership.is_none() {
                ownership = self.step(apply, database, workspace::worktree_ownership());
            }
            let Some(ownership) = ownership.as_mut() else {
                continue;
            };
            // Branch names in the registry span unrelated repositories.
            ownership.finished_branches.clear();
            let result = workspace::prune(&repo, current, ownership, false, !apply);
            let Some(plan) = self.step(apply, &repo, result) else {
                continue;
            };
            for failure in &plan.failed {
                self.fail(
                    apply,
                    format!("{}: {}", failure.target.path.display(), failure.error),
                );
            }
            let retained: HashSet<_> = plan
                .retained
                .iter()
                .filter(|kept| ownership.running_session(&kept.path).is_none())
                .map(|kept| kept.path.clone())
                .collect();
            if let Some(report) = report.as_deref_mut() {
                report.record_worktrees(plan, sizes, apply);
            } else {
                for target in plan.removed {
                    tracing::info!(path = %target.path.display(), reason = ?target.reason, "pruned worktree");
                }
            }
            if retained.is_empty() {
                continue;
            }
            let builds = build_cleanup::prune_selected_builds(
                &repo,
                current,
                &registries,
                build_cleanup::BuildCleanupPolicy::default(),
                !apply,
                |path| retained.contains(path),
            );
            if let Some(builds) = self.step(apply, &repo, builds) {
                for entry in builds.entries {
                    if entry.status == "failed" {
                        self.fail(apply, format!("{}: {}", entry.path.display(), entry.reason));
                    }
                    if entry.status != "retained" {
                        if let Some(report) = report.as_deref_mut() {
                            report.builds.push(entry);
                        } else if entry.status == "removed" {
                            tracing::info!(path = %entry.path.display(), "pruned build output");
                        }
                    }
                }
            }
        }
    }

    pub(super) fn new(budget: ScanBudget) -> Self {
        Self {
            budget,
            seen: HashSet::new(),
            truncated: false,
            warnings: vec![],
            failures: vec![],
        }
    }
}

impl MachineDiskReport {
    fn record_worktrees(
        &mut self,
        plan: worktrees::WorktreePruneReport,
        mut sizes: HashMap<PathBuf, Sizes>,
        apply: bool,
    ) {
        let mut add = |path: PathBuf, branch, verdict, outcome| {
            let size = sizes.remove(&path).unwrap_or_default();
            self.worktrees.push(Checkout {
                path,
                branch,
                allocated_bytes: size.allocated,
                build_allocated_bytes: size.builds,
                verdict,
                outcome,
            });
        };
        for kept in plan.retained {
            add(kept.path, kept.branch, Verdict::Keep(kept.reason), None);
        }
        for target in plan.candidates {
            let outcome = apply.then(|| {
                if plan.removed.iter().any(|t| t.path == target.path) {
                    Outcome::Removed
                } else {
                    Outcome::Failed
                }
            });
            add(
                target.path,
                target.branch,
                Verdict::Prune(target.reason),
                outcome,
            );
        }
    }
}

/// Apply the doctor's checkout rules without walking trees to measure disk usage.
pub fn prune_checkouts(database: &Path) {
    let mut scan = Scan::new(ScanBudget::new());
    scan.checkouts(database, true, None);
    for warning in scan.warnings.into_iter().chain(scan.failures) {
        tracing::warn!("{warning}");
    }
}

pub fn machine_disk(apply: bool) -> anyhow::Result<MachineDiskReport> {
    if apply {
        inspect(true)
    } else {
        loopflow_storage::sqlite::with_disk_preview(|| inspect(false))
    }
}

fn inspect(apply: bool) -> anyhow::Result<MachineDiskReport> {
    let database = store::database_path_from_env()?;
    let home = database.parent().expect("database has a parent");
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let policy = HistoryPolicy::from_home(home);
    let retention_days = policy.warning.is_none().then_some(
        if let HistoryRetention::Days(days) = policy.retention {
            days
        } else {
            0
        },
    );
    let mut scan = Scan::new(ScanBudget::new());
    if let Some(warning) = policy.warning {
        scan.fail(apply, warning);
    }
    let mut report = MachineDiskReport {
        home: vec![],
        reclaimable_allocated_bytes: 0,
        history_policy: DiskPolicy { retention_days },
        expired_history_rows: match policy.retention.cutoff(now) {
            Some(cutoff) if database.exists() => {
                scan.note(&database, retention::expired_rows(&database, cutoff))
            }
            _ => Some(0),
        },
        expired_captures: None,
        worktrees: vec![],
        builds: vec![],
        volume_free_bytes: scan.note(home, super::free_bytes(home)),
        truncated: false,
        warnings: vec![],
        failures: vec![],
        store: None,
    };
    if let Some(entries) = scan.note(home, fs::read_dir(home)) {
        for entry in entries {
            if let Some(entry) = scan.note(home, entry) {
                let name = entry.file_name().to_string_lossy().into_owned();
                let allocated_bytes = scan.allocated(&entry.path());
                report.home.push(HomeEntry {
                    name,
                    allocated_bytes,
                    reclaimable_bytes: None,
                });
            }
        }
    }
    report
        .home
        .sort_by_key(|e| std::cmp::Reverse(e.allocated_bytes));
    if apply && database.try_exists()? {
        report.store = scan.step(
            apply,
            &database,
            store::retention::prune(&database, now, policy.retention),
        );
    }
    let mut file_reclaimable = 0u64;
    let files = file_retention::prune_with_budget(
        &database,
        now,
        policy.retention,
        !apply,
        &mut scan.budget,
    );
    if let Some(files) = scan.step(apply, home, files) {
        scan.truncated |= files.truncated;
        for warning in files.warnings {
            scan.fail(apply, warning);
        }
        file_reclaimable = files.by_entry.values().sum();
        report.expired_captures = Some(Captures {
            count: files.captures_removed,
            allocated_bytes: files.capture_allocated_bytes,
        });
        for entry in &mut report.home {
            entry.reclaimable_bytes = files.by_entry.get(Path::new(&entry.name)).copied();
        }
    }
    if database.try_exists()? {
        scan.checkouts(&database, apply, Some(&mut report));
    } else if apply {
        scan.failures
            .push(format!("no store at {}", database.display()));
    }
    let canonical_home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let home_entry = |path: &Path| {
        path.strip_prefix(&canonical_home)
            .or_else(|_| path.strip_prefix(home))
            .ok()
            .and_then(|rel| rel.iter().next())
            .and_then(|name| name.to_str())
            .map(str::to_owned)
    };
    let mut worktree_reclaimable = 0u64;
    for tree in &report.worktrees {
        let reclaimable = if apply {
            matches!(tree.outcome, Some(Outcome::Removed))
        } else {
            matches!(tree.verdict, Verdict::Prune(_))
        };
        let bytes = if reclaimable { tree.allocated_bytes } else { 0 };
        if let Some(name) = home_entry(&tree.path) {
            if let Some(entry) = report.home.iter_mut().find(|e| e.name == name) {
                *entry.reclaimable_bytes.get_or_insert(0) += bytes;
            }
        }
        worktree_reclaimable += bytes;
    }
    let mut build_reclaimable = 0u64;
    for build in &report.builds {
        let reclaimable =
            (apply && build.status == "removed") || (!apply && build.status == "candidate");
        let bytes = if reclaimable {
            build.allocated_bytes.unwrap_or(0)
        } else {
            0
        };
        if let Some(name) = home_entry(&build.path) {
            if let Some(entry) = report.home.iter_mut().find(|e| e.name == name) {
                *entry.reclaimable_bytes.get_or_insert(0) += bytes;
            }
        }
        build_reclaimable += bytes;
    }
    report.reclaimable_allocated_bytes =
        file_reclaimable + worktree_reclaimable + build_reclaimable;
    if scan.truncated {
        scan.warnings
            .push("Disk scan reached its limit. Allocated bytes are partial.".into())
    }
    report.truncated = scan.truncated;
    report.warnings = scan.warnings;
    report.failures = scan.failures;
    Ok(report)
}
