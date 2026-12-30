use std::collections::HashSet;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use loopflow_harness::{transcript, HarnessKind};
use loopflow_test_support::TestRepo;

use super::{
    Cache, FsEvent, FsWatchGuard, FsWatcher, PathChanges, RootWatcher, Sink, Watch, WatchPaths,
    FS_EVENT_QUEUE_CAPACITY,
};
use crate::observe::{
    derived, git, read_to_string, thread_spawns, transcript_turn, Dependencies, Derived,
    SharedSlot, PROCESS_CACHE, TURN_HINTED,
};

const WAIT: Duration = Duration::from_secs(8);

struct Backend {
    applying: mpsc::Sender<PathBuf>,
    resume: mpsc::Receiver<Result<(), String>>,
    removed: mpsc::Sender<PathBuf>,
}

impl RootWatcher for Backend {
    fn watch_root(&mut self, path: &Path) -> Result<(), String> {
        let _ = self.applying.send(path.to_owned());
        match self.resume.recv_timeout(WAIT) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("release watch installation"),
        }
    }

    fn unwatch_root(&mut self, path: &Path) -> Result<(), String> {
        let _ = self.removed.send(path.to_owned());
        Ok(())
    }
}

struct BackendControl {
    applying: mpsc::Receiver<PathBuf>,
    resume: mpsc::Sender<Result<(), String>>,
    removed: mpsc::Receiver<PathBuf>,
}

impl BackendControl {
    fn installing(&self) -> PathBuf {
        self.applying.recv_timeout(WAIT).unwrap()
    }

    fn start(&self) {
        self.resume.send(Ok(())).unwrap();
    }
}

fn fake_cache() -> (Arc<Cache>, BackendControl) {
    let cache = Arc::new(Cache::new(true));
    let (applying, started) = mpsc::channel();
    let (resume, proceed) = mpsc::channel();
    let (removed, finished) = mpsc::channel();
    let watcher = FsWatcher::start(Arc::downgrade(&cache), move |_| {
        Ok(Backend {
            applying,
            resume: proceed,
            removed,
        })
    })
    .unwrap();
    cache.fs_watcher.set(Some(watcher)).unwrap();
    (
        cache,
        BackendControl {
            applying: started,
            resume,
            removed: finished,
        },
    )
}

#[derive(Debug)]
pub(crate) struct FakeFsWatch {
    queue: Arc<super::FsEventQueue>,
    added: mpsc::Receiver<PathBuf>,
}

impl Cache {
    pub(crate) fn with_fake_watcher() -> (Arc<Self>, FakeFsWatch) {
        let (
            cache,
            BackendControl {
                applying: added,
                resume,
                ..
            },
        ) = fake_cache();
        drop(resume);
        let queue = cache.fs_watcher().unwrap().queue.clone();
        (cache, FakeFsWatch { queue, added })
    }
}

impl FakeFsWatch {
    // Wait for the worker, independently of whether any listener was notified.
    fn flush(&self, events: impl IntoIterator<Item = FsEvent>) {
        let (processed, done) = mpsc::channel();
        let mut state = self.queue.state.lock().unwrap();
        state.events.extend(events);
        state.processed = Some(processed);
        self.queue.ready.notify_one();
        drop(state);
        done.recv_timeout(WAIT).unwrap();
    }

    pub(crate) fn added_roots(&self) -> HashSet<PathBuf> {
        self.flush([]);
        self.added.try_iter().collect()
    }

    pub(crate) fn push_changes(&self, paths: Vec<PathBuf>) {
        self.flush(paths.into_iter().map(|path| FsEvent::Path {
            path,
            created: false,
        }));
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn push_read(&self, path: PathBuf) {
        use notify::event::AccessKind;
        use notify::{Event, EventKind};

        super::enqueue_notify_event(
            &self.queue,
            Ok(Event::new(EventKind::Access(AccessKind::Read)).add_path(path)),
        );
        self.flush([]);
    }
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "watch or refresh did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn status(checkout: &Path) -> Vec<u8> {
    git(checkout, &["status", "--porcelain"]).unwrap().stdout
}

fn hold_git(cache: &Arc<Cache>, checkout: &Path) -> (SharedSlot, Dependencies) {
    let (first, held) = cache.capture(|| status(checkout));
    assert!(first.is_empty());
    let slot = cache
        .held_slots(|fact| fact.checkout_root() == Some(checkout))
        .pop()
        .unwrap();
    (slot, held)
}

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
    changed: impl Fn(PathChanges) + Send + Sync + 'static,
) -> FsWatchGuard {
    cache
        .fs_watcher()
        .unwrap()
        .register([Watch::new(paths, Sink::Paths(Arc::new(changed)))])
}

fn path_events(
    cache: &Arc<Cache>,
    paths: WatchPaths,
) -> (FsWatchGuard, mpsc::Receiver<PathChanges>) {
    let (send, events) = mpsc::channel();
    let guard = paths_watch(cache, paths, move |event| {
        let _ = send.send(event);
    });
    (guard, events)
}

fn create(path: PathBuf) -> FsEvent {
    FsEvent::Path {
        path,
        created: true,
    }
}

#[test]
fn blocked_backend_leaves_checkout_watches_and_unrelated_reads_responsive() {
    let a = TestRepo::new();
    let b = TestRepo::new();
    let c = TestRepo::new();
    let (cache, control) = fake_cache();
    let before = thread_spawns();
    let (slot, keep_a) = hold_git(&cache, a.path());
    assert_eq!(
        thread_spawns() - before,
        1,
        "only status runs on the reader"
    );
    assert_eq!(control.installing(), a.path().canonicalize().unwrap());
    let checked = slot.entry.lock().unwrap().checked;
    assert!(!cache.is_checkout_watched(a.path()));
    assert_eq!(
        cache.refresh_due_at(checked + Duration::from_secs(1)),
        Some(Duration::from_secs(2))
    );

    let before = thread_spawns();
    let (_, duplicate) = hold_git(&cache, a.path());
    drop(keep_a);
    assert_eq!(thread_spawns(), before, "a re-read uses the held status");
    let a_entry = slot.entry.lock().unwrap();
    let (done, progressed) = mpsc::channel();
    let worker = {
        let cache = cache.clone();
        let a = a.path().to_owned();
        let b = b.path().to_owned();
        let c = c.path().to_owned();
        std::thread::spawn(move || {
            // B comes and goes while C remains wanted, all before A starts.
            let held_c = hold_git(&cache, &c);
            drop(hold_git(&cache, &b));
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
    control.start();
    worker.join().unwrap();
    let ((slot_c, keep_c), observed) =
        progress.expect("watch operations and reads must not await the OS");
    assert!(observed.starts_with("ref: "));
    assert_eq!(control.installing(), c.path().canonicalize().unwrap());
    settle_checkout(&cache, a.path(), &slot, checked);
    let checked_a = slot.entry.lock().unwrap().checked;
    let checked_c = slot_c.entry.lock().unwrap().checked;
    let before = thread_spawns();
    control.start();
    settle_checkout(&cache, c.path(), &slot_c, checked_c);
    let after = slot.entry.lock().unwrap().checked;
    assert_eq!(after, checked_a);
    cache.refresh_due_at(after + Duration::from_secs(4));
    assert_eq!(slot.entry.lock().unwrap().checked, after);
    assert_eq!(thread_spawns() - before, 1, "only C refreshes");

    drop(keep_c);
    assert_eq!(
        control.removed.recv_timeout(WAIT).unwrap(),
        c.path().canonicalize().unwrap()
    );
    drop(duplicate);
    assert_eq!(
        control.removed.recv_timeout(WAIT).unwrap(),
        a.path().canonicalize().unwrap()
    );
    assert!(control.applying.try_recv().is_err());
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
fn a_failed_root_does_not_interrupt_other_watches() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (cache, control) = fake_cache();
    let (_a, first_event) = path_events(&cache, WatchPaths::root(a.path()).unwrap());
    assert_eq!(control.installing(), a.path().canonicalize().unwrap());
    let (_b, second_event) = path_events(&cache, WatchPaths::root(b.path()).unwrap());
    let failing = tempfile::tempdir_in(b.path()).unwrap();
    let (_failed, failed_event) = path_events(&cache, WatchPaths::root(failing.path()).unwrap());

    control.start();
    assert_eq!(first_event.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    for _ in 0..2 {
        let path = control.installing();
        if path == failing.path().canonicalize().unwrap() {
            control
                .resume
                .send(Err("stream start failed".into()))
                .unwrap();
        } else {
            assert_eq!(path, b.path().canonicalize().unwrap());
            control.start();
        }
    }
    assert_eq!(second_event.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    assert_eq!(
        failed_event.recv_timeout(WAIT).unwrap().unwrap_err(),
        "stream start failed"
    );
    assert!(first_event.try_recv().is_err());

    let queue = &cache.fs_watcher().unwrap().queue;
    queue.push(create(b.path().join("after.txt")));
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
    let first = control.installing();
    control.start();
    assert_ne!(first, control.installing());
    control.start();
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);

    watcher.queue.push(create(index));
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [".git/index"]);
    for _ in 0..=FS_EVENT_QUEUE_CAPACITY + 1 {
        watcher.queue.push(create(metadata.join("storm.txt")));
    }
    resume.send(()).unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    watcher.queue.push(create(metadata.join("scratch/note.md")));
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
    assert_eq!(control.installing(), actual.canonicalize().unwrap());
    control.start();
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
    watcher.queue.push(create(path.canonicalize().unwrap()));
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
fn neighbor_churn_leaves_status_and_task_files_quiet_and_preserves_edits() {
    let a = TestRepo::new();
    let repo = TestRepo::new();
    let neighbors: Vec<_> = (0..8)
        .map(|i| repo.create_named_worktree(&format!("neighbor-{i}")))
        .collect();
    let cache = Cache::with_fs_watcher();
    let (slot, held_a) = hold_git(&cache, a.path());
    let checked_before = slot.entry.lock().unwrap().checked;
    settle_checkout(&cache, a.path(), &slot, checked_before);
    let (_files, events) = path_events(&cache, WatchPaths::checkout(a.path()).unwrap());
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    let checked = slot.entry.lock().unwrap().checked;
    let before = thread_spawns();
    let (_, replacement) = hold_git(&cache, a.path());
    drop(held_a);
    assert_eq!(thread_spawns(), before);
    let open = || {
        neighbors
            .iter()
            .map(|path| hold_git(&cache, path))
            .collect::<Vec<_>>()
    };
    let holds = open();
    assert_eq!(thread_spawns() - before, 8, "one status per new checkout");
    wait_for(|| neighbors.iter().all(|path| cache.is_checkout_watched(path)));
    cache.refresh_due_at(SystemTime::now());
    assert_eq!(slot.entry.lock().unwrap().checked, checked);
    drop(holds);
    wait_for(|| {
        neighbors
            .iter()
            .all(|path| !cache.is_checkout_watched(path))
    });
    // A new registration on A shares its root and fences prior removals on observe-fs.
    let (_second, barrier) = path_events(&cache, WatchPaths::checkout(a.path()).unwrap());
    assert_eq!(barrier.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    let before = thread_spawns();
    cache.refresh_due_at(SystemTime::now() + Duration::from_secs(4));
    assert_eq!(thread_spawns(), before);
    assert_eq!(slot.entry.lock().unwrap().checked, checked);
    assert!(events.try_recv().is_err());

    let holds = open();
    a.create_file("edited-once.txt", "hello");
    assert_eq!(
        cache
            .read_once(|| read_to_string(&a.path().join("edited-once.txt")))
            .unwrap(),
        "hello"
    );
    wait_for(|| neighbors.iter().all(|path| cache.is_checkout_watched(path)));
    drop(holds);
    wait_for(|| {
        cache.refresh_due_at(checked + Duration::from_secs(4));
        replacement.changed()
    });
    assert!(events
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap()
        .iter()
        .any(|path| path == "edited-once.txt"));
    let updated = cache.read_once(|| status(a.path()));
    assert!(String::from_utf8_lossy(&updated).contains("edited-once.txt"));
}

#[test]
fn a_scoped_rescan_preserves_other_paths_in_the_same_batch() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (cache, control) = fake_cache();
    let listen = |root: &Path| {
        let (guard, events) = path_events(&cache, WatchPaths::root(root).unwrap());
        assert_eq!(control.installing(), root.canonicalize().unwrap());
        control.start();
        assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);
        (guard, events)
    };
    let (_a, first) = listen(a.path());
    let (_b, second) = listen(b.path());
    let route = |events| {
        super::route_fs_events(
            &cache.fs_watcher().unwrap().watches,
            &Arc::downgrade(&cache),
            events,
            false,
        )
    };
    route(vec![
        create(a.path().join("lost.txt")),
        FsEvent::Rescan(Some(a.path().join("child"))),
        create(b.path().join("kept.txt")),
    ]);
    assert_eq!(first.try_recv().unwrap().unwrap(), [""]);
    assert_eq!(second.try_recv().unwrap().unwrap(), ["kept.txt"]);

    route(vec![FsEvent::Rescan(None)]);
    assert_eq!(first.try_recv().unwrap().unwrap(), [""]);
    assert_eq!(second.try_recv().unwrap().unwrap(), [""]);
}

#[test]
fn a_missing_checkout_recovers_on_poll_without_repeating_git_on_neighbor_churn() {
    let repo = TestRepo::new();
    let checkout = repo.path();
    let away = checkout.with_file_name("away");
    std::fs::rename(checkout, &away).unwrap();
    let (cache, control) = fake_cache();
    let (initial, held) = cache.capture(|| git(checkout, &["status", "--porcelain"]));
    assert_eq!(initial.unwrap_err().kind(), io::ErrorKind::NotFound);

    // Initial path callbacks run on observe-fs after reconciliation.
    let neighbor = tempfile::tempdir().unwrap();
    let (send, counts) = mpsc::channel();
    let subscribe = || {
        let send = send.clone();
        paths_watch(
            &cache,
            WatchPaths::root(neighbor.path()).unwrap(),
            move |_| {
                let _ = send.send(thread_spawns());
            },
        )
    };
    let _first = subscribe();
    assert_eq!(
        control.installing(),
        neighbor.path().canonicalize().unwrap()
    );
    control.start();
    assert_eq!(counts.recv_timeout(WAIT).unwrap(), 1);
    let _second = subscribe();
    assert_eq!(counts.recv_timeout(WAIT).unwrap(), 1);
    assert!(!cache.is_checkout_watched(checkout));

    std::fs::rename(&away, checkout).unwrap();
    cache.refresh_due_at(SystemTime::now() + Duration::from_secs(3));
    assert!(held.changed());
    assert_eq!(control.installing(), checkout.canonicalize().unwrap());
    control.start();
    wait_for(|| cache.is_checkout_watched(checkout));
}

#[test]
fn failed_stream_keeps_status_polling_and_reports_to_files_until_a_root_is_freed() {
    let repo = TestRepo::new();
    let neighbor = tempfile::tempdir().unwrap();
    let (cache, control) = fake_cache();
    // Hold installation so both consumers request the same root in the next batch.
    let other = paths_watch(&cache, WatchPaths::root(neighbor.path()).unwrap(), |_| {});
    assert_eq!(
        control.installing(),
        neighbor.path().canonicalize().unwrap()
    );
    let (slot, _held) = hold_git(&cache, repo.path());
    let (_files, events) = path_events(&cache, WatchPaths::checkout(repo.path()).unwrap());
    control.start();
    let root = repo.path().canonicalize().unwrap();
    assert_eq!(control.installing(), root);
    let rescan = || {
        super::route_fs_events(
            &cache.fs_watcher().unwrap().watches,
            &Arc::downgrade(&cache),
            vec![FsEvent::Rescan(None)],
            false,
        )
    };
    rescan();
    assert!(events.try_recv().is_err());
    control.resume.send(Err("stream limit".into())).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap().unwrap_err(),
        "stream limit"
    );
    rescan();
    assert!(events.try_recv().is_err());
    assert!(!cache.is_checkout_watched(repo.path()));
    let checked = slot.entry.lock().unwrap().checked;
    assert_eq!(
        cache.refresh_due_at(checked + Duration::from_secs(1)),
        Some(Duration::from_secs(2))
    );
    let before = thread_spawns();
    cache.refresh_due_at(checked + Duration::from_secs(3));
    assert_eq!(thread_spawns() - before, 1);

    drop(other);
    assert_eq!(control.installing(), root);
    assert_eq!(
        control.removed.try_recv().unwrap(),
        neighbor.path().canonicalize().unwrap()
    );
    control.start();
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    assert!(cache.is_checkout_watched(repo.path()));
}

#[cfg(target_os = "macos")]
#[test]
fn linked_checkout_observes_its_external_head_in_status_and_task_files() {
    let repo = TestRepo::new();
    let checkout = repo.create_named_worktree("linked");
    let neighbor = repo.create_named_worktree("neighbor");
    let paths = WatchPaths::checkout(&checkout).unwrap();
    let head = paths.metadata.as_ref().unwrap().resolved.join("HEAD");
    assert!(!head.starts_with(&checkout));
    let cache = Cache::with_fs_watcher();
    let branch = || {
        git(&checkout, &["status", "--porcelain", "--branch"])
            .unwrap()
            .stdout
    };
    let (initial, held) = cache.capture(branch);
    assert!(initial.starts_with(b"## linked"));
    let slot = cache
        .held_slots(|fact| fact.checkout_root() == Some(&checkout))
        .pop()
        .unwrap();
    let checked = slot.entry.lock().unwrap().checked;
    settle_checkout(&cache, &checkout, &slot, checked);
    let (_files, events) = path_events(&cache, paths);
    assert_eq!(events.recv_timeout(WAIT).unwrap().unwrap(), [""]);
    let checked = slot.entry.lock().unwrap().checked;
    let (_, other) = hold_git(&cache, &neighbor);
    wait_for(|| cache.is_checkout_watched(&neighbor));
    drop(other);
    wait_for(|| !cache.is_checkout_watched(&neighbor));
    cache.refresh_due_at(checked + Duration::from_secs(4));
    assert_eq!(slot.entry.lock().unwrap().checked, checked);
    assert!(events.try_recv().is_err());

    // Detach at the same commit without touching any file in the checkout.
    std::fs::write(head, format!("{}\n", repo.head_sha())).unwrap();
    let paths = events.recv_timeout(WAIT).unwrap().unwrap();
    assert!(paths.iter().any(|path| path == ".git/HEAD"), "{paths:?}");
    wait_for(|| {
        cache.refresh_due_at(checked + Duration::from_secs(4));
        held.changed()
    });
    assert_ne!(cache.read_once(branch), initial);
}
