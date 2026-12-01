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
- `TaskFilesWatch` (`Sink::Paths`) delivery with `routes` unlocked, transcript hint + miss invalidation, overflow collapsing to one full rescan, install failure reaching the listener as `Err` on its next `reading()`, and one reconcile commit for a burst of registrations.
- Native FSEvents: `held_git_fact_reruns_after_checkout_write_and_not_before` (delivery after a write, `next.is_none()` once settled) and a new test: watch A, park, add and remove B in a loop while writing A once; A refreshes.

2. `uv run pytest python/tests/test_macos_inputs.py` — `rust/loopflow-execution/src/observe.rs` routes to `macos-process-test`.

3. Demo: `scripts/benchmarks/server_idle.py` against a local build; `quiet` stays at `0` spawns and every phase is within budget, with `quiet` and `file_edits` `max_threads` raised to `21` for the `observe-fs` thread.

## Source of truth

`rust/loopflow-execution/src/observe.rs`:

- `FsWatchRoutes` (behind `routes`, a leaf mutex) is the wanted-watch set: one `Watch` per registration. It is the only record of what should be watched and whether it is installed.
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
    roots: Vec<PathBuf>,      // what the OS should watch
    prefixes: Vec<PathBuf>,   // how events match, canonical forms included
    sink: Sink,
    installed: bool,          // set by observe-fs; "watched" means this
}
enum Sink {
    Checkout { cache: Weak<Cache>, checkout: PathBuf, holders: usize },
    Transcripts { cache: Weak<Cache>, store: Option<PathBuf> },
    Paths(Arc<Mutex<Box<dyn FnMut(notify::Result<Vec<String>>) + Send>>>),
}
```

`Watch` replaces `CheckoutRoute`, `PathListener` and `TranscriptRoute`. One root-preparation function (checkout, external Git directory via `git::absolute_git_dir` inside `scope(None, ..)`, canonical forms) serves checkouts and Task files; it runs on the caller with no lock held. `FsWatcher.watched_paths` and the `backend` mutex go: the installed-root set is derived from `Watch.roots` and lives on `observe-fs`.

Registration (`acquire_checkout_watch`, `watch_checkout_paths`, `watch_transcripts`) prepares roots, locks `routes`, inserts or bumps `holders`, unlocks, sets `wanted_changed` on the queue and wakes `observe-fs`. Release does the same in reverse. No caller ever calls the OS or waits for it. `Hold.checkouts` records every registration and releases each exactly once.

`is_checkout_watched` reads `installed` under `routes`, before `slot.entry` is taken; `held_due_at(fact, entry, checkout_watched)` is pure. Uninstalled checkouts keep the 3s poll, which is also the fallback for a root that cannot be watched.

### `observe-fs`

Loop: wait on the queue condvar for events, overflow or `wanted_changed`; take them and unlock the queue; route events (below); if `wanted_changed`, reconcile:

1. Lock `routes`, compute wanted roots, unlock.
2. Diff against installed roots; apply all adds and removes in one `paths_mut()` commit (always commit, even after a per-path error, or the stream stays stopped). A per-root `add` error marks that root failed.
3. Lock `routes`; set `installed` per `Watch` (all its roots installed); collect failed `Sink::Paths` callbacks; unlock. Deliver `Err` to those callbacks.
4. If the commit restarted the stream (anything added or removed): mark every installed checkout `dirty` with `hinted_due = Some(now)` and wake `observe-refresh`; send `""` (full rescan) to every installed `Sink::Paths`; `hint_transcript(None, true)`. Transcript roots also call `loopflow_harness::transcript::register_watched_root` here, after install, outside `routes`.

A burst of registrations (Desktop reconnect opening twenty subscriptions) collapses into one commit and one rescan.

### Native callback and routing

- Callback: drop access events; lock queue; if closed or overflowed return; at `FS_EVENT_QUEUE_CAPACITY = 4096` clear events and set `overflowed`; else push; notify; return.
- Routing: lock `routes`, collect actions (path-callback arcs + paths, transcript actions deduplicated by cache, dirty checkouts deduplicated), unlock, then run them. Overflow or `need_rescan()` keeps today's full-rescan semantics: every `Sink::Paths` gets `Ok(vec![""])`, `invalidate_misses(None)` + `hint_transcript(None, true)`, and on macOS `mark_checkout_dirty(None)` per cache.
- `hint_transcript`, `mark_checkout_dirty` and test `refresh_all` clone matching slots under `entries`, drop `entries`, then lock each `slot.entry` alone, and `notify_refresh()` once.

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
- **`watch_checkout_paths` reports an install failure on the next `reading()`, not synchronously** (review question 2, option a). Passed over: (b) let that caller wait for install, which reintroduces a caller waiting on `notify`.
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
- **Root cannot be watched**: its `Watch` stays uninstalled; checkout polls; a Task files listener gets `Err`.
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

### Concept review of the built watcher (`2206fd8f00`)

- **f1 Every open/close re-reads every other checkout** (one FSEvents stream for all roots). Separate outcome; deferred below.
- **f2 Idle benchmark fails its thread budget.** Fix here: Pass 3.
- **f3 `Installed` stays true when events stop** (`observe-fs` stuck or panicked, or `notify` swallowed a stream-start failure). Dropped: none observed. Outcome sentence corrected above to say parked checkouts go quiet if `notify` hangs. A fix, if one is needed later: a slow re-read of parked checkouts, or marking every watch uninstalled when `observe-fs` exits.
- **f4 A failed root is retried, with a restart, on every unrelated registration** (wanted never equals installed). Dropped: failing roots are rare; disappears with f1's per-root streams.
- **f5 `FsWatchRoutes` holds watches, not routes.** Fix here: Pass 3.
- Noted, not acted on: bursts coalesce only while `observe-fs` is busy (no debounce), so a live Desktop reconnect may commit several times; the burst test holds the backend.

### Pass 3: budget and naming (next)

- `scripts/performance-budgets.json`: `server_idle.quiet.max_threads` and `server_idle.file_edits.max_threads` `20` → `21`; the PR description says the extra thread is `observe-fs`. Marked for review: passed over moving the work onto `observe-refresh`, which would delay Task files updates and turn hints behind slow `git`/`gh` (review question 2b).
- `observe.rs`: rename `FsWatchRoutes` / `routes` / `"fs routes"` to `FsWatches` / `watches` / `"fs watches"` (fields, parameters, `expect` messages, `fs_tests.rs`); the inner map is already `.watches`, so name the struct for the set (`FsWatches { by_key }` or similar) rather than writing `watches.lock().watches`. Update the Design section's `routes` wording.
- Check: `cargo test --offline -p loopflow-execution --lib observe::` in the network sandbox; no benchmark rerun needed (budget-only change).

## Deferred findings

- **A watch change touches only its own checkout** (review f1, question 1a recommended: file a Task). Measured cost today: one `git status` per other open checkout and a full rescan of each open Task files page on every Task open and close. Takes a direct FSEvents binding on macOS in place of `notify`, one stream per root on one dispatch queue; `Watch`, `Sink`, the queue and `observe-fs` stay, `restarted` and the re-read-all branch go, and stream-start failures become visible (removes f3's swallowed-failure case and f4). First measurement: macOS per-process stream limits at busy-Machine counts. About this Task's size. Passed over: resuming the one stream from its last event ID, which still restarts every root.
- `notify` 8.2.0 discards stream-start failures inside `FsEventPathsMut::commit`. A reported per-root failure falls back to polling. A failure `notify` suppresses can leave already parked checkouts without events.
