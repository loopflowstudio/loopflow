# LOO-1136: Keep Work responsive while macOS filesystem watches change

## User-visible outcome

Opening a Task, running `lf` or Desktop subscriptions, or watching Task files on macOS stays responsive while checkouts add or remove filesystem watches. Adding or removing a watch never stalls unrelated Work reads (including `welcome` / `Read::MachineSelf` and settings lookups), never yield-spins a CPU core inside `notify::FsEventWatcher::stop`, and still delivers checkout refreshes, transcript hints and miss invalidations, and `TaskFilesWatch` updates — including after a burst overflows the event queue or when a watch cannot be installed.

## Acceptance check

1. Run the focused observation, transcript, and workspace unit tests on macOS (the same command wired into `macos-process-test` in `.github/workflows/macos.yml`):

```bash
uv run python scripts/test_network.py cargo test --offline -p loopflow-execution --lib observe::
```

Expected: exit 0 with every test passing, including:
- The deterministic backend-double tests proving first watch (`0 -> 1`), last unwatch (`1 -> 0`), `is_checkout_watched`, and an unrelated cache read all complete while a matching checkout `FactSlot` is locked and the native callback is active, followed by checkout refresh, `TaskFilesWatch` (`PathListener`) delivery, transcript hint + miss invalidation, bounded-queue overflow recovery, registration-gap recovery, concurrent acquisition sharing, and polling fallback on watch failure.
- The native macOS FSEvents test (`held_git_fact_reruns_after_checkout_write_and_not_before`) proving real FSEvents delivery after a file write and quiet parking (`next.is_none()`) once settled.

2. Verify macOS CI path selection:

```bash
uv run pytest python/tests/test_macos_inputs.py
```

Expected: exit 0, confirming `rust/loopflow-execution/src/observe.rs` routes to `macos-process-test`.

3. Demo check: run `scripts/benchmarks/server_idle.py` against a local build and confirm `quiet` stays at `0` spawns and all phases stay within budget (checking the `+1` `observe-fs` dispatcher thread against `max_threads: 20`).

## Source of truth

`rust/loopflow-execution/src/observe.rs` owns the process-wide observation cache (`Cache`), its single shared filesystem watcher (`FsWatcher`), and its route table (`FsWatchRoutes`).

- `FsWatchRoutes` (behind `SharedFsWatcher.routes`) is the sole truth for which checkouts, transcript roots, and `TaskFilesWatch` path listeners are actively watched.
- `FsWatcher` (behind `SharedFsWatcher.backend`) owns backend path refcounts (`watched_paths`) and serializes calls to the OS backend (`FsWatchBackend`, implemented by `notify::RecommendedWatcher` in production).
- `FsEventQueue` (`Mutex<FsEventQueueState>` + `Condvar`) is the sole handoff between the native backend callback thread and the single `observe-fs` dispatcher thread.

## Root cause and de-risked findings

Verified against `rust/loopflow-execution/src/observe.rs`, `notify` 8.2.0 (`src/fsevent.rs`, `src/inotify.rs`), `scripts/benchmarks/server_idle.py`, `scripts/performance-budgets.json`, and `scratch/incident-server-connections.md`:

1. **Both macOS FSEvents and Linux inotify block `watch`/`unwatch` on callback return.**
   - `notify-8.2.0/src/fsevent.rs:308-347, 570-575, 585-595`: `FsEventWatcher::watch` and `unwatch` call `stop()`, which yield-spins on `CFRunLoopIsWaiting` until `event_handler.handle_event` returns, then joins the FSEvents thread.
   - `notify-8.2.0/src/inotify.rs:547-577`: `INotifyWatcher::watch` and `unwatch` send a command to the event loop thread and block on `rx.recv()`, which also waits for `handle_event` to return.
   - Consequence: the native callback must never acquire `routes`, `Cache.entries`, `FactSlot.entry`, `PathListener` callbacks, or harness transcript locks. It may only acquire a leaf queue mutex, push or collapse to overflow, signal the dispatcher condvar, and return.

2. **Three-way cycle in `observe.rs` + map-wide blast radius.**
   - `observe-refresh` held `slot.entry` while `held_due_at` called `is_checkout_watched` -> `fs_watcher.lock()` -> `routes.lock()` (`observe.rs:628-637, 694-741, 824-832`).
   - A Tokio blocking worker held `fs_watcher.lock()` across `FsWatcher::watch_path` -> `notify::Watcher::watch` (`observe.rs:840-847, 1259-1269, 1349-1366`).
   - The native FSEvents callback ran `dispatch_fs_event` -> `mark_checkout_dirty` (or `hint_transcript`), holding `Cache.entries` while blocking on `slot.entry` (`observe.rs:763-815, 1451-1570`), freezing unrelated `Cache::read` and `derived` lookups across the server.
   - `dispatch_fs_event` also invoked `PathListener.callback` while holding `routes` (`observe.rs:1484-1506`), and watch setup ran `git::absolute_git_dir` (which calls `observe::git`), `canonicalize`, and `loopflow_harness::transcript::register_watched_root` while holding `fs_watcher` (`observe.rs:864-882, 1292, 1344-1365, 1406-1408`).

3. **Registration-gap invalidation vs `server_idle.py` 2.0s warmup.**
   - `FsEventWatcher` uses `kFSEventStreamEventIdSinceNow` (`fsevent.rs:299`), so a write between `Fact::Git::observe` and `watch_path` completion is never delivered by FSEvents.
   - `scripts/benchmarks/server_idle.py:564` sleeps `2.0s` after opening subscriptions before measuring `quiet` (`max_spawns: 0`), while `Fact::Git.interval()` is `3s`.
   - Setting only `entry.dirty = true` on a newly published route would schedule the settling refresh at `checked + 3s` — firing right inside `quiet`. Setting `entry.dirty = true` AND `entry.hinted_due = Some(now)` on initial route publication (`0 -> 1`) runs one immediate settling refresh (~5–20 ms, inside the 2s warmup) while keeping normal filesystem events throttled at `3s` (`max_spawns_per_3s: 1`).

4. **Failed checkout-watch acquisition currently corrupts refcounts.**
   - `capture_inner` (`observe.rs:984-995`) puts every checkout in `Hold.checkouts` even when `acquire_checkout_watch` fails (`!is_dir()` or `watch_path` error). Dropping that `Hold` later calls `release_checkout_watch`, which can decrement another live holder's refcount to `0` and unwatch an active checkout. Returning `bool` from `acquire_checkout_watch` and storing only acquired checkouts in `Hold.checkouts` eliminates this.

5. **Thread-count budget sensitivity.**
   - `scripts/performance-budgets.json:24,30` sets `max_threads: 20` (strict `< 20` in `server_idle.py:451`) for `quiet` and `file_edits`; PR #2051 measured `17–19` threads. The single `observe-fs` dispatcher thread is lazily spawned inside `FsWatcher` (zero threads when watching is unused; 0% CPU parked on `Condvar`), adding `+1` thread when watching is active. Measure `server_idle.py` in Pass 2 before deciding whether any budget adjustment is warranted.

6. **macOS CI gap.**
   - `scripts/macos_inputs.py:86-95` already routes `rust/loopflow-execution/src/observe.rs` to `macos-process-test` via `target_os = "macos"`, but `.github/workflows/macos.yml:173-184` only builds and runs `-p loopflow --lib` (`app_process_tests`, `journal::os_process::`, `server::mobile::tailscale::macos::`), never `-p loopflow-execution --lib observe::`.

## Design

### 1. Strict lock hierarchy (acyclic, depth <= 2)

Split `Cache.fs_watcher` from `OnceLock<Option<Mutex<FsWatcher>>>` into `OnceLock<Option<SharedFsWatcher>>`:

```rust
struct SharedFsWatcher {
    routes: Arc<Mutex<FsWatchRoutes>>,
    backend: Mutex<FsWatcher>,
}
```

Locking rules across all threads:

| Lock | Permitted nested acquisitions | Never acquired while held |
|------|-------------------------------|---------------------------|
| `fs_queue` (`Mutex<FsEventQueueState>`) | None (leaf) | Everything |
| `routes` (`Mutex<FsWatchRoutes>`) | None (leaf) | `backend`, `entries`, `slot.entry`, `PathCallback`, `FOUND`, `WATCHED_ROOTS` |
| `FactSlot.entry` | None (leaf) | `routes`, `backend`, `entries`, `wake` |
| `Cache.wake` | None (leaf) | Everything |
| `Cache.entries` | Non-blocking `slot.entry.try_lock()` only (eviction / `trim_idle_checkouts`) | Blocking `slot.entry.lock()`, `routes`, `backend` |
| `backend` (`Mutex<FsWatcher>`) | Brief `routes` lock (released before `watch`/`unwatch`); native `watch`/`unwatch` waits only on native callback -> `fs_queue` | `entries`, `slot.entry`, `wake`, `git::absolute_git_dir`, `canonicalize`, `register_watched_root`, `PathCallback` |

### 2. Bounded event queue, overflow rescan, and `observe-fs` dispatcher

- Introduce a narrow internal trait `FsWatchBackend: Send` with `watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()>` and `unwatch(&mut self, path: &Path) -> notify::Result<()>`, implemented for `notify::RecommendedWatcher`.
- Default queue capacity: `const FS_EVENT_QUEUE_CAPACITY: usize = 4096;` (parameterized on internal `FsWatcher::with_backend` so tests can trigger overflow deterministically with a small capacity).
- The native callback closure passed to `notify::recommended_watcher` (or test double):
  1. Drops `Ok(ref ev) if ev.kind.is_access()` immediately before locking.
  2. Locks `queue.state`:
     - If `state.closed`, returns immediately.
     - If `state.overflowed`, returns immediately (a full rescan is already pending).
     - If `state.events.len() >= capacity`: clears `state.events`, sets `state.overflowed = true`, wakes `observe-fs`.
     - Else pushes the event and wakes `observe-fs`.
  3. Releases `queue.state` and returns.
- The single `observe-fs` thread loops:
  1. Locks `queue.state`, waits on `Condvar` while `!closed && !overflowed && events.is_empty()`.
  2. If `closed`, breaks immediately (so `FsWatcher::drop` never hangs waiting on teardown work).
  3. If `overflowed`, clears `overflowed` and `events` and yields `QueuedBatch::Rescan`; else `std::mem::take(&mut state.events)` into `QueuedBatch::Events(batch)`.
  4. Releases `queue.state` before any routing, listener callback, or cache invalidation.
- **Shutdown (`Drop for FsWatcher`)**: drops `self.backend` first (stopping the native FSEvents/inotify thread while `fs_queue` is still open and non-blocking), then locks `queue.state` to set `closed = true` and `wake.notify_all()`, then joins the `observe-fs` thread.

### 3. Routing and invalidation outside locks

- `PathListener.callback` becomes `Arc<Mutex<Box<dyn FnMut(notify::Result<Vec<String>>) + Send>>>` (keeping `watch_checkout_paths`'s public signature unchanged).
- `dispatch_fs_event` / `dispatch_rescan`:
  - Locks `routes`, collects `(callback_arc, result)` actions, `TranscriptAction`s (deduplicating `Rescan` by cache pointer), and `dirty_checkouts` (deduplicating by cache/checkout), then **drops `routes`**.
  - Runs path-listener callbacks, transcript miss invalidation + `hint_transcript`, and `mark_checkout_dirty` with `routes` unlocked.
  - On `QueuedBatch::Rescan` (overflow or `ev.need_rescan()`), preserves exact existing full-rescan semantics:
    - Every `PathListener` receives `Ok(vec![String::new()])`.
    - `loopflow_harness::transcript::invalidate_misses(None)` and `cache.hint_transcript(None, true)`.
    - On macOS, `cache.mark_checkout_dirty(None)` for each distinct watched `Cache`.
- `Cache::hint_transcript` and `Cache::mark_checkout_dirty` (and test helper `refresh_all`):
  - Lock `self.entries`, clone matching held `SharedSlot`s into a `Vec`, **drop `self.entries`**, then lock each `slot.entry` one at a time, and call `self.notify_refresh()` after releasing the last slot lock if any matched.

### 4. Refresh scheduling and watch registration

- `Cache::is_checkout_watched(&self, checkout: &Path) -> bool` reads `watcher.routes.lock().checkouts.contains_key(checkout)` directly — never touching `watcher.backend`.
- `held_due_at(fact: &Fact, entry: &Entry, checkout_watched: bool) -> Option<SystemTime>` becomes a pure function taking the boolean read before acquiring `slot.entry` at all three sites in `refresh_due_at`.
  - When `checkout_watched` is `true` for `Fact::Git` / `Fact::CheckoutFiles`: returns `None` if `!entry.dirty`, else `Some(match entry.hinted_due { Some(h) => (entry.checked + fact.interval()).min(h), None => entry.checked + fact.interval() })`.
- Metadata preparation happens outside both `routes` and `backend`, and `git::absolute_git_dir` runs inside `scope(None, ...)` so watcher setup never touches `Cache.entries` or pollutes an enclosing `READING`:
  - `acquire_checkout_watch(&self, checkout: &Path) -> bool`:
    1. Fast path: lock `routes`; if `checkouts.get_mut(checkout)` exists, increment `refcount`, unlock, return `true`.
    2. Outside all locks: verify `checkout.is_dir()`, resolve `checkout.canonicalize()`, resolve external `git::absolute_git_dir` + its canonical path.
    3. Lock `backend`: recheck `routes.checkouts.get_mut(checkout)` (if another thread beat us, increment `refcount`, return `true`); otherwise release `routes`, call `watch_path(checkout)` (on error return `false`, keeping 3s polling fallback), optionally `watch_path(&metadata)`, then lock `routes` and insert `CheckoutRoute { refcount: 1, ... }`.
    4. Release `backend`, then call `mark_checkout_dirty_now(checkout)` (marks held matching slots `dirty = true` + `hinted_due = Some(now)`) and `notify_refresh()`. Return `true`.
  - `release_checkout_watch`: locks `backend`, decrements/removes under `routes`, releases `routes` before `unwatch_path`, releases `backend`, and calls `notify_refresh()` when a route was removed (`1 -> 0`).
  - `watch_checkout_paths` (`add_path_listener`): resolves `git::absolute_git_dir` and canonical paths outside locks before acquiring `backend`, keeps `routes` unlocked across `watch_path` / rollback `unwatch_path`.
  - `watch_transcripts` (`add_transcript_root`): discovers existing harness roots and canonicalizes them outside locks, acquires `backend` only for `watch_path` + route insert, then calls `loopflow_harness::transcript::register_watched_root` after releasing `backend`.

### Choices made for review

- **Immediate settling refresh (`hinted_due = Some(now)`) on newly published checkout routes** (passed over: 3s-throttled `dirty = true`, which would fire inside `server_idle.py`'s `quiet` phase after its 2s warmup; and pre-observe watch installation inside `Cache::read`, which would run `watch` under `Derived` slot locks and complicate panic rollback).
- **Queue capacity of `4096`** (passed over: smaller capacities like `64`–`256` that risk spurious full rescans during `git checkout` / build bursts).
- **Dedicated lazily-spawned `observe-fs` thread** (passed over: dispatching on `observe-refresh`, which would stall `TaskFilesWatch` and transcript hints behind slow `git`/`gh` subprocesses).
- **Cross-platform backend-double tests in addition to macOS checkout-watch tests** (passed over: macOS-only tests, since Linux `inotify` shares the exact same `watch`/`unwatch` callback-blocking hazard for transcripts and `TaskFilesWatch`).

## Affected surfaces and consumers

- `rust/loopflow-execution/src/observe.rs` — core refactor and regression tests.
- `rust/loopflow-execution/src/ops/task/workspace.rs` (`TaskFilesWatch` via `watch_checkout_paths`) — signature unchanged; benefits from `routes`-unlocked callback delivery and overflow full-rescan (`""`).
- `rust/loopflow-execution/src/transcript/watch.rs` (`watch_transcripts`, `hint_transcript`) — signature unchanged; preserves miss invalidation and `TURN_HINTED` / `TURN_RECONCILE` semantics.
- `.github/workflows/macos.yml` (`macos-process-test` on `macos-15` and `macos-26`) — builds and runs `cargo test --offline -p loopflow-execution --lib observe::`.
- `.github/CI.md` — documents macOS observation filesystem watch coverage under `macos-process-test`.
- `python/tests/test_macos_inputs.py` — pins that `rust/loopflow-execution/src/observe.rs` selects `macos-process-test`.

No wire types, DTOs, SQLite tables/migrations, CLI flags, or Swift sources change.

## Absent and error states

- **Watcher startup fails (`FsWatcher::new()` returns `Err`)**: `Cache.fs_watcher` caches `None`; `is_checkout_watched` returns `false`, checkouts fall back to 3s polling, `watch_checkout_paths` returns its existing error, and `watch_transcripts` returns an empty guard (relying on `TURN_RECONCILE`).
- **Checkout missing or `watch_path` fails**: `acquire_checkout_watch` returns `false`, `Hold.checkouts` omits it, and the checkout stays on 3s polling without affecting any other holder's refcount.
- **External `.git` metadata dir unavailable or unwatchable**: `acquire_checkout_watch` still watches the checkout working tree; `add_path_listener` rolls back the checkout watch and returns the error (matching existing behavior).
- **Queue overflow**: pending events are atomically replaced by one full-rescan marker; checkout dirty, transcript miss invalidation + full hint, and `TaskFilesWatch` `""` full-rescan all fire once the consumer unblocks, and normal per-path delivery resumes on subsequent events.
- **Backend `Err(error)` event**: propagated to `PathListener` callbacks (`TaskFilesWatch` surfaces the error on next `reading()`) and triggers full rescan for transcripts and checkouts, matching existing behavior.
- **`Cache` already dropped when dispatcher runs**: `Weak<Cache>::upgrade()` returns `None` and the dispatcher skips cache work cleanly.

## Operational boundary

- Native backend callback does O(1) work under one leaf mutex (`fs_queue`) with zero blocking I/O, zero subprocesses, and zero application locks.
- Queue memory is bounded by `FS_EVENT_QUEUE_CAPACITY` (4096 events); sustained storms collapse to O(1) memory (`overflowed = true`).
- Steady-state idle macOS server does zero periodic `git` spawns (`next.is_none()` once settled) and 0% CPU on the parked `observe-fs` thread.
- `scripts/benchmarks/server_idle.py` thread-count budget (`max_threads: 20` on `quiet`/`file_edits`) must be measured with the `+1` `observe-fs` thread.

## Security and privacy

No auth, credentials, secrets, telemetry, outbound network, mobile/Tailscale server auth, or release publishing paths are touched. `lf security-review` is not required.

## Exclusions

- Server connection admission / bounded `welcome()` handshake / `Listed` permit lifecycle (separate Task, LOO-1137).
- Installation Work readiness probe and supervisor replacement (incident proposal 3).
- Operator stall diagnostics, `require_server` error propagation, and WAL monitoring (incident proposal 4).
- Adding recursive checkout watches on Linux (`inotify` descriptor limits keep checkout watches macOS-only).

## What goes

- Direct synchronous `dispatch_fs_event` invocation from the `notify::recommended_watcher` closure in `rust/loopflow-execution/src/observe.rs`.
- `Cache::is_checkout_watched` acquiring `fs_watcher` (`Mutex<FsWatcher>`) and `held_due_at` querying watch membership while `slot.entry` is locked.
- Holding `Cache.entries` across `slot.entry.lock()` in `hint_transcript`, `mark_checkout_dirty`, and `refresh_all`.
- Holding `routes` across `PathListener.callback` invocation.
- Holding `fs_watcher` across `git::absolute_git_dir`, `canonicalize`, and `register_watched_root`.
- Unconditional inclusion of failed checkout acquisitions in `Hold.checkouts`.

All existing behavior survives: `Fact::Git` / `Fact::CheckoutFiles` 3s edit throttling and quiet parking on macOS, 3s polling fallback when unwatched or on Linux, `TaskFilesWatch` working-tree + `.git` + `scratch/` classification and full-rescan on `""`, transcript `TURN_HINTED` / `TURN_RECONCILE` and miss-cache invalidation, and `FsWatcher` lazy initialization.

## Passes

### Pass 1: Decouple watcher delivery, fix lock ordering, and prove with deterministic + native tests

- Implement `FsWatchBackend`, `SharedFsWatcher`, `FsEventQueue`, `observe-fs` dispatcher with ordered `Drop`, unlocked `PathListener` delivery, map-free `hint_transcript` / `mark_checkout_dirty`, `held_due_at(..., checkout_watched)`, lock-free metadata preparation, concurrent `acquire_checkout` recheck + exact `Hold.checkouts` refcounting, and immediate post-publication settling invalidation in `rust/loopflow-execution/src/observe.rs`.
- Add deterministic backend-double tests covering:
  1. First watch (`0 -> 1`) and last unwatch (`1 -> 0`) waiting on callback return while a matching checkout `Fact::Git` slot is locked — asserting both watch transitions, `is_checkout_watched`, and an unrelated `Cache::read` / `derived` complete before releasing the slot, then verifying checkout refresh after release.
  2. `TaskFilesWatch` (`PathListener`) relative working-tree + external `.git` path delivery (asserting `routes` is unlocked during callback) and transcript hint + miss-cache invalidation.
  3. Bounded queue overflow collapsing atomically into one full rescan across checkouts, `PathListener`, and transcripts, followed by resumed per-path delivery.
  4. Watch installation failure falling back to 3s polling without corrupting other holders' refcounts, concurrent cold checkout acquisition sharing one backend watch, and registration-gap write recovery before parking quietly.
  5. Cross-platform (Linux + macOS) deterministic backend-double test exercising `PathListener`, `TranscriptRoute`, callback-independent `watch`/`unwatch`, and overflow recovery.
- Update `held_git_fact_reruns_after_checkout_write_and_not_before` to settle the post-publication pass once, then verify quiet parking (`next.is_none()`) and real macOS FSEvents delivery on write.
- Done when: `cargo test -p loopflow-execution --lib observe::`, `transcript::watch::`, and `ops::task::workspace::` all pass locally on macOS.

### Pass 2: Wire macOS CI coverage and verify idle budgets

- Add build + offline execution of `cargo test -p loopflow-execution --lib observe::` under `scripts/test_network.py` to `macos-process-test` in `.github/workflows/macos.yml`.
- Update `.github/CI.md` for `macos-process-test` and add a test case in `python/tests/test_macos_inputs.py` verifying `rust/loopflow-execution/src/observe.rs` selects `macos-process-test`.
- Run `cargo fmt --all -- --check`, `cargo clippy -p loopflow-execution --all-targets -- -D warnings`, `uv run pytest python/tests/test_macos_inputs.py`, and `scripts/benchmarks/server_idle.py` (recording thread counts and verifying `quiet` `max_spawns == 0`).
- Done when: all focused Rust/Python checks pass, macOS CI runs both the deterministic regression and native FSEvents tests on `macos-15` and `macos-26`, and `server_idle.py` confirms idle behavior stays within budget.
