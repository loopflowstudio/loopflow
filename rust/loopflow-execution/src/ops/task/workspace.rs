//! File observation in a retained Task checkout; never prepares or starts work.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::file_store;
use crate::git::scratch::{self, DIRECTORY};
use loopflow_model::durable::{MachineId, TaskId};
use loopflow_storage::sqlite::SqliteStore;

/// A scratch page or the review tour with a metadata stamp
/// derived from modification time and byte length.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskScratchFile {
    pub path: String,
    pub stamp: String,
}

/// A Task's file invalidation on this Machine. `checkout` and `revision` are
/// null until the Task has a checkout here; `revision` moves only on working-tree
/// or Git metadata changes, while `scratch_files` tracks scratch pages and the tour independently.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskFilesRevision {
    pub task_id: TaskId,
    pub machine_id: MachineId,
    #[serde(deserialize_with = "Option::deserialize")]
    pub machine_label: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub checkout: Option<PathBuf>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub revision: Option<String>,
    pub scratch_files: Vec<TaskScratchFile>,
}

/// Follow the requested Workspace, even if its Work has other checkouts.
pub struct TaskFilesWatch {
    workspace: loopflow_model::id::WorkspaceId,
    store: SqliteStore,
    wake: Arc<dyn Fn() + Send + Sync>,
    watching: Option<CheckoutWatch>,
    current: TaskFilesRevision,
}

impl std::fmt::Debug for TaskFilesWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskFilesWatch")
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct CheckoutWatch {
    _watcher: crate::observe::FsWatchGuard,
    pending: Arc<Mutex<PendingPaths>>,
    ignore_failed: bool,
}

#[derive(Debug, Default)]
struct PendingPaths {
    paths: BTreeSet<String>,
    error: Option<notify::Error>,
}

impl TaskFilesWatch {
    pub fn open(
        record: loopflow_storage::sqlite::workspaces::WorkspaceRecord,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let task_id = crate::ops::workspace::file_owner(&record)?.clone();
        let store = file_store()?;
        let machine = crate::store::machines::local_machine(&store)?;
        Ok(Self {
            workspace: record.id,
            store,
            wake: Arc::new(wake),
            watching: None,
            current: TaskFilesRevision {
                task_id,
                machine_id: machine.id,
                machine_label: machine.label,
                checkout: None,
                revision: None,
                scratch_files: Vec::new(),
            },
        })
    }

    /// The current reading. A changed checkout record replaces the watcher.
    pub fn reading(&mut self) -> Result<&TaskFilesRevision> {
        if self.follow_record()? {
            return Ok(&self.current);
        }
        let Some(watching) = &mut self.watching else {
            return Ok(&self.current);
        };
        let batch = std::mem::take(&mut *watching.pending.lock().expect("file watch paths"));
        if let Some(error) = batch.error {
            return Err(error.into());
        }
        let checkout = self.current.checkout.as_deref().expect("watched checkout");
        let changes = classify_changes(checkout, &batch.paths, &mut watching.ignore_failed);
        if changes.tree {
            self.current.revision = Some(uuid::Uuid::new_v4().to_string());
        }
        if changes.scratch {
            match scan_scratch_files(checkout) {
                Ok(files) => self.current.scratch_files = files,
                Err(error) => {
                    tracing::warn!("scratch scan kept prior state: {error}");
                }
            }
        }
        Ok(&self.current)
    }

    fn follow_record(&mut self) -> Result<bool> {
        // The record names a checkout before Git makes it; its CheckoutReady
        // event is the next planning write, which reads it again.
        let checkout = self
            .store
            .live_workspace(&self.workspace)?
            .filter(|record| record.work_id.as_ref() == Some(&self.current.task_id))
            .map(|record| record.path)
            .filter(|worktree| worktree.join(".git").exists());
        if checkout == self.current.checkout {
            return Ok(false);
        }
        self.watching = checkout
            .as_deref()
            .map(|path| self.watch(path))
            .transpose()?;
        self.current.revision = checkout.as_ref().map(|_| uuid::Uuid::new_v4().to_string());
        self.current.scratch_files = checkout
            .as_deref()
            .and_then(|path| scan_scratch_files(path).ok())
            .unwrap_or_default();
        self.current.checkout = checkout;
        Ok(true)
    }

    fn watch(&self, checkout: &Path) -> Result<CheckoutWatch> {
        let pending = Arc::new(Mutex::new(PendingPaths::default()));
        let changes = pending.clone();
        let wake = self.wake.clone();
        let watcher = crate::observe::watch_checkout_paths(checkout, move |event| {
            let mut batch = changes.lock().expect("file watch paths");
            match event {
                Err(error) => batch.error = Some(error),
                Ok(paths) if !batch.paths.contains("") => {
                    batch.paths.extend(paths);
                    if batch.paths.len() > 1024 || batch.paths.contains("") {
                        batch.paths.clear();
                        batch.paths.insert(String::new());
                    }
                }
                Ok(_) => {}
            }
            drop(batch);
            wake();
        })?;
        Ok(CheckoutWatch {
            _watcher: watcher,
            pending,
            ignore_failed: false,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChangeKind {
    tree: bool,
    scratch: bool,
}

/// Separate working-tree / Git changes (which bump `revision`) from scratch
/// changes (which refresh `scratch_files`). Ignored build output bumps neither;
/// an ignored scratch page refreshes `scratch_files` without bumping `revision`.
fn classify_changes(root: &Path, paths: &BTreeSet<String>, ignore_failed: &mut bool) -> ChangeKind {
    if paths.is_empty() {
        return ChangeKind {
            tree: false,
            scratch: false,
        };
    }
    if paths.contains("") {
        return ChangeKind {
            tree: true,
            scratch: true,
        };
    }
    let scratch = paths.iter().any(|path| scratch::overlaps(Path::new(path)));
    if paths
        .iter()
        .any(|p| p == ".git" || p.starts_with(".git/") || p == ".lf/config.yaml")
    {
        return ChangeKind {
            tree: true,
            scratch,
        };
    }
    match crate::git::ignored_paths(root, paths.iter().map(String::as_str)) {
        Ok(ignored) => ChangeKind {
            tree: paths.iter().any(|path| !ignored.contains(path)),
            scratch,
        },
        Err(error) => {
            if !std::mem::replace(ignore_failed, true) {
                tracing::warn!("file observation keeps ignored paths: {error}");
            }
            ChangeKind {
                tree: true,
                scratch: true,
            }
        }
    }
}

fn is_scratch_page(path: &Path) -> bool {
    scratch::is_compiled_page(path)
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn scan_scratch_files(root: &Path) -> std::io::Result<Vec<TaskScratchFile>> {
    let tour = Path::new(DIRECTORY).join("tour.yaml");
    let (paths, _) = scratch::paths(root)?;
    Ok(paths
        .into_iter()
        .filter(|path| Path::new(path) == tour || is_scratch_page(Path::new(path)))
        .filter_map(|path| {
            let metadata = std::fs::symlink_metadata(root.join(&path)).ok()?;
            if !metadata.is_file() {
                return None;
            }
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or((0, 0), |duration| {
                    (duration.as_secs(), duration.subsec_nanos())
                });
            Some(TaskScratchFile {
                path,
                stamp: format!("{}.{}:{}", modified.0, modified.1, metadata.len()),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::{classify_changes, is_scratch_page, scan_scratch_files, ChangeKind};

    #[test]
    fn scratch_pages_include_compiled_html_and_exclude_page_sources() {
        assert!(is_scratch_page(Path::new("scratch/ship-review.html")));
        assert!(is_scratch_page(Path::new("scratch/notes.md")));
        assert!(!is_scratch_page(Path::new("scratch/ship-review.page.html")));
        assert!(!is_scratch_page(Path::new("scratch/EXPLORE.PAGE.HTML")));
    }

    #[test]
    fn ignored_scratch_files_refresh_scratch_state_without_bumping_tree_revision() {
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .status()
                .unwrap()
                .success())
        };
        git(&["init", "-q"]);
        std::fs::write(repo.path().join(".gitignore"), "target/\n").unwrap();
        crate::git::scratch::ensure(repo.path()).unwrap();
        let classify = |paths: &[&str]| {
            let paths: BTreeSet<_> = paths.iter().map(|p| p.to_string()).collect();
            classify_changes(repo.path(), &paths, &mut false)
        };
        assert_eq!(
            classify(&[]),
            ChangeKind {
                tree: false,
                scratch: false
            }
        );
        assert_eq!(
            classify(&["target/out"]),
            ChangeKind {
                tree: false,
                scratch: false
            }
        );
        assert_eq!(
            classify(&[".lf/scratch/.!4312!page.tmp"]),
            ChangeKind {
                tree: false,
                scratch: true
            }
        );
        assert_eq!(
            classify(&[".lf/scratch/page.html"]),
            ChangeKind {
                tree: false,
                scratch: true
            }
        );
        assert_eq!(
            classify(&["target/out", "note.txt"]),
            ChangeKind {
                tree: true,
                scratch: false
            }
        );
        assert_eq!(
            classify(&["target/out", ".git/index"]),
            ChangeKind {
                tree: true,
                scratch: false
            }
        );
        assert_eq!(
            classify(&["target/out", ""]),
            ChangeKind {
                tree: true,
                scratch: true
            }
        );

        std::fs::write(repo.path().join(".lf/scratch/page.html"), "<p>v1</p>").unwrap();
        std::fs::write(repo.path().join(".lf/scratch/notes.tmp"), "ignore").unwrap();
        std::fs::write(repo.path().join(".lf/scratch/tour.yaml"), "first: []\n").unwrap();
        let first = scan_scratch_files(repo.path()).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].path, ".lf/scratch/page.html");
        assert_eq!(first[1].path, ".lf/scratch/tour.yaml");

        std::fs::write(
            repo.path().join(".lf/scratch/page.html"),
            "<p>v2 longer</p>",
        )
        .unwrap();
        let second = scan_scratch_files(repo.path()).unwrap();
        assert_eq!(second.len(), 2);
        assert_ne!(first[0].stamp, second[0].stamp);
    }
}
