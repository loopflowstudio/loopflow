# LOO-1139: Keep macOS filesystem watch changes local to their checkout

## Outcome & demo

On macOS, opening or closing a watched checkout (status subscription or Task Files) no longer restarts a shared FSEvents stream or rescans unrelated checkouts, Task Files watches, or transcript roots. Each watched canonical root owns its own `FSEventStream` on one serial GCD dispatch queue, native stream-start failures surface cleanly (checkout status falls back to 3 s polling; Task Files reports its watch error), and held `FactSlot`s grouped by checkout are the single source of wanted status watches with Git-root preparation off the reading thread.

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
| `Hold` | **survives (reshaped)** | Drops `_checkouts: FsWatchGuard`; carries `slots` and `fs_watcher: Option<Weak<FsWatcher>>`, notifying `wanted_changed()` only when a checkout slot crosses `1 -> 0` |
| `Cache::hold_checkout_watches` | **deleted** | Replaced by `wanted_changed()` in `Cache::capture_inner` when a checkout slot crosses `0 -> 1` |
| `FsWatcher::acquire_checkouts` | **deleted** | Worker derives wanted checkouts from `Cache::held_checkouts()` and prepares `WatchPaths::checkout` off the reading thread |
| `Sink::Checkout { holders }` / `FsWatches::retain_checkout` | **deleted** | Duplicate checkout holder count collapsed into `FactSlot::holders` grouped by `Fact::checkout_root()` |
| `WatchKey` (`Checkout` \| `Registration`) | **deleted** | Collapsed into `FsWatches::checkouts: HashMap<PathBuf, CheckoutWatch>` and `FsWatches::registrations: HashMap<u64, Watch>`; `FsWatchGuard` stores `Vec<u64>` |
| `CheckoutWatch` (`Prepared { paths, state }` \| `PrepareFailed`) | **survives (new internal state)** | Tracks worker-prepared `WatchPaths` and `WatchState` per held checkout; caches prep failure until the checkout is unheld so unrelated churn does not re-spawn `git rev-parse` |
| `FsWatchGuard` | **survives (narrowed)** | RAII unregistration handle for `watch_checkout_paths` (`TaskFilesWatch`) and `watch_transcripts` (`TranscriptWatchGuard`) only |
| `FsWatcher` (`observe-fs` thread + `FsEventQueue`) | **survives** | Sole owner of the native backend and bounded 4096-entry callback queue |
| `RootWatcher` | **survives (replaces `notify::Watcher` + `PathsMut`)** | Minimal internal backend trait (`watch_root`, `unwatch_root`) implemented by `MacOsFsEvents` on macOS, `notify::RecommendedWatcher` on Linux, and test doubles |
| `MacOsFsEvents` / `FsEventStream` / `DispatchQueue` | **survives (replaces `notify::FsEventWatcher` on macOS)** | One `FSEventStream` per canonical root on one serial `dispatch_queue_t` in `observe/fs/macos.rs` |
| `restarted: bool` (`W::kind() == Fsevent`) | **deleted** | No shared-stream restart exists; rescans happen only on a watch's own initial transition to `Installed`, queue overflow, backend error, or overlapping `Flag::Rescan` |
| `WatchPaths` / `WatchPath` | **survives** | Canonical checkout root + optional external Git metadata root; adds `overlaps(&Path)` for scoped `Flag::Rescan` matching |
| `Sink::Paths` / `watch_checkout_paths` / `TaskFilesWatch` | **survives** | Task Files watcher; keeps synchronous `WatchPaths::checkout` validation at open and delivers path updates and start errors via its callback |
| `Sink::Transcripts` / `watch_transcripts` / `TranscriptHints` | **survives** | Watches `HarnessKind::ALL` transcript roots; unaffected by checkout watch churn |

## Source of truth & affected surfaces

- **Canonical source of wanted checkout status watches:** `Cache::entries` held `FactSlot`s where `slot.is_held()` and `slot.fact.checkout_root().is_some()`, grouped into `HashSet<PathBuf>` by `Cache::held_checkouts()`.
- **Canonical source of explicit watches:** `FsWatches::registrations` (`Sink::Paths` from `TaskFilesWatch::watch` and `Sink::Transcripts` from `Cache::watch_transcripts`).
- **Canonical native stream set:** `installed: HashSet<PathBuf>` and `MacOsFsEvents::streams: HashMap<PathBuf, FsEventStream>` (macOS) or `notify::RecommendedWatcher` (Linux), owned exclusively by the `observe-fs` worker thread. When checkout status and Task Files watch the same canonical root, they share one native stream.
- **Platform comparison:**
  - **macOS:** `MacOsFsEvents` runs one `FSEventStream` per canonical root on one serial `dispatch_queue_t` (`kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer | kFSEventStreamCreateFlagWatchRoot`). `Cache::shared()` sets `watch_held_checkouts = true`.
  - **Linux:** `notify::RecommendedWatcher` (`INotifyWatcher`) implements `RootWatcher` via `watch(path, RecursiveMode::Recursive)` / `unwatch(path)` (already per-root). `Cache::shared()` keeps `watch_held_checkouts = false` so recursive inotify never exhausts `max_user_watches` on build trees; Linux uses `FsWatcher` for Task Files and harness transcripts.
- **Absent & error states:**
  - Missing/non-directory root at `watch_root`: returns `notify::Error::path_not_found()`.
  - `FSEventStreamCreate == NULL`: reclaims `Box<StreamContext>` and returns `Err`.
  - `FSEventStreamStart == 0`: calls `FSEventStreamInvalidate` + `FSEventStreamRelease` (never `FSEventStreamStop`, per `FSEvents.h`; CoreServices frees `StreamContext` via `release_context`) and returns `Err`.
  - Failed root on checkout status watch: `WatchState::Failed` → `is_checkout_watched` returns `false` → `refresh_due_at` falls back to 3 s polling; warning logged once. Unwanted roots are removed before new roots are added during reconciliation, so freeing a slot at the 512 ceiling lets subsequent reconciles recover.
  - Failed `WatchPaths::checkout` on checkout status watch: cached as `CheckoutWatch::PrepareFailed` (3 s polling, warning logged once) and cleared once the checkout is unheld.
  - Failed root on `TaskFilesWatch`: `WatchState::Failed` sends `Err(notify::Error::generic(...))` once to `Sink::Paths` so `TaskFilesWatch::reading()` returns `Err`. Preparation failures before registration continue to fail synchronously in `watch_checkout_paths`.
  - Failed root on `Sink::Transcripts`: warning logged once; transcript observation continues on its 30 s reconcile interval.
  - Queue overflow (`> 4096` events) or pathless `Flag::Rescan` / backend error: rescans every watch. Scoped FSEvents `MustScanSubDirs` / `UserDropped` / `KernelDropped` / `EventIdsWrapped` rescans only watches whose `WatchPaths::overlaps(path)` matches.

## Boundaries & security

- **Lock discipline (no deadlocks under native stalls):** Native callback on the GCD queue only translates raw C path bytes + flags into `notify::Event` and pushes into `FsEventQueue` (bounded at 4096 entries). `observe-fs` holds no mutex (`Cache::entries`, `FsWatcher::watches`, `FactSlot::entry`, `FsEventQueue::state`) while running `WatchPaths::checkout`, `watch_root`, or `unwatch_root`.
- **Safe FFI boundaries:** Every `unsafe` block carries a `// SAFETY:` justification (`clippy::undocumented_unsafe_blocks = "deny"`). Event paths are decoded via `OsStr::from_bytes(CStr::from_ptr(...).to_bytes())` (never panicking on non-UTF-8 filenames across `extern "C"`), and event flags use bitmask checks (never panicking on unknown future macOS flag bits). `MacOsFsEvents` drops all `FsEventStream`s before calling `dispatch_release`.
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
- Replaced tests in `rust/loopflow-execution/src/observe/fs/tests.rs`:
  - `a_checkout_refreshes_when_a_neighbor_changes_the_native_watch_set` (asserted the old shared-stream rescan behavior) → replaced by isolation and edit-during-churn tests
  - Old assertions in `blocked_backend_leaves_checkout_watches_and_unrelated_reads_responsive` and `a_burst_commits_once_and_keeps_working_when_one_root_fails` that expected an already-installed watch A to rescan when B was added
- Exclusions:
  - Keep `notify = { version = "8", default-features = false, features = ["macos_fsevent"] }` in `rust/loopflow-execution/Cargo.toml` (`notify` unconditionally compiles its `fsevent` module on macOS unless `macos_kqueue` is set; no new crates or `Cargo.toml` changes are needed).
  - Do not change Linux `watch_held_checkouts` (`false`) or `TaskFilesWatch`'s wire DTO (`TaskFilesRevision`).

## Passes

### Pass 1 — Per-root macOS FSEvents backend & `RootWatcher` seam
- Add `rust/loopflow-execution/src/observe/fs/macos.rs` (`#![cfg(target_os = "macos")]` so `scripts/macos_inputs.py` matches it automatically) implementing `MacOsFsEvents` with one serial `dispatch_queue_t`, one `FSEventStream` per canonical root, safe `StreamContext` ownership (`Box::into_raw` + `release_context`), `is_dir()` check, `FSEventStreamCreate` / `FSEventStreamStart` failure reporting, raw-byte `OsStr` path decoding, bitmask flag translation (`HistoryDone` ignored, `MustScanSubDirs | UserDropped | KernelDropped | EventIdsWrapped` → scoped `Flag::Rescan`, `ItemCreated` → `Create(Any)`, others → `Modify(Any)`), and ordered teardown (`streams` dropped before `dispatch_release`).
- Replace `Watcher` + `PathsMut` coupling in `observe/fs.rs` with internal `RootWatcher` (`watch_root`, `unwatch_root`), implemented for `MacOsFsEvents` on macOS and `notify::RecommendedWatcher` on non-macOS.
- Remove `restarted: bool` from `reconcile_watches` and `finish_watches`; remove unwanted roots before adding new roots; add `WatchPaths::overlaps` so scoped `Flag::Rescan` rescans only overlapping watches.

### Pass 2 — Held fact slots as wanted checkout watches (off-thread Git prep)
- Remove `Hold._checkouts`, `Cache::hold_checkout_watches`, `FsWatcher::acquire_checkouts`, `FsWatches::retain_checkout`, `WatchKey`, and `Sink::Checkout { holders }`.
- Add `Cache::held_checkouts(&self) -> HashSet<PathBuf>` from held `FactSlot`s (`slot.is_held()` + `slot.fact.checkout_root()`).
- Store `fs_watcher: Option<Weak<FsWatcher>>` on `Hold`; notify `watcher.wanted_changed()` in `capture_inner` on `0 -> 1` checkout-slot transitions and in `Hold::drop` on `1 -> 0` transitions.
- In `reconcile_watches`, sync `watches.checkouts` against `cache.held_checkouts()`, running `WatchPaths::checkout` unlocked on `observe-fs` for newly held checkouts and re-checking `held_checkouts()` before inserting so transient checkouts never open streams.
- Allow `Cache::new(watch_held_checkouts)` to honor its flag directly (while `PROCESS_CACHE` passes `cfg!(target_os = "macos")`) so fake-backend checkout-watch tests run on both Linux and macOS CI.

### Pass 3 — Isolation tests, CI input coverage, and verification
- Update and add tests in `rust/loopflow-execution/src/observe/fs/tests.rs`:
  - Fake-backend tests (cross-platform):
    - Blocked backend leaves watch registration and unrelated reads responsive; adding C refreshes only C (0 extra refreshes on A).
    - Stream-start failure keeps checkout status on 3 s polling and reports `Err` to Task Files; freeing a root recovers on next reconcile.
    - Subscription re-read (`capture` then drop old `Dependencies`) shares the existing watch with 0 `unwatch_root`/`watch_root` calls and 0 reading-thread `git rev-parse` spawns.
    - Scoped `Flag::Rescan` rescans only overlapping watches; queue overflow rescans all.
  - Native macOS FSEvents tests (`#[cfg(target_os = "macos")]`):
    - Opening and closing 8 neighbor checkouts B1..B8 causes **0** extra `git status` runs and **0** Task Files rescans in A, while an edit in A during churn still arrives in both status and Task Files.
    - Linked worktree observes external `.git/worktrees/<name>` metadata changes in both status and Task Files without neighbor churn rescanning it.
    - Subscription re-read shares the existing native watch; native churn across multiple worktrees leaves `read_once` responsive.
    - Missing-directory root fails `MacOsFsEvents::watch_root` cleanly.
- Add `"observe/fs/macos.rs"` to `test_filesystem_observation_runs_the_native_fixtures` in `python/tests/test_macos_inputs.py`.
- Verify with `cargo fmt --check`, `observe::` unit tests, `task_diff_tests`, `uv run pytest python/tests/test_macos_inputs.py`, `uv run python scripts/check_architecture.py`, and `uv run python scripts/check_repo_rules.py`.
