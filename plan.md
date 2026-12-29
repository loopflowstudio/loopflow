# LOO-1139: Keep macOS filesystem watch changes local to their checkout

## Outcome & demo

On macOS, opening or closing a watched checkout (status subscription or Task Files) no longer restarts a shared FSEvents stream or rescans unrelated checkouts, Task Files watches, or transcript roots. Each watched canonical root owns its own `FSEventStream` on one serial GCD dispatch queue, native stream-start failures surface cleanly (checkout status falls back to 3 s polling; Task Files reports its watch error), `observe/fs` uses its own internal `FsEvent` contract (removing `notify` and `fsevent-sys` from macOS builds), and held `FactSlot`s grouped by checkout are the single source of wanted status watches with Git-root preparation off the reading thread.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib observe:: < /dev/null
```
Proves on native macOS FSEvents (`Cache::with_fs_watcher()`):
1. With checkout A watched (both held `Fact::Git` status and `TaskFilesWatch`), opening and closing 8 neighbor checkouts causes **0** extra `git status` runs and **0** Task Files rescans in A.
2. An edit in A made during neighbor watch churn still arrives in A's status and Task Files watches.
3. A linked worktree still observes external `.git/worktrees/<name>` metadata changes while neighbor churn leaves it undisturbed.
4. Subscription re-reads share the existing watch (0 teardown/reinstall, 0 extra `git status`), and `capture` runs 0 `git rev-parse` calls on the reading thread.
5. Stream-start failures keep checkout status on 3 s polling and deliver `Err` to `TaskFilesWatch::reading()`.

## Probe measurements (macOS 26.7.4, one serial `dispatch_queue_t`)

Measured with a standalone CoreServices probe against real temp directories:

| Metric | Measurement |
| --- | --- |
| Hard per-process `FSEventStream` limit | **512** active streams; stream #513 returns `FSEventStreamCreate != NULL`, **`FSEventStreamStart == false`** |
| Stream creation latency | 16 streams: 62 ms; 64: 184 ms; 256: 851 ms; 512: 1647 ms (~3 ms/stream) |
| Stream teardown latency | Stopping + invalidating + releasing 512 streams: **6.9 ms** (~13 µs/stream) |
| Context release timing | CoreServices invokes `FSEventStreamContext.release` asynchronously after `FSEventStreamRelease` (all 512/512 released within 50 ms; Mach ports dropped 1046 → 26) |
| Thread count | **3** total process threads flat from 16 to 512 streams (0 dedicated `CFRunLoop` threads, vs `notify`'s persistent `notify-rs fsevents loop` thread) |
| Mach ports | ~2 Mach ports per open stream |
| Isolation under churn | Watching A while starting/stopping 20 B streams on the same queue: A received all edits with **0** `MustScanSubDirs` / `RootChanged` flags |
| Non-existent path behavior | `FSEventStreamStart` returns `true` on a missing path unless we check `path.is_dir()` first |

A busy Machine (~4–8 transcript roots + ~10–50 active checkouts/worktrees at 1–2 roots each) uses ~25–110 streams, 4–20× below the 512 ceiling. Because `FSEventStreamContext.release` fires asynchronously, per-stream context must be heap-allocated (`Box::into_raw`) and freed exclusively in `release_context`.

## Noun inventory

| Noun | Disposition | Role / replacement |
| --- | --- | --- |
| `FactSlot` (`holders`, `fact.checkout_root()`) | **survives** | Canonical owner of held checkout status demand, queried via `Cache::held_checkouts()` |
| `Hold` | **survives (reshaped)** | Drops `_checkouts: FsWatchGuard`; carries `slots` and `fs_watcher: Option<Weak<FsWatcher>>` (populated via `self.fs_watcher()` whenever `watch_held_checkouts` and any slot has `checkout_root().is_some()`), notifying `wanted_changed()` when a checkout slot crosses `0 -> 1` in `capture_inner` or `1 -> 0` in `Hold::drop` |
| `Cache::hold_checkout_watches` | **deleted** | Replaced by `wanted_changed()` in `Cache::capture_inner` when a checkout slot crosses `0 -> 1` |
| `FsWatcher::acquire_checkouts` | **deleted** | Worker derives wanted checkouts from `Cache::held_checkouts()` and prepares `WatchPaths::checkout` off the reading thread |
| `Sink::Checkout { holders }` / `FsWatches::retain_checkout` | **deleted / collapsed** | Duplicate checkout holder count collapsed into `FactSlot::holders` grouped by `Fact::checkout_root()`; `Sink::Checkout` is now a unit variant |
| `WatchKey` (`Checkout` \| `Registration`) | **deleted** | Collapsed into `FsWatches::checkouts: HashMap<PathBuf, CheckoutWatch>` and `FsWatches::registrations: HashMap<u64, Watch>`; `FsWatchGuard` stores `Vec<u64>` |
| `CheckoutWatch` (`Result<Watch, (StatStamp, StatStamp)>`) | **survives (new internal alias)** | Tracks worker-prepared `Watch` (`Sink::Checkout`) or failed unlocked `(stat_stamp(checkout, false), stat_stamp(&checkout.join(".git"), true))` so `FsWatches::all()` chains both maps uniformly and unrelated churn spawns 0 `git rev-parse` calls while recovered checkouts install automatically without unholding |
| `FsWatchGuard` | **survives (narrowed)** | RAII unregistration handle for `watch_checkout_paths` (`TaskFilesWatch`) and `watch_transcripts` (`TranscriptWatchGuard`) only; stores `Vec<u64>` |
| `FsWatcher` (`observe-fs` thread + `FsEventQueue`) | **survives** | Sole owner of the native backend and bounded 4096-entry callback queue |
| `FsEvent` (`Path { path, created }` \| `Rescan(Option<PathBuf>)` \| `Error(String)`) | **added (replaces `notify::Result<notify::Event>` in `FsEventQueue`)** | Single domain event type across macOS, Linux, and tests (`Error` gated to `not(target_os = "macos")`); makes scoped vs global rescans explicit and drops `notify` + `fsevent-sys` from macOS builds and `ops/task/workspace.rs` |
| `RootWatcher` | **survives (replaces `notify::Watcher` + `PathsMut`)** | Minimal internal backend trait (`watch_root(&mut self, path: &Path) -> Result<(), String>`, `unwatch_root(&mut self, path: &Path) -> Result<(), String>`) implemented by `MacOsFsEvents` on macOS, `notify::RecommendedWatcher` directly on non-macOS, and test double `Backend` |
| `MacOsFsEvents` / `FsEventStream` / `StreamContext` | **survives (replaces `notify::FsEventWatcher` on macOS)** | One `FSEventStream` per canonical root on one serial `dispatch_queue_t` in `observe/fs/macos.rs`; `StreamContext` carries canonical `root: PathBuf` to clamp out-of-root rescan paths to its own stream |
| `restarted: bool` (`W::kind() == Fsevent`) | **deleted** | No shared-stream restart exists; rescans happen only on a watch's own initial transition to `Installed`, queue overflow, backend error, or overlapping `FsEvent::Rescan` |
| `WatchPaths` / `WatchPath` | **survives (simplified)** | Canonical checkout root + optional external Git metadata root; adds `overlaps(&Path)` for scoped `FsEvent::Rescan(Some(path))` matching; deletes obsolete macOS UTF-8 path guard once `CFStringCreateWithFileSystemRepresentation` is used |
| `Sink::Paths` / `watch_checkout_paths` / `TaskFilesWatch` | **survives (cleaned)** | Task Files watcher; callback carries `Result<Vec<String>, String>` (removing `notify::Error` from `ops/task/workspace.rs`), keeps synchronous `WatchPaths::checkout` validation at open, and delivers path updates and start errors via its callback |
| `Sink::Transcripts` / `watch_transcripts` / `TranscriptHints` | **survives** | Watches `HarnessKind::ALL` transcript roots; unaffected by checkout watch churn; now also rescans on scoped `RootChanged` / `Mount` / `Unmount` |

## Source of truth & affected surfaces

- **Canonical source of wanted checkout status watches:** `Cache::entries` held `FactSlot`s where `slot.is_held()` and `slot.fact.checkout_root().is_some()`, grouped into `HashSet<PathBuf>` by `Cache::held_checkouts()`.
- **Canonical source of explicit watches:** `FsWatches::registrations` (`Sink::Paths` from `TaskFilesWatch::watch` and `Sink::Transcripts` from `Cache::watch_transcripts`).
- **Canonical native stream set:** `installed: HashSet<PathBuf>` and `MacOsFsEvents::streams: HashMap<PathBuf, FsEventStream>` (macOS) or `NotifyRootWatcher` (Linux), owned exclusively by the `observe-fs` worker thread. When checkout status and Task Files watch the same canonical root, they share one native stream.
- **Platform comparison:**
  - **macOS:** `MacOsFsEvents` runs one `FSEventStream` per canonical root on one serial `dispatch_queue_t` (`kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer | kFSEventStreamCreateFlagWatchRoot`, `latency = 0.0`). `PROCESS_CACHE` passes `watch_held_checkouts = true`. `notify` and `fsevent-sys` are not compiled on macOS.
  - **Linux:** `NotifyRootWatcher` wraps `notify::RecommendedWatcher` (`INotifyWatcher`) under `#[cfg(not(target_os = "macos"))]`, translating `notify::Result<notify::Event>` into `FsEvent` at the boundary and implementing `RootWatcher` via `watch(path, RecursiveMode::Recursive)` / `unwatch(path)` (already per-root). `PROCESS_CACHE` passes `watch_held_checkouts = false` so recursive inotify never exhausts `max_user_watches` on build trees; Linux uses `FsWatcher` for Task Files and harness transcripts.
- **Absent & error states:**
  - Missing/non-directory root at `watch_root`: returns `Err("path not found: ...")`.
  - `FSEventStreamCreate == NULL`: reclaims `Box<StreamContext>` and returns `Err`.
  - `FSEventStreamStart == 0`: calls `FSEventStreamInvalidate` + `FSEventStreamRelease` (never `FSEventStreamStop`, per `FSEvents.h`; CoreServices frees `StreamContext` via `release_context`) and returns `Err`.
  - Failed root on checkout status watch: `WatchState::Failed` → `is_checkout_watched` returns `false` → `refresh_due_at` falls back to 3 s polling; warning logged once. Unwanted roots are removed before new roots are added during reconciliation, so freeing a slot at the 512 ceiling lets subsequent reconciles recover.
  - Failed `WatchPaths::checkout` on checkout status watch: cached as `CheckoutWatch::PrepareFailed { stamp }` (3 s polling, warning logged once). Unrelated churn checks `stamp` unlocked (~3 µs `stat`, 0 `git` spawns) and skips re-prep while unchanged. When a held unwatched checkout fact's answer changes in `Cache::refresh_due_at`, `Cache` notifies `wanted_changed()` so a checkout that appears or recovers after subscription start installs its stream without needing to be unheld.
  - Failed root on `TaskFilesWatch`: `WatchState::Failed` sends `Err(message)` once to `Sink::Paths` so `TaskFilesWatch::reading()` returns `Err`. Preparation failures before registration continue to fail synchronously in `watch_checkout_paths`.
  - Failed root on `Sink::Transcripts`: warning logged once; transcript observation continues on its 30 s reconcile interval.
  - Queue overflow (`> 4096` events), `FsEvent::Rescan(None)`, or `FsEvent::Error`: rescans every watch. Scoped `FsEvent::Rescan(Some(path))` (from macOS `MustScanSubDirs | UserDropped | KernelDropped | EventIdsWrapped | RootChanged | Mount | Unmount`, clamped to `StreamContext.root` whenever CoreServices reports a path outside `root` such as `"/"`) rescans only watches whose `WatchPaths::overlaps(path)` matches, leaving unrelated checkouts and transcripts untouched.

## Boundaries & security

- **Lock discipline (no deadlocks under native stalls):** Native callback on the GCD queue only translates raw C path bytes + flags into `FsEvent` and pushes into `FsEventQueue` (bounded at 4096 entries). `observe-fs` holds no mutex (`Cache::entries`, `FsWatcher::watches`, `FactSlot::entry`, `FsEventQueue::state`) while running `stat_stamp`, `WatchPaths::checkout`, `watch_root`, or `unwatch_root`.
- **Hold / `OnceLock` initialization discipline:** In `capture_inner`, any capture that holds at least one checkout fact (`slot.fact.checkout_root().is_some()`) resolves `self.fs_watcher().map(Arc::downgrade)` when `self.watch_held_checkouts` is true (not only on `0 -> 1`), so a concurrent `1 -> 2` `Hold` never gets `None` and never leaks a stream when it later drops `1 -> 0`. `Hold` is built immediately after incrementing `holders`, before calling `wanted_changed()`.
- **Safe FFI boundaries:** Every `unsafe` block carries a `// SAFETY:` justification (`clippy::undocumented_unsafe_blocks = "deny"`). Watch root strings use `CFStringCreateWithFileSystemRepresentation` (checking for `NULL`), event paths are decoded via `OsStr::from_bytes(CStr::from_ptr(...).to_bytes())` (never panicking on non-UTF-8 filenames across `extern "C"`), and event flags use bitmask checks (never panicking on unknown future macOS flag bits). `MacOsFsEvents` drops all `FsEventStream`s before calling `dispatch_release`.
- **Thread & spawn budget:** Eliminates `notify`'s persistent `notify-rs fsevents loop` thread (GCD uses the shared dispatch pool); stays within `scripts/performance-budgets.json` (`max_threads: 21`, `max_spawns: 0` when quiet).
- **Stream limit:** 512 active FSEvents streams per process on macOS; enforced gracefully via `FSEventStreamStart` error reporting and remove-before-add reconciliation.
- **Security and privacy:** Local filesystem metadata only; no auth, secrets, network, or remote host changes. Untrusted filenames cannot panic FFI callbacks, and event storms are capped by the 4096-entry queue. `lf security-review` is not needed.

## What goes

- Deleted symbols in `rust/loopflow-execution/src/observe.rs` and `rust/loopflow-execution/src/observe/fs.rs`:
  - `Cache::hold_checkout_watches`
  - `Hold._checkouts`
  - `FsWatcher::acquire_checkouts`
  - `FsWatches::retain_checkout`
  - `WatchKey` (`Checkout` / `Registration`)
  - `Sink::Checkout { holders }`
  - `restarted: bool` parameter and `W::kind() == notify::WatcherKind::Fsevent` restart branch
  - `notify::Watcher::paths_mut` usage in `observe/fs.rs` and test `BackendBatch`
  - `notify::Event` / `notify::Error` / `notify::Result` in `FsEventQueue`, `watch_checkout_paths`, `ops/task/workspace.rs`, and cross-platform tests
  - Stale macOS-only UTF-8 assertion in `WatchPath::new`
  - Unconditional `notify` + `macos_fsevent` feature on macOS in `rust/loopflow-execution/Cargo.toml` (moved to `[target.'cfg(not(target_os = "macos"))'.dependencies]` with `default-features = false`)
- Replaced tests in `rust/loopflow-execution/src/observe/fs/tests.rs`:
  - `a_checkout_refreshes_when_a_neighbor_changes_the_native_watch_set` (asserted the old shared-stream rescan behavior) → replaced by isolation and edit-during-churn tests
  - Old assertions in `blocked_backend_leaves_checkout_watches_and_unrelated_reads_responsive` and `a_burst_commits_once_and_keeps_working_when_one_root_fails` that expected an already-installed watch A to rescan when B was added
- Exclusions:
  - Do not change Linux `watch_held_checkouts` (`false`) or `TaskFilesWatch`'s wire DTO (`TaskFilesRevision`).

## Passes

Pass 1 complete in 19e851fafe. Native per-root stream isolation, scope routing and CI selection passed on macOS.

Pass 2 complete in 09af28fc81. Held slots drive off-thread Git preparation. Blocked backend, failed stream polling and missing checkout recovery tests passed.

Pass 3 complete in 04ddf1f431. 36 observe tests, 3 task_diff_tests, 38 macOS input tests, formatting, repo rules and architecture passed. Use `uv run /opt/homebrew/bin/python3 scripts/check_architecture.py` for SQLite 3.54.1 because the project Python's SQLite 3.50.4 cannot replay nullable_issue_identifier.sql.

## Implementation measurements

- Git Trace2 for neighbor_churn_leaves_status_and_task_files_quiet_and_preserves_edits counted three status invocations in A (read, first install, edit) across two rounds of eight linked-worktree opens and closes. No extra refreshes or Task Files rescans from neighbors.
- A standalone probe compiled against observe/fs/macos.rs started 16/64/128/256/512 roots in 4/14/26/54/111 ms on this run. Start 513 failed, freeing one slot allowed immediate retry, and an edit in root 1 arrived with no rescan. These are measurements, not thresholds.
- A temporary native saturation fixture in the selected-workspace integration test held all 512 streams and confirmed that TaskFilesWatch::reading surfaced FSEventStreamStart failure. The regular tests simulate the failure without depending on a platform-specific limit.
- Linux native inotify verification is left to CI.

## Deferred findings

- **Dead `was_installed` failure branch in `finish_watches` (note — `observe/fs.rs:556-558`):** Because `reconcile_watches` only unwatches roots removed from `wanted` and only calls `watch_root` on `wanted.difference(installed)`, an already-`Installed` watch's roots can never appear in `failures`. The `if was_installed && matches!(watch.sink, Sink::Checkout)` fallback is a harmless leftover from the old shared-stream restart model; safe to prune during `compress`.
- **Re-binding a stream after `RootChanged` when a checkout is moved or replaced at the same path (separate outcome — parent Task LOO-1179):** LOO-1139 turns `kFSEventStreamEventFlagRootChanged` into a scoped `FsEvent::Rescan(Some(root))`, but the underlying `FSEventStream` still follows the moved inode rather than a newly created directory at the old path. Re-creating the stream when a replacement directory appears at the same canonical path belongs to LOO-1179.
- **Pure-filesystem `.git` discovery in `WatchPaths::checkout` (note):** `git/mod.rs` already has filesystem `.git` / `gitdir:` resolution (`locate_git`) for ordinary layouts; `WatchPaths::checkout` still spawns `git rev-parse --absolute-git-dir` once on checkout open (now off the reading thread for status watches) and is tested via a `git` stand-in in `an_unpreparable_checkout_is_refused_before_registration`. Not worth changing in LOO-1139.
