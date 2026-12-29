use std::collections::HashSet;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use loopflow_harness::{transcript, HarnessKind};
use loopflow_test_support::TestRepo;
use notify::{event::CreateKind, Event, EventHandler, EventKind, PathsMut, RecursiveMode, Watcher};

use super::{Cache, FsWatchGuard, FsWatcher, Sink, Watch, WatchPaths, FS_EVENT_QUEUE_CAPACITY};
#[cfg(target_os = "macos")]
use crate::observe::{
    derived, git, read_to_string, thread_spawns, Dependencies, Derived, SharedSlot,
};

use crate::observe::{transcript_turn, PROCESS_CACHE, TURN_HINTED};

const WAIT: Duration = Duration::from_secs(8);

#[derive(Debug, Default)]
struct Batch {
    added: HashSet<PathBuf>,
    removed: HashSet<PathBuf>,
}

struct Backend {
    applying: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
    committed: mpsc::Sender<Batch>,
}

impl Watcher for Backend {
    fn new<F: EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
        unreachable!("constructed with its test channels")
    }

    fn watch(&mut self, _: &Path, _: RecursiveMode) -> notify::Result<()> {
        panic!("watch changes must be batched")
    }

    fn unwatch(&mut self, _: &Path) -> notify::Result<()> {
        panic!("watch changes must be batched")
    }

    fn paths_mut(&mut self) -> Box<dyn PathsMut + '_> {
        if self.applying.send(()).is_ok() {
            let _ = self.resume.recv_timeout(WAIT);
        }
        Box::new(BackendBatch {
            backend: self,
            batch: Batch::default(),
        })
    }

    fn kind() -> notify::WatcherKind {
        notify::WatcherKind::Fsevent
    }
}

struct BackendBatch<'a> {
    backend: &'a Backend,
    batch: Batch,
}

impl PathsMut for BackendBatch<'_> {
    fn add(&mut self, path: &Path, _: RecursiveMode) -> notify::Result<()> {
        if !path.is_dir() {
            return Err(notify::Error::path_not_found().add_path(path.to_owned()));
        }
        self.batch.added.insert(path.to_owned());
        Ok(())
    }

    fn remove(&mut self, path: &Path) -> notify::Result<()> {
        self.batch.removed.insert(path.to_owned());
        Ok(())
    }

    fn commit(self: Box<Self>) -> notify::Result<()> {
        let _ = self.backend.committed.send(self.batch);
        Ok(())
    }
}

struct BackendControl {
    applying: mpsc::Receiver<()>,
    resume: mpsc::Sender<()>,
    committed: mpsc::Receiver<Batch>,
}

impl BackendControl {
    fn finish_batch(&self) -> Batch {
        self.resume.send(()).unwrap();
        self.committed.recv_timeout(WAIT).unwrap()
    }
}

fn fake_cache() -> (Arc<Cache>, BackendControl) {
    let cache = Arc::new(Cache::new(true));
    let (applying, started) = mpsc::channel();
    let (resume, proceed) = mpsc::channel();
    let (committed, finished) = mpsc::channel();
    let watcher = FsWatcher::start(Arc::downgrade(&cache), move |_| {
        Ok(Backend {
            applying,
            resume: proceed,
            committed,
        })
    })
    .unwrap();
    cache.fs_watcher.set(Some(watcher)).unwrap();
    (
        cache,
        BackendControl {
            applying: started,
            resume,
            committed: finished,
        },
    )
}

#[derive(Debug)]
pub(crate) struct FakeFsWatch {
    queue: Arc<super::FsEventQueue>,
    committed: mpsc::Receiver<Batch>,
}

impl Cache {
    pub(crate) fn with_fake_watcher() -> (Arc<Self>, FakeFsWatch) {
        // Dropping the pause controls lets every backend commit proceed immediately.
        let (cache, BackendControl { committed, .. }) = fake_cache();
        let queue = cache.fs_watcher().unwrap().queue.clone();
        (cache, FakeFsWatch { queue, committed })
    }
}

impl FakeFsWatch {
    // Wait for the worker, independently of whether any listener was notified.
    fn flush(&self) {
        let (processed, done) = mpsc::channel();
        let mut state = self.queue.state.lock().unwrap();
        state.processed = Some(processed);
        self.queue.ready.notify_one();
        drop(state);
        done.recv().unwrap();
    }

    pub(crate) fn installed(&self) -> HashSet<PathBuf> {
        self.flush();
        self.committed.try_recv().unwrap().added
    }

    pub(crate) fn push_batch(&self, events: impl IntoIterator<Item = Event>) {
        self.queue.push_batch(events.into_iter().map(Ok));
        self.flush();
    }
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "watch or refresh did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(target_os = "macos")]
fn status(checkout: &Path) -> Vec<u8> {
    git(checkout, &["status", "--porcelain"]).unwrap().stdout
}

#[cfg(target_os = "macos")]
fn hold_git(cache: &Arc<Cache>, checkout: &Path) -> (SharedSlot, Dependencies) {
    let (first, held) = cache.capture(|| status(checkout));
    assert!(first.is_empty());
    let slot = cache
        .held_slots(|fact| fact.checkout_root() == Some(checkout))
        .pop()
        .unwrap();
    (slot, held)
}

#[cfg(target_os = "macos")]
fn settle_checkout(cache: &Cache, checkout: &Path, slot: &SharedSlot, checked_before: SystemTime) {
    wait_for(|| {
        cache.refresh_due_at(SystemTime::now());
        let checked = slot.entry.lock().unwrap().checked;
        cache.is_checkout_watched(checkout) && checked > checked_before
    });
}

fn paths_watch(
    cache: &Arc<Cache>,
    paths: WatchPaths,
    changed: impl Fn(notify::Result<Vec<String>>) + Send + Sync + 'static,
) -> FsWatchGuard {
    cache
        .fs_watcher()
        .unwrap()
        .register([Watch::new(paths, Sink::Paths(Arc::new(changed)))])
}

fn create(path: PathBuf) -> notify::Result<Event> {
    Ok(Event::new(EventKind::Create(CreateKind::File)).add_path(path))
}

#[cfg(target_os = "macos")]
#[test]
fn blocked_backend_leaves_checkout_watches_and_unrelated_reads_responsive() {
    let a = TestRepo::new();
    let b = TestRepo::new();
    let c = TestRepo::new();
    let (cache, control) = fake_cache();
    let (slot, _keep_a) = hold_git(&cache, a.path());
    control.applying.recv_timeout(WAIT).unwrap();
    let checked = slot.entry.lock().unwrap().checked;
    assert!(!cache.is_checkout_watched(a.path()));
    assert_eq!(
        cache.refresh_due_at(checked + Duration::from_secs(1)),
        Some(Duration::from_secs(2))
    );

    let a_entry = slot.entry.lock().unwrap();
    let (done, progressed) = mpsc::channel();
    let worker = {
        let cache = cache.clone();
        let a = a.path().to_owned();
        let b = b.path().to_owned();
        let c = c.path().to_owned();
        std::thread::spawn(move || {
            // A duplicate Hold only changes the reference count. B comes and goes
            // while C remains wanted, all before the backend returns from A.
            let watcher = cache.fs_watcher().unwrap();
            let duplicate = watcher.acquire_checkouts(HashSet::from([a.clone()]));
            let held_c = hold_git(&cache, &c);
            let transient = watcher.acquire_checkouts(HashSet::from([b]));
            drop(transient);
            drop(duplicate);
            assert!(!cache.is_checkout_watched(&a));
            assert!(!cache.is_checkout_watched(&c));
            let value = cache.read_once(|| {
                derived(Derived::GitRemote { repo: c.clone() }, || {
                    read_to_string(&c.join(".git/HEAD")).unwrap()
                })
            });
            done.send((held_c, value)).unwrap();
        })
    };
    let progress = progressed.recv_timeout(Duration::from_secs(4));
    drop(a_entry);
    assert_eq!(
        control.finish_batch().added,
        HashSet::from([a.path().canonicalize().unwrap()])
    );
    worker.join().unwrap();
    let ((slot_c, keep_c), observed) =
        progress.expect("watch operations and reads must not await the OS");
    assert!(observed.starts_with("ref: "));
    control.applying.recv_timeout(WAIT).unwrap();
    settle_checkout(&cache, a.path(), &slot, checked);
    let checked_a = slot.entry.lock().unwrap().checked;
    let checked_c = slot_c.entry.lock().unwrap().checked;
    let before = thread_spawns();
    assert_eq!(
        control.finish_batch().added,
        HashSet::from([c.path().canonicalize().unwrap()])
    );
    settle_checkout(&cache, a.path(), &slot, checked_a);
    settle_checkout(&cache, c.path(), &slot_c, checked_c);
    let after = slot.entry.lock().unwrap().checked;
    cache.refresh_due_at(after + Duration::from_secs(4));
    assert_eq!(slot.entry.lock().unwrap().checked, after);
    assert_eq!(thread_spawns() - before, 2, "one refresh per checkout");

    drop(keep_c);
    assert_eq!(
        control.finish_batch().removed,
        HashSet::from([c.path().canonicalize().unwrap()])
    );
}

#[test]
fn an_unpreparable_checkout_is_refused_before_registration() {
    const CHECKOUT: &str = "LOOPFLOW_TEST_WATCH_CHECKOUT";
    if let Some(checkout) = std::env::var_os(CHECKOUT) {
        let error = Cache::shared()
            .watch_checkout_paths(Path::new(&checkout), |_| {})
            .expect_err("the missing checkout must fail before a watch is registered");
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        assert!(PROCESS_CACHE.fs_watcher.get().is_none());
        return;
    }

    // Keep the Git stand-in out of the PATH of other tests.
    let directory = tempfile::tempdir().unwrap();
    let checkout = directory.path().join("checkout");
    std::fs::create_dir_all(checkout.join(".git")).unwrap();
    let executable = directory.path().join("git");
    std::fs::write(
        &executable,
        r#"#!/bin/sh
[ "$1" = rev-parse ] && [ "$2" = --absolute-git-dir ] || exit 2
checkout="$(pwd -P)"
printf '%s/.git\n' "$checkout"
/bin/mv "$checkout" "$checkout.removed"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "observe::fs::tests::an_unpreparable_checkout_is_refused_before_registration",
        ])
        .env(CHECKOUT, &checkout)
        .env("PATH", format!("{}:{path}", directory.path().display()))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(directory.path().join("checkout.removed").is_dir());
}

#[test]
fn a_burst_commits_once_and_keeps_working_when_one_root_fails() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (cache, control) = fake_cache();
    let (first, first_event) = mpsc::channel();
    let _a = paths_watch(&cache, WatchPaths::root(a.path()).unwrap(), move |event| {
        let _ = first.send(event);
    });
    control.applying.recv_timeout(WAIT).unwrap();
    let (second, second_event) = mpsc::channel();
    let _b = paths_watch(&cache, WatchPaths::root(b.path()).unwrap(), move |event| {
        let _ = second.send(event);
    });
    let (failure, failed_event) = mpsc::channel();
    let missing = b.path().join("missing");
    std::fs::create_dir(&missing).unwrap();
    let prepared = WatchPaths::root(&missing).unwrap();
    std::fs::remove_dir(&missing).unwrap();
    let _missing = paths_watch(&cache, prepared, move |event| {
        let _ = failure.send(event);
    });

    assert_eq!(
        control.finish_batch().added,
        HashSet::from([a.path().canonicalize().unwrap()])
    );
    assert_eq!(first_event.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    control.applying.recv_timeout(WAIT).unwrap();
    assert_eq!(
        control.finish_batch().added,
        HashSet::from([b.path().canonicalize().unwrap()])
    );
    assert_eq!(second_event.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    assert_eq!(first_event.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    assert!(failed_event.recv_timeout(WAIT).unwrap().is_err());

    let queue = &cache.fs_watcher().unwrap().queue;
    queue.push_batch([create(b.path().join("after.txt"))]);
    assert_eq!(
        second_event.recv_timeout(WAIT).unwrap().unwrap(),
        ["after.txt"]
    );
    assert!(control.applying.try_recv().is_err());
}

#[test]
fn a_blocked_listener_keeps_watches_unlocked_and_overflow_rescans_once() {
    let repo = TestRepo::new();
    let metadata = repo.create_named_worktree("files");
    let (cache, control) = fake_cache();
    let watcher = cache.fs_watcher().unwrap();
    let paths = WatchPaths::checkout(&metadata).unwrap();
    let index = paths.metadata.as_ref().unwrap().resolved.join("index");
    let (send, events) = mpsc::channel();
    let (resume, proceed) = mpsc::channel();
    let proceed = Mutex::new(proceed);
    let watches = Arc::downgrade(&watcher.watches);
    let _guard = paths_watch(&cache, paths, move |event| {
        assert!(watches.upgrade().unwrap().try_lock().is_ok());
        let blocked = event.as_ref().is_ok_and(|paths| paths == &[".git/index"]);
        let _ = send.send(event);
        if blocked {
            let _ = proceed.lock().unwrap().recv_timeout(WAIT);
        }
    });
    control.applying.recv_timeout(WAIT).unwrap();
    assert_eq!(control.finish_batch().added.len(), 2);
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);

    watcher.queue.push_batch([create(index)]);
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [".git/index"]);
    watcher
        .queue
        .push_batch((0..=FS_EVENT_QUEUE_CAPACITY + 1).map(|_| create(metadata.join("storm.txt"))));
    resume.send(()).unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    watcher
        .queue
        .push_batch([create(metadata.join("scratch/note.md"))]);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap().unwrap(),
        ["scratch/note.md"]
    );
    assert!(events.try_recv().is_err());
}

#[test]
fn a_transcript_create_hints_the_turn_and_invalidates_cached_misses() {
    let home = tempfile::tempdir().unwrap();
    let actual = home.path().join("provider-output");
    std::fs::create_dir(&actual).unwrap();
    let root = home.path().join("sessions");
    std::os::unix::fs::symlink(&actual, &root).unwrap();
    let day = root.join("2026/10/02");
    std::fs::create_dir_all(&day).unwrap();
    let id = "11111111-2222-3333-4444-555555555555";
    let find = || transcript::find(HarnessKind::Codex, home.path(), id, Path::new("/work"));
    let (cache, control) = fake_cache();
    let (send, events) = mpsc::channel();
    let watcher = cache.fs_watcher().unwrap();
    let _guard = watcher.register([
        Watch::new(
            WatchPaths::root(&root).unwrap(),
            Sink::Transcripts { store: None },
        ),
        Watch::new(
            WatchPaths::root(&root).unwrap(),
            Sink::Paths(Arc::new(move |event| {
                let _ = send.send(event);
            })),
        ),
    ]);
    control.applying.recv_timeout(WAIT).unwrap();
    control.finish_batch();
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);

    let path = day.join(format!("rollout-2026-10-02T10-00-00-{id}.jsonl"));
    let source = transcript::Source::File(path.clone());
    let read_turn = || transcript_turn(HarnessKind::Codex, &source);
    let (initial, held) = cache.capture(read_turn);
    assert!(initial.is_none());
    assert!(find().is_none());
    std::fs::write(
        &path,
        concat!(
            r#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"work"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Explain the build"}]}}"#,
            "\n",
        ),
    )
    .unwrap();
    assert_eq!(read_turn().unwrap().id.as_deref(), Some("work"));
    assert!(
        find().is_none(),
        "the miss stays cached until a create event"
    );
    watcher
        .queue
        .push_batch([create(path.canonicalize().unwrap())]);
    wait_for(|| {
        cache.refresh_due_at(SystemTime::now() + TURN_HINTED + Duration::from_millis(10));
        held.changed()
    });
    assert_eq!(find(), Some(path));
}

#[cfg(target_os = "macos")]
#[test]
fn held_git_fact_reruns_after_checkout_write_and_not_before() {
    let repo = TestRepo::new();
    let cache = Cache::with_fs_watcher();
    let (slot, held) = hold_git(&cache, repo.path());
    let checked_before = slot.entry.lock().unwrap().checked;
    settle_checkout(&cache, repo.path(), &slot, checked_before);
    let checked = slot.entry.lock().unwrap().checked;
    let next = cache.refresh_due_at(checked + Duration::from_secs(10));
    assert_eq!(slot.entry.lock().unwrap().checked, checked);
    assert!(
        next.is_none(),
        "quiet held Git checkout must park: {next:?}"
    );
    assert!(!held.changed());

    repo.create_file("edited.txt", "hello");
    wait_for(|| {
        cache.refresh_due_at(checked + Duration::from_secs(4));
        held.changed()
    });
    assert!(
        String::from_utf8_lossy(&cache.read_once(|| status(repo.path()))).contains("edited.txt")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_checkout_refreshes_when_a_neighbor_changes_the_native_watch_set() {
    let a = TestRepo::new();
    let b = TestRepo::new();
    let cache = Cache::with_fs_watcher();
    let (slot, held_a) = hold_git(&cache, a.path());
    let checked_before = slot.entry.lock().unwrap().checked;
    settle_checkout(&cache, a.path(), &slot, checked_before);

    for attempt in 0..3 {
        let last_checked = slot.entry.lock().unwrap().checked;
        let (_, held_b) = hold_git(&cache, b.path());
        if attempt == 0 {
            a.create_file("edited-once.txt", "hello");
        }
        wait_for(|| {
            cache.refresh_due_at(SystemTime::now());
            cache.is_checkout_watched(b.path()) && slot.entry.lock().unwrap().checked > last_checked
        });

        let last_checked = slot.entry.lock().unwrap().checked;
        drop(held_b);
        wait_for(|| {
            cache.refresh_due_at(SystemTime::now());
            slot.entry.lock().unwrap().checked > last_checked
        });
    }
    assert!(held_a.changed());
    let updated = cache.read_once(|| status(a.path()));
    assert!(String::from_utf8_lossy(&updated).contains("edited-once.txt"));
}
