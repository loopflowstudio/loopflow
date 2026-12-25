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

struct Scan {
    budget: ScanBudget,
    truncated: bool,
    warnings: Vec<String>,
}

impl Scan {
    fn record<T, E: std::fmt::Display>(&mut self, path: &Path, result: Result<T, E>) -> Option<T> {
        result
            .map_err(|error| self.warnings.push(format!("{}: {error}", path.display())))
            .ok()
    }

    fn sizes(&mut self, root: &Path, seen: &mut HashSet<(u64, u64)>) -> Sizes {
        let mut sizes = Sizes::default();
        let mut pending = vec![root.to_owned()];
        while let Some(path) = pending.pop() {
            if self.truncated || !self.budget.visit() {
                self.truncated = true;
                break;
            }
            let Some(meta) = self.record(&path, path.symlink_metadata()) else {
                continue;
            };
            if meta.nlink() > 1 && !seen.insert((meta.dev(), meta.ino())) {
                continue;
            }
            let bytes = meta.blocks() * 512;
            sizes.allocated += bytes;
            let relative = path.strip_prefix(root).expect("walk stays under root");
            if build_cleanup::ROOTS.iter().any(|p| relative.starts_with(p)) {
                sizes.builds += bytes;
            }
            if meta.is_dir() {
                if let Some(entries) = self.record(&path, fs::read_dir(&path)) {
                    for entry in entries {
                        if pending.len() >= self.budget.remaining {
                            self.truncated = true;
                            break;
                        }
                        if let Some(child) = self.record(&path, entry) {
                            pending.push(child.path());
                        }
                    }
                }
            }
        }
        sizes
    }

    fn repositories(&mut self, database: &Path) -> BTreeSet<PathBuf> {
        let mut repos = BTreeSet::new();
        for path in self
            .record(database, retention::checkout_roots(database))
            .unwrap_or_default()
        {
            // Never let Git walk up from a retired checkout into an unrelated repo.
            if !path.is_absolute() || !path.join(".git").exists() {
                continue;
            }
            if let Some(main) = self.record(&path, worktrees::main_repo_root(&path)) {
                repos.insert(main);
            }
        }
        repos
    }

    fn checkouts(&mut self, database: &Path, apply: bool, report: &mut MachineDiskReport) {
        let repos = self.repositories(database);
        if repos.is_empty() {
            return;
        }
        let Some(current) = self.record(database, std::env::current_dir()) else {
            return;
        };
        let current = crate::repo::working_directory_in(&current).unwrap_or(current);
        let mut seen = HashSet::new();
        for repo in repos {
            let mut sizes = HashMap::new();
            let Some(paths) = self.record(&repo, worktrees::list_porcelain(&repo)) else {
                continue;
            };
            for (path, _) in paths {
                if path.is_dir() {
                    sizes.insert(path.clone(), self.sizes(&path, &mut seen));
                }
            }
            let Some(mut ownership) = self.record(&repo, workspace::worktree_ownership()) else {
                continue;
            };
            // Branch names in the registry span unrelated repositories.
            ownership.finished_branches.clear();
            let result = workspace::prune(&repo, &current, &ownership, false, !apply);
            let mut retained = HashSet::new();
            if let Some(plan) = self.record(&repo, result) {
                let mut add = |path: PathBuf, branch, verdict, outcome| {
                    let size = sizes.remove(&path).unwrap_or_default();
                    report.worktrees.push(Checkout {
                        path,
                        branch,
                        allocated_bytes: size.allocated,
                        build_allocated_bytes: size.builds,
                        verdict,
                        outcome,
                    });
                };
                for kept in plan.retained {
                    if !ownership
                        .running_session_checkouts
                        .keys()
                        .any(|cwd| cwd.starts_with(&kept.path))
                    {
                        retained.insert(kept.path.clone());
                    }
                    add(kept.path, kept.branch, Verdict::Keep(kept.reason), None);
                }
                for failure in &plan.failed {
                    self.warnings.push(format!(
                        "{}: {}",
                        failure.target.path.display(),
                        failure.error
                    ));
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
            let policy = build_cleanup::BuildCleanupPolicy {
                retention: std::time::Duration::from_secs(86400),
                maximum_roots: 8,
                maximum_bytes: 64 * 1024 * 1024 * 1024,
            };
            let builds = build_cleanup::prune_selected_builds(
                &repo,
                &current,
                &build_cleanup::registries(),
                policy,
                !apply,
                |path| retained.contains(path),
            );
            if let Some(builds) = self.record(&repo, builds) {
                for entry in builds.entries {
                    if entry.status == "failed" {
                        self.warnings
                            .push(format!("{}: {}", entry.path.display(), entry.reason));
                    }
                    if entry.status != "retained" {
                        report.builds.push(entry);
                    }
                }
            }
        }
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
    let retention_days = policy.warning.is_none().then(|| {
        if let HistoryRetention::Days(days) = policy.retention {
            days
        } else {
            0
        }
    });
    let mut scan = Scan {
        budget: ScanBudget::new(),
        truncated: false,
        warnings: policy.warning.into_iter().collect(),
    };
    let mut report = MachineDiskReport {
        home: vec![],
        history_policy: DiskPolicy { retention_days },
        expired_history_rows: match policy.retention.cutoff(now) {
            Some(cutoff) if database.exists() => {
                scan.record(&database, retention::expired_rows(&database, cutoff))
            }
            _ => Some(0),
        },
        expired_captures: None,
        worktrees: vec![],
        builds: vec![],
        volume_free_bytes: scan.record(home, super::free_bytes(home)),
        truncated: false,
        warnings: vec![],
        store: None,
    };
    let mut seen = HashSet::new();
    if let Some(entries) = scan.record(home, fs::read_dir(home)) {
        for entry in entries {
            if let Some(entry) = scan.record(home, entry) {
                let name = entry.file_name().to_string_lossy().into_owned();
                let allocated_bytes = scan.sizes(&entry.path(), &mut seen).allocated;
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
        report.store = scan.record(
            &database,
            store::retention::prune(&database, now, policy.retention),
        );
    }
    let files = file_retention::prune_with_budget(
        &database,
        now,
        policy.retention,
        !apply,
        &mut scan.budget,
    );
    if let Some(files) = scan.record(home, files) {
        scan.truncated |= files.truncated;
        scan.warnings.extend(files.warnings);
        report.expired_captures = Some(Captures {
            count: files.captures_removed,
            allocated_bytes: files.capture_allocated_bytes,
        });
        for entry in &mut report.home {
            entry.reclaimable_bytes =
                files
                    .by_entry
                    .get(Path::new(&entry.name))
                    .copied()
                    .or_else(|| {
                        matches!(
                            entry.name.as_str(),
                            "runs"
                                | "machines"
                                | "screens"
                                | "logs"
                                | "context-deliveries"
                                | "workspace-locks"
                                | "loopflow.session-locks"
                                | "human-sessions"
                                | "creation-locks"
                                | "loopflow.admission"
                        )
                        .then_some(0)
                    });
        }
    }
    if database.try_exists()? {
        scan.checkouts(&database, apply, &mut report);
    } else if apply {
        scan.warnings
            .push(format!("no store at {}", database.display()));
    }
    if scan.truncated {
        scan.warnings
            .push("Disk scan reached its limit. Allocated bytes are partial.".into())
    }
    report.truncated = scan.truncated;
    report.warnings = scan.warnings;
    Ok(report)
}
