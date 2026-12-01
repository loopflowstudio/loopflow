# LOO-1136: Keep Work responsive while macOS filesystem watches change

## User-visible outcome

Opening a Task, running `lf` or Desktop subscriptions, or watching Task files on macOS stays responsive while checkouts add or remove filesystem watches. Adding or removing a watch never stalls a Work read (including `welcome` / `Read::MachineSelf` and settings lookups), never yield-spins a serving thread inside `notify::FsEventWatcher::stop`, and still delivers checkout refreshes (for the opened checkout and every other watched one), transcript hints and miss invalidations, and `TaskFilesWatch` updates — including after a burst overflows the event queue and when a watch cannot be installed. If `notify` itself hangs, reads and subscriptions keep answering and new watches fall back to polling; checkouts already parked stop hearing events (accepted, see Absent and error states).

## Acceptance check

1. Focused observation tests on macOS (the command wired into `macos-process-test`):

```bash
uv run python scripts/test_network.py cargo test --offline -p loopflow-execution --lib observe::
```

Expected: exit 0, including:
- Backend-double tests: registering and releasing a checkout watch, `is_checkout_watched`, and an unrelated `Cache::read` / `derived` all return while the double's `watch` is blocked forever and a matching `Fact::Git` slot is locked; the checkout keeps 3s polling until installed; after install it and every other watched checkout refresh once and park.
- `TaskFilesWatch` (`Sink::Paths`) delivery with `watches` unlocked, transcript hint + miss invalidation, overflow collapsing to one full rescan, an unpreparable root refused by `watch_checkout_paths` at open, an install failure after preparation reaching the listener as `Err` on its next `reading()`, and one reconcile commit for a burst of registrations.
- Native FSEvents: `held_git_fact_reruns_after_checkout_write_and_not_before` (delivery after a write, `next.is_none()` once settled) and a new test: watch A, park, add and remove B in a loop while writing A once; A refreshes.

2. `uv run pytest python/tests/test_macos_inputs.py` — `rust/loopflow-execution/src/observe.rs` routes to `macos-process-test`.

3. Demo: `scripts/benchmarks/server_idle.py` against a local build; `quiet` stays at `0` spawns and every phase is within budget, with `quiet` and `file_edits` `max_threads` raised to `21` for the `observe-fs` thread.

## Source of truth

`rust/loopflow-execution/src/observe.rs`:

- `FsWatches` (behind `watches`, a leaf mutex) stores wanted watches by `WatchKey`. Checkout holders share a `Watch`; each transcript or Task files registration has its own. Each `Watch` records its installation state.
- `observe-fs` is the only thread that calls the OS backend (`notify::Watcher`, `notify::RecommendedWatcher` in production). It owns the backend and installed-root set outright.
- `FsEventQueue` (`Mutex<FsEventQueueState>` + `Condvar`) is the only handoff from the native callback to `observe-fs`, carrying events and "wanted set changed".

## Root cause (verified)

Against `observe.rs` at `6c2560bd0f` (#2051), `notify` 8.2.0, `scripts/benchmarks/server_idle.py`, `scripts/performance-budgets.json` and `scratch/incident-server-connections.md`:

1. **`watch`/`unwatch` wait for the event callback to return.** `notify-8.2.0/src/fsevent.rs:308-347, 570-595`: `watch`/`unwatch` call `stop()`, which yield-spins on `CFRunLoopIsWaiting` until `handle_event` returns, then joins the FSEvents thread. `inotify.rs:547-577` blocks on `rx.recv()` the same way. The native callback may therefore take only the leaf queue mutex.
2. **The Dec 1 cycle.** `observe-refresh` held `slot.entry` → `is_checkout_watched` → `fs_watcher` → `routes` (`observe.rs:628-637, 694-741, 824-832`); a blocking worker held `fs_watcher` across `notify::Watcher::watch` (`840-847, 1259-1269, 1349-1366`); the FSEvents callback ran `dispatch_fs_event` → `mark_checkout_dirty` holding `Cache.entries` while blocking on `slot.entry` (`763-815, 1451-1570`), freezing every `Cache::read` and `derived`. `dispatch_fs_event` also ran `PathListener.callback` under `routes`, and watch setup ran `git::absolute_git_dir`, `canonicalize` and `register_watched_root` under `fs_watcher` (`864-882, 1292, 1344-1365, 1406-1408`).
3. **Every stream restart loses events for every watched checkout.** `fsevent.rs:299` starts streams at `kFSEventStreamEventIdSinceNow`; `watch_inner` (`fsevent.rs:308-322`) stops the whole stream, appends, runs a new one. A write to checkout A while B's watch is added is never reported; A is clean and watched, so after #2051 it has no next refresh. Established from source, not a run; the new native test settles it.
4. **Failed acquisitions corrupt refcounts today.** `capture_inner` (`observe.rs:984-995`) records every checkout in `Hold.checkouts` even when `acquire_checkout_watch` failed; dropping the `Hold` decrements another holder's count. Gone by construction below: a `Hold` releases exactly the registration it made.
5. **Idle benchmark timing.** `server_idle.py:564` warms up `2.0s` before `quiet` (`max_spawns: 0`); `Fact::Git.interval()` is `3s`. A settling refresh scheduled at `checked + 3s` lands inside `quiet`; it must be scheduled `now` (`hinted_due = Some(now)`).
6. **Threads.** `performance-budgets.json:24,30`: `max_threads: 20` (strict `<`); #2051 measured 17–19. `observe-fs` adds one lazily spawned thread.
7. **macOS CI gap.** `scripts/macos_inputs.py:86-95` routes `observe.rs` to `macos-process-test`, but `.github/workflows/macos.yml:173-184` never runs `-p loopflow-execution --lib observe::`.

## Design

Recommended by the concept review (`scratch/concept-review.html`, findings f1–f4) and taken in this headless run; marked for review below. Replaces the earlier per-caller `backend` mutex design.

### Wanted watches are data

```rust
struct Watch {
    paths: WatchPaths,        // checkout and optional Git directory, original and resolved paths
    sink: Sink,
    state: WatchState,        // Pending, Installed, or Failed
}
enum Sink {
    Checkout { holders: usize },
    Transcripts { store: Option<PathBuf> },
    Paths(PathCallback),
}
```

`Watch` replaces `CheckoutRoute`, `PathListener` and `TranscriptRoute`. One root-preparation function (checkout, external Git directory via `git::absolute_git_dir` inside `scope(None, ..)`, canonical forms) serves checkouts and Task files; it runs on the caller with no lock held. `FsWatcher.watched_paths` and the `backend` mutex go: the installed-root set is derived from `Watch.roots` and lives on `observe-fs`.

Registration (`acquire_checkouts`, `watch_checkout_paths`, `watch_transcripts`) locks `watches` to insert a prepared watch or bump `holders`, then sets `wanted_changed` on the queue and wakes `observe-fs` when the set grows. Release wakes the worker when the set shrinks. `FsWatchGuard` records the keys it acquired and releases them on drop.

`is_checkout_watched` checks for `WatchState::Installed` under `watches` before `slot.entry` is taken. `held_due_at(fact, entry, checkout_watched)` is pure. Uninstalled checkouts keep the 3s poll, which also covers roots that cannot be watched.

### `observe-fs`

Loop: wait on the queue condvar for events, overflow or `wanted_changed`; take them and unlock the queue; route events (below); if `wanted_changed`, reconcile:

1. Lock `watches`, compute wanted roots, unlock.
2. Diff against installed roots; apply all adds and removes in one `paths_mut()` commit (always commit, even after a per-path error, or the stream stays stopped). A per-root `add` error marks that root failed.
3. Lock `watches` and update each `Watch` state. A watch is installed when all its roots are installed. Collect failed `Sink::Paths` callbacks and release the lock before delivering `Err`.
4. If the commit restarted the stream, mark every installed checkout `dirty` with `hinted_due = Some(now)` and wake `observe-refresh`. Send `""` (full rescan) to every installed `Sink::Paths` and call `hint_transcripts(None, true)`. Call `loopflow_harness::transcript::register_watched_root` for roots newly installed, outside `watches`.

Registrations queued before `observe-fs` takes the next batch share one commit and one rescan.

### Native callback and routing

- Callback: drop access events; lock queue; if closed or overflowed return; at `FS_EVENT_QUEUE_CAPACITY = 4096` clear events and set `overflowed`; else push; notify; return.
- Routing locks `watches` to collect path callbacks, transcript actions and dirty checkout keys, then delivers them after releasing the lock. On overflow or `need_rescan()`, every `Sink::Paths` gets `Ok(vec![""])`, transcript misses are invalidated, and all watched checkouts are marked dirty.
- `hint_transcripts`, `mark_checkouts_dirty` and test `refresh_all` clone matching slots under `entries`, release `entries`, lock each `slot.entry` alone, and call `notify_refresh()` once.

### Locks after the change

| Lock | May take while held |
|------|---------------------|
| queue (`Mutex<FsEventQueueState>`) | nothing |
| `watches` (`FsWatches`) | nothing |
| `FactSlot.entry` | nothing |
| `Cache.wake` | nothing |
| `Cache.entries` | `slot.entry.try_lock()` only (eviction, `trim_idle_checkouts`) |

The OS backend is called only by `observe-fs` with no lock held.

### Shutdown

`Drop for FsWatcher`: set `closed` on the queue and notify; `observe-fs` drops the backend on its own thread (stopping the native thread while the queue still accepts and returns) and exits; join it. A `notify` hang in drop would hang the join; process exit is the only drop site in production, so accept it.

### Choices made for review

- **Install on `observe-fs`, not on the caller** (concept review f1). Passed over: the earlier plan's `backend` mutex taken by each caller, because a hang inside `notify` would again block every Task open behind it, and it needed a six-row lock table plus prepare/recheck/rollback in four functions.
- **Restarting commit re-reads every watched checkout once, immediately** (review question 1, option a: "Look at each of them once, within 3 seconds"). Scheduled `now` rather than `checked + 3s` so settling stays inside `server_idle.py`'s 2s warmup. Passed over: (b) leave others stale until their next write. Cost: one `git` run per other open checkout per Task open/close burst; measured in Pass 2. Option (c), resume-from-event-ID, is deferred below.
- **`watch_checkout_paths` refuses a root it cannot canonicalise (or, on macOS, a non-UTF-8 one) at open; only an OS-side install failure arrives on the next `reading()`** (review f2 at `ef72251844`). Passed over: letting that caller wait for install, which reintroduces a caller waiting on `notify`; fixing Desktop's retry reset instead.
- **Queue capacity `4096`**. Passed over: 64–256, which risk spurious full rescans during `git checkout` or build bursts.
- **Dedicated lazily spawned `observe-fs` thread**. Passed over: routing on `observe-refresh`, which would stall Task files and transcript hints behind slow `git`/`gh`.

## Affected surfaces

- `rust/loopflow-execution/src/observe.rs` — the change and its tests.
- `rust/loopflow-execution/src/ops/task/workspace.rs` (`TaskFilesWatch` via `watch_checkout_paths`) — signature unchanged; install errors now arrive through the callback.
- `rust/loopflow-execution/src/transcript/watch.rs` — signature unchanged; `TURN_HINTED` / `TURN_RECONCILE` and miss invalidation kept.
- `.github/workflows/macos.yml`, `.github/CI.md`, `python/tests/test_macos_inputs.py` — macOS coverage.

No wire types, DTOs, migrations, CLI flags or Swift sources change.

## Absent and error states

- **Worker spawn fails**: `Cache.fs_watcher` caches `None`; checkouts poll every 3s; `watch_checkout_paths` returns an error; `watch_transcripts` returns an empty guard. **Native backend startup fails**: the worker reports it through the install error path.
- **Root cannot be watched**: refused while preparing on the caller (Pass 4): a Task files open returns `Err` before any frame; a checkout is not registered and polls. A root deleted between preparation and `add` leaves its `Watch` `Failed`; a Task files listener gets `Err` on its next `reading()`.
- **`notify` hangs**: `observe-fs` stops; new watches never install and poll; reads and subscriptions keep answering. Already-parked checkouts stop hearing events — the one loss. A stall shows as the queue never draining.
- **Queue overflow**: one full rescan, then per-path delivery resumes.
- **Backend `Err` event**: to `Sink::Paths` callbacks, full rescan for transcripts and checkouts, as today.
- **`Cache` dropped**: `Weak::upgrade` fails; skip.

## Exclusions

- Server connection admission / bounded `welcome()` / `Listed` permits (LOO-1137).
- Installation Work readiness probe and supervisor replacement (incident proposal 3).
- Operator stall diagnostics, `require_server` errors, WAL monitoring (incident proposal 4).
- Recursive checkout watches on Linux (`inotify` descriptor limits keep checkout watches macOS-only).

## What goes

- `FsWatcher.watched_paths`, the `Mutex<FsWatcher>` around the backend, and `watch_path` / `unwatch_path` calls from any thread but `observe-fs`.
- `CheckoutRoute`, `PathListener`, `TranscriptRoute` and their three registration/rollback paths, replaced by `Watch` + `Sink`.
- Synchronous `dispatch_fs_event` from the `notify` closure.
- `is_checkout_watched` taking `fs_watcher`; `held_due_at` asking for watch state under `slot.entry`.
- `Cache.entries` held across `slot.entry.lock()` in `hint_transcript`, `mark_checkout_dirty`, `refresh_all`.
- `routes` held across a listener callback.

Kept: `Fact::Git` / `Fact::CheckoutFiles` 3s edit throttle and quiet parking on macOS, 3s polling when uninstalled or on Linux, `TaskFilesWatch` working-tree + `.git` + `scratch/` classification and `""` full rescan, transcript hints and miss invalidation, lazy watcher start.

## Passes

- Pass 1 landed in `8fd48c203`. All 28 focused tests passed in the macOS network sandbox, including native checkout watch churn and one Git refresh per checkout in a batched restart.
- Pass 2 landed in `9ce40f28d` (macOS CI) and `030323312d` (measurements). `observe::` runs in the network sandbox on macOS 15 and 26; all 38 routing tests, formatting, Ruff and actionlint passed. On macOS 26.7.4, two `server_idle.py target/debug/lf --seconds 12` runs recorded zero quiet spawns and store opens, and `quiet` reached 20 threads against the strict `< 20` limit in both (17–19 before the branch). A Git Trace2 probe opened and canceled one `task.get` subscription with 1, 4 and 8 other Task subscriptions open: one `git status --porcelain` per other checkout on open and again on close; quiet baselines ran none. Results under `target/loo-1136-*`; built with `LOOPFLOW_MIGRATION_ORDER="$PWD/target/loo-1136-migration-order.txt"` for base `10f43f1432`.
- Pass 3 named the watch set `FsWatches` and raised the strict `quiet` and `file_edits` thread limits to `< 21` for `observe-fs`. All 24 `observe::` tests and 38 macOS routing tests passed. Both recorded benchmark runs passed all five phases when checked against the updated budgets. Include the extra `observe-fs` thread in the PR description.

### Concept review at `ef72251844` (`scratch/concept-review.html`, commit `7f6707de0c`)

Earlier findings settled: `FsWatches` naming and the `< 21` thread limit are built; f3 (`Installed` stays true when events stop) and f4 (failed root retried on every registration) stay dropped as recorded in the Pass 3 realign — f4 mostly disappears with Pass 4.

- **f1 One stream for every root.** Unchanged; deferred below. Task not filed yet.
- **f2 An unwatchable Task files root retries every second.** Read from code, not run. The first frame goes out before `observe-fs` tries the install; the `Err` ends the subscription after it; Desktop resets its retry pause on any frame, so it resubscribes every second, and each attempt registers and releases a root (two commits, two re-reads of every open checkout). Before the branch the failure came at open and the pause grew to 30s. In scope: Pass 4.
- **f3 Checkout holding is counted twice** (`FactSlot.holders` and `Sink::Checkout { holders }`). Deferred into f1's Task, which rewrites the reconciler.
- **f4 Watch liveness.** Same as the earlier f3; dropped.
- **Thread limit 21** checked against recorded runs by arithmetic, not rerun (review question 2). Pass 4 reruns the benchmark once.

### Pass 4 (next): refuse unwatchable roots at open

Recommended by review f2 and taken headless; marked for review. Passed over: fixing the retry reset in Desktop (two clients, the restarts remain) and making the caller wait for install (a caller waits on `notify` again).

- `WatchPath::new` returns the `canonicalize` error instead of falling back to the raw path, and on macOS refuses a non-UTF-8 resolved path (the check moves out of `reconcile_watches`). `WatchPaths::root` / `checkout` propagate it.
- `watch_checkout_paths` returns that error, so a Task files open fails before any frame, as before the branch, with no OS call on the caller. A checkout whose roots cannot be prepared is not registered and keeps the 3s poll; transcripts skip the root.
- What reaches `observe-fs` as a failure is only a root deleted between preparation and `add`; keep `WatchState::Failed` and its `Err` delivery for that race (collapsing it is optional cleanup, not required).
- Test: `watch_checkout_paths` on a checkout whose Git dir resolves but whose root cannot be canonicalised (or a missing path) returns `Err` without registering a watch, and `observe-fs` commits nothing.
- Rerun `scripts/benchmarks/server_idle.py target/debug/lf --seconds 12` once and record the thread counts against the `< 21` limits.
- Update the `watch_checkout_paths` doc comment and `scratch/questions.md` question 3.

Teaches: whether any remaining `Err`-after-first-frame path exists outside the deletion race.

## Deferred findings

- **A watch change touches only its own checkout** (review f1, question 1a recommended: file a Task; not filed yet). Also takes review f3 at `ef72251844`: derive wanted checkouts from held `FactSlot`s grouped by `checkout_root()`, dropping `acquire_checkouts`, `Sink::Checkout { holders }` and `Hold._checkouts`, and moving `git rev-parse --absolute-git-dir` onto `observe-fs`. Measured cost today: one `git status` per other open checkout and a full rescan of each open Task files page on every Task open and close. Takes a direct FSEvents binding on macOS in place of `notify`, one stream per root on one dispatch queue; `Watch`, `Sink`, the queue and `observe-fs` stay, `restarted` and the re-read-all branch go, and stream-start failures become visible (removes f3's swallowed-failure case and f4). First measurement: macOS per-process stream limits at busy-Machine counts. About this Task's size. Passed over: resuming the one stream from its last event ID, which still restarts every root.
- `notify` 8.2.0 discards stream-start failures inside `FsEventPathsMut::commit`. A reported per-root failure falls back to polling. A failure `notify` suppresses can leave already parked checkouts without events.
