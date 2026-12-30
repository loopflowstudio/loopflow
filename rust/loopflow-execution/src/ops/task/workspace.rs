//! File observation in a retained Task checkout; never prepares or starts work.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::file_store;
use crate::git::scratch;
use crate::observe::Cache;
use loopflow_model::durable::MachineId;
use loopflow_model::id::WorkId;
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
    pub task_id: WorkId,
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
    observations: Arc<Cache>,
    wake: Arc<dyn Fn() + Send + Sync>,
    checkout: Checkout,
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
pub enum TaskFilesReading<'a> {
    Current(&'a TaskFilesRevision),
    Missing(&'a TaskFilesRevision, PathBuf),
    Installing,
}

enum Checkout {
    Ended,
    Missing(PathBuf),
    Watching(CheckoutWatch),
    Refused { path: PathBuf, reason: String },
}

#[derive(Debug, PartialEq, Eq)]
struct CheckoutIdentity {
    path: PathBuf,
    root: (u64, u64),
    git: (u64, u64),
}

impl CheckoutIdentity {
    fn read(path: &Path) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let inode = |path: &Path| std::fs::metadata(path).map(|meta| (meta.dev(), meta.ino()));
        Ok(Self {
            path: path.to_owned(),
            root: inode(path)?,
            git: inode(&path.join(".git"))?,
        })
    }
}

#[derive(Debug)]
struct CheckoutWatch {
    identity: CheckoutIdentity,
    watcher: crate::observe::FsWatchGuard,
    pending: Arc<Mutex<PendingPaths>>,
    ignore_failed: bool,
}

#[derive(Debug, Default)]
struct PendingPaths {
    paths: BTreeSet<String>,
    error: Option<String>,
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
            observations: Cache::shared(),
            wake: Arc::new(wake),
            checkout: Checkout::Ended,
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

    /// Only the retry timer or a different record can start another attempt.
    pub fn retry(&mut self) {
        if matches!(self.checkout, Checkout::Refused { .. }) {
            self.checkout = Checkout::Ended;
        }
    }

    pub fn reading(&mut self) -> Result<TaskFilesReading<'_>> {
        self.follow_record()?;
        let watching = match &mut self.checkout {
            Checkout::Ended => return Ok(TaskFilesReading::Current(&self.current)),
            Checkout::Missing(path) => {
                return Ok(TaskFilesReading::Missing(&self.current, path.clone()))
            }
            Checkout::Refused { reason, .. } => anyhow::bail!(reason.clone()),
            Checkout::Watching(watch) => watch,
        };
        let batch = std::mem::take(&mut *watching.pending.lock().expect("file watch paths"));
        if let Some(reason) = batch.error {
            self.checkout = Checkout::Refused {
                path: watching.identity.path.clone(),
                reason: reason.clone(),
            };
            self.clear();
            anyhow::bail!(reason);
        }
        // The first successful callback is the install rescan, even if
        // subsequent changes have already coalesced into the same batch.
        if batch.paths.is_empty() && self.current.checkout.is_none() {
            return Ok(TaskFilesReading::Installing);
        }
        if self.current.checkout.is_none() {
            self.current.checkout = Some(watching.identity.path.clone());
        }
        let checkout = &watching.identity.path;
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
        Ok(TaskFilesReading::Current(&self.current))
    }

    fn clear(&mut self) {
        self.current.checkout = None;
        self.current.revision = None;
        self.current.scratch_files.clear();
    }

    fn follow_record(&mut self) -> Result<()> {
        let record = self
            .store
            .live_workspace(&self.workspace)?
            .filter(|record| record.work_id.as_ref() == Some(&self.current.task_id));
        let Some(record) = record else {
            self.checkout = Checkout::Ended;
            self.clear();
            return Ok(());
        };
        if matches!(&self.checkout, Checkout::Refused { path, .. } if path == &record.path) {
            return Ok(());
        }
        let identity = CheckoutIdentity::read(&record.path);
        if let Checkout::Watching(old) = &self.checkout {
            if identity.as_ref().ok() == Some(&old.identity) {
                return Ok(());
            }
            if old.identity.path == record.path {
                old.watcher.invalidate();
            }
        }
        self.clear();
        self.checkout = match identity {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Checkout::Missing(record.path)
            }
            Err(error) => Checkout::Refused {
                path: record.path,
                reason: error.to_string(),
            },
            Ok(identity) => match self.watch(identity) {
                Ok(watch) => Checkout::Watching(watch),
                Err(error) => Checkout::Refused {
                    path: record.path,
                    reason: error.to_string(),
                },
            },
        };
        Ok(())
    }

    fn watch(&self, identity: CheckoutIdentity) -> Result<CheckoutWatch> {
        let checkout = &identity.path;
        let pending = Arc::new(Mutex::new(PendingPaths::default()));
        let changes = pending.clone();
        let wake = self.wake.clone();
        let watcher = self
            .observations
            .watch_checkout_paths(checkout, move |event| {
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
            identity,
            watcher,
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

fn scan_scratch_files(root: &Path) -> std::io::Result<Vec<TaskScratchFile>> {
    let tour = Path::new(scratch::DIRECTORY).join("tour.yaml");
    let (paths, _) = scratch::paths(root)?;
    Ok(paths
        .into_iter()
        .filter(|path| {
            let path = Path::new(path);
            path == tour
                || scratch::is_compiled_page(path)
                || path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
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
    use std::collections::{BTreeSet, HashSet};
    use std::fs;
    use std::path::Path;
    use std::sync::{mpsc, Arc};

    use loopflow_test_support::TestRepo;

    use super::{
        classify_changes, scan_scratch_files, Cache, ChangeKind, Checkout, MachineId,
        TaskFilesReading, TaskFilesRevision, TaskFilesWatch,
    };
    use crate::read_stream::ReadingClock;

    #[test]
    fn ignored_writes_from_reads_never_advance_revision() {
        let home = tempfile::tempdir().unwrap();
        let repo = TestRepo::new_in(home.path());
        repo.create_file(".gitignore", "target/\n");
        repo.create_file("tracked.txt", "one\n");
        repo.stage_all();
        repo.commit("Track a file and ignore build output");
        let linked = repo.create_named_worktree("files");

        check_file_events(repo.path());
        check_file_events(&linked);
    }

    fn check_file_events(checkout: &Path) {
        crate::git::exclude(checkout, ".lf/journal/").unwrap();
        crate::git::scratch::ensure(checkout).unwrap();
        let (_home, store, mut task, pr) = loopflow_storage::test_fixture::task();
        task.worktree = Some(checkout.to_owned());
        store.seed_task(&task, &pr, None).unwrap();
        let workspace = store.workspace_at(checkout).unwrap().unwrap().id;
        let (observations, backend) = Cache::with_fake_watcher();
        let (wake, wakes) = mpsc::channel();
        let mut watch = TaskFilesWatch {
            workspace,
            store,
            observations,
            wake: Arc::new(move || wake.send(()).unwrap()),
            checkout: Checkout::Ended,
            current: TaskFilesRevision {
                task_id: task.id,
                machine_id: MachineId::new(),
                machine_label: None,
                checkout: None,
                revision: None,
                scratch_files: Vec::new(),
            },
        };

        // The install verdict arrives on the watcher thread; the first reading
        // may or may not see it, so only the settled state is asserted.
        watch.reading().unwrap();
        let root = checkout.canonicalize().unwrap();
        let git = crate::git::absolute_git_dir(checkout)
            .unwrap()
            .canonicalize()
            .unwrap();
        let mut roots = HashSet::from([root.clone()]);
        if root.join(".git").is_file() {
            roots.insert(git.clone());
        }
        assert_eq!(backend.added_roots(), roots);

        // The install rescan and each subsequent change wake the subscription once.
        let mut read = || {
            assert_eq!(wakes.try_iter().count(), 1);
            let TaskFilesReading::Current(reading) = watch.reading().unwrap() else {
                panic!("expected installed watch")
            };
            assert_eq!(reading.checkout.as_deref(), Some(checkout));
            let body = serde_json::to_value(reading).unwrap();
            let identity = ReadingClock::Default.identity(None, Some(&body)).unwrap();
            (reading.clone(), identity)
        };
        let (baseline, initial_identity) = read();
        assert!(baseline.revision.is_some());
        assert!(baseline.scratch_files.is_empty());

        let write = |path: &str, content: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            path
        };
        #[cfg(not(target_os = "macos"))]
        {
            backend.push_read(root.join("tracked.txt"));
            assert!(wakes.try_recv().is_err());
        }

        let mut changed = |paths| {
            backend.push_changes(paths);
            read()
        };
        let (ignored, identity) = changed(vec![
            root.join(".lf/journal"),
            root.join(".lf/journal/traces"),
            root.join(".lf/journal/traces/first"),
            write(".lf/journal/traces/first/events.jsonl", "{}\n"),
            root.join("target"),
            write("target/first", "build"),
        ]);
        assert_eq!(ignored, baseline);
        assert_eq!(identity, initial_identity);

        let (scratch, scratch_identity) = changed(vec![write(".lf/scratch/plan.md", "# Plan")]);
        assert_eq!(scratch.revision, baseline.revision);
        assert_eq!(scratch.scratch_files.len(), 1);
        assert_eq!(scratch.scratch_files[0].path, ".lf/scratch/plan.md");
        assert_ne!(scratch_identity, initial_identity);

        let (edited, edited_identity) = changed(vec![write("tracked.txt", "two\n")]);
        assert_ne!(edited.revision, scratch.revision);
        assert_ne!(edited_identity, scratch_identity);

        // A later batch from the resulting read must not trigger another client refresh.
        let (later, identity) = changed(vec![
            write(".lf/journal/traces/second/events.jsonl", "{}\n"),
            write("target/second", "build"),
        ]);
        assert_eq!(later, edited);
        assert_eq!(identity, edited_identity);

        let (mixed, _) = changed(vec![
            write("target/third", "build"),
            write("tracked.txt", "three\n"),
        ]);
        assert_ne!(mixed.revision, edited.revision);

        let (metadata, _) = changed(vec![git.join("HEAD")]);
        assert_ne!(metadata.revision, mixed.revision);

        // A second listener keeps the native root in demand across replacement.
        let _listener = watch
            .observations
            .watch_checkout_paths(checkout, |_| {})
            .unwrap();
        let away = checkout.with_extension("away");
        fs::rename(checkout, &away).unwrap();
        fs::create_dir(checkout).unwrap();
        fs::rename(away.join(".git"), checkout.join(".git")).unwrap();
        watch.reading().unwrap();
        assert!(backend.added_roots().contains(&root));
        let TaskFilesReading::Current(replaced) = watch.reading().unwrap() else {
            panic!("expected a new watch");
        };
        assert_ne!(replaced.revision, metadata.revision);
        fs::rename(checkout.join(".git"), away.join(".git")).unwrap();
        fs::remove_dir(checkout).unwrap();
        fs::rename(away, checkout).unwrap();
    }

    #[test]
    fn ignored_scratch_files_refresh_scratch_state_without_bumping_tree_revision() {
        let repo = tempfile::tempdir().unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo.path())
            .status()
            .unwrap()
            .success());
        fs::write(repo.path().join(".gitignore"), "target/\n").unwrap();
        let scratch_dir = crate::git::scratch::ensure(repo.path()).unwrap();
        for (paths, tree, scratch) in [
            (&[][..], false, false),
            (&["target/out"], false, false),
            (&[".lf/scratch/.!4312!page.tmp"], false, true),
            (&[".lf/scratch/page.html"], false, true),
            (&["target/out", "note.txt"], true, false),
            (&["target/out", ".git/index"], true, false),
            (&["target/out", ""], true, true),
        ] {
            let paths: BTreeSet<_> = paths.iter().map(|p| p.to_string()).collect();
            assert_eq!(
                classify_changes(repo.path(), &paths, &mut false),
                ChangeKind { tree, scratch },
                "{paths:?}"
            );
        }

        for name in [
            "page.html",
            "notes.tmp",
            "plan.md",
            "tour.yaml",
            "source.PAGE.HTML",
        ] {
            fs::write(scratch_dir.join(name), "").unwrap();
        }
        let first = scan_scratch_files(repo.path()).unwrap();
        assert_eq!(
            first
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            [
                ".lf/scratch/page.html",
                ".lf/scratch/plan.md",
                ".lf/scratch/tour.yaml"
            ]
        );

        fs::write(scratch_dir.join("page.html"), "<p>v2</p>").unwrap();
        let second = scan_scratch_files(repo.path()).unwrap();
        assert_eq!(second.len(), first.len());
        assert_ne!(first[0].stamp, second[0].stamp);
    }
}
