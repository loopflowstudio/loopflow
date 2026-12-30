# LOO-1140: Keep Task Files stable when its filesystem watch is unavailable

## Outcome & demo

Open Task Files subscriptions stay steady when watch installation fails or stalls, and recover automatically when a recorded checkout appears or returns on disk without a SQLite planning write:

1. **No initial flicker or retry tree-walk storm:** When a checkout's filesystem watch is refused (e.g., Linux `inotify` watch limit or unreadable subdirectory, or macOS stream refusal) or stalls past its bounded install wait (`2s`), the first `workspace.files.watch` reading reports a steady `unavailable` frame (`body: null`) with zero preceding good frames. Retries keep exponential backoff (`1s` doubling to `60s`, matching `read_stream.rs`) and emit no duplicate frames while the refusal persists; both direct and relayed subscriptions recover cleanly with a good frame once the watch succeeds.
2. **Unrelated Work reads stay responsive under a stalled watcher:** Waiting for watch installation in `Producer::files` is async and holds no `observe::Cache` lock, no `Materializing` permit, and no Tokio blocking thread. Even with `max_blocking_threads(2)`, unrelated Work reads (`WorkShow`, `SessionInventory`, `MachineStateGet`) complete immediately while `observe-fs` is blocked in `watch_root`.
3. **Checkout recovery without a planning write:** When a live Workspace's checkout is missing at open or moved aside/removed while open, the subscription emits `checkout: null` and checks `recorded_path/.git` once per second (stat-only, zero SQLite queries, zero subprocesses, zero polling when watched or when the Workspace ends). When the checkout appears or returns, the subscription re-installs its watch, emits a fresh `TaskFilesRevision`, stops polling, and delivers subsequent edits. Replacing a checkout in place (new `(dev, ino)` on checkout or `.git`) also replaces the watch.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::task::workspace:: < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib observe::fs::tests:: < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib server::subscriptions::tests:: < /dev/null
```

Proving:
- Initial refusal and retry backoff on both direct and relayed `workspace.files.watch` subscriptions (zero good frames on refusal/retry, recovery and live edit once refusal clears).
- Stalled `watch_root` completes unrelated Work reads before the bounded wait expires, emits `unavailable` at the bound, and transitions to live when unstalled.
- Removing/moving aside a checkout emits `checkout: null`; restoring it without any planning write emits `checkout: Some(path)` and delivers a subsequent file edit (plus the checkout-missing-at-open case).
- On Linux CI (`#[cfg(target_os = "linux")]`), an unreadable subdirectory (`chmod 000`) inside a prepared checkout triggers real `inotify` refusal, produces a steady `unavailable` reading with zero good frames, and recovers to deliver edits after `chmod 755`.

## Noun inventory

| Noun | Disposition | Reason / behavior |
|---|---|---|
| `TaskFilesRevision` | `survives` | Wire DTO for `workspace.files.watch`; unchanged schema and round-trip fixtures. |
| `TaskFilesWatch` | `survives` | Owns workspace record tracking, checkout identity, watch registration, and scratch/tree invalidation. Reshaped to expose non-blocking `poll_reading()` (with `reading()` retaining bounded sync wait for direct callers). |
| `CheckoutWatch` | `survives` | Holds one `FsWatchGuard`, pending path/error state, checkout `(dev, ino)` identity, and whether its initial reading has been committed. |
| `PendingPaths` | `survives` | Shared callback buffer between `observe-fs` and `TaskFilesWatch`; absorbs `InstallState` (`Pending` / `Installed` / `Failed(String)`) under its existing mutex + `Condvar` so there is no second lock or separate channel. |
| `WatchState` (`observe/fs.rs`) | `survives` | Existing `Pending` / `Installed` / `Failed` state on `FsWatcher`; enforced in `route_fs_events` so non-`Installed` watches never receive premature path events before `finish_watches` delivers their verdict. |
| `Producer::files` (`subscriptions.rs`) | `survives` | Serves `workspace.files.watch`. Absorbs async bounded install wait (`2s`), in-stream `unavailable` frames with `1s..60s` exponential backoff, and stat-only missing-checkout poll (`1s`). |
| `Producer::on_machine` / `Producer::peer` | `survives` | Unchanged relay path. Because a peer's `Producer::files` now emits in-stream `unavailable` frames and keeps the subscription open across watch refusals, the relay forwards one steady `unavailable` frame without 5s SSH reconnect storms. |
| Separate ancestor-directory watcher | `deleted` (rejected) | Recursive `inotify` on a parent directory (e.g., `~/.lf/workspaces/...`) would watch sibling worktrees and exhaust watch limits, and breaks when multiple ancestors disappear. Stat-only `1s` polling when a live checkout is absent is simpler and cross-platform. |
| Separate `TaskFilesBackoff` / retry daemon | `collapsed` | Collapsed into local loop state (`failures: u32` + `retry_delay`) inside `Producer::files`, matching `read_stream::Reader`. |

Migration-only pieces: none (no SQLite tables, columns, migrations, or wire DTO changes).

## Source of truth & affected surfaces

- **Canonical records & APIs:**
  - Workspace liveness and checkout path: SQLite `workspaces` table (`SqliteStore::live_workspace`), observed via `TaskFilesWatch` and planning store revisions (`wait_planning_change`).
  - Filesystem watch state: shared `observe::Cache` -> `FsWatcher` (`observe-fs` thread), `MacOsFsEvents` (macOS) and `notify::RecommendedWatcher` (`inotify` on Linux).
  - Subscription wire shape: `SubscriptionFrame<TaskFilesRevision>` over `workspace.files.watch` (no wire changes).
- **Consumers (all verified against HEAD):**
  - **Desktop `WorkFilesTreeStore` / `WorkFilesView`** (`swift/LoopflowMac/Work/WorkFilesView.swift`, `LiveWorkTransport.swift`): maps `frame.unavailable` to `.unavailable`, sets `tree.failure` without calling `refresh()`, and refreshes open directories only on recovery to `.available`. No Swift changes required.
  - **Mobile `WorkFilesTree`** (`swift/LoopflowMobile/WorkFilesTree.swift`): maps `reading.body == nil` to `unavailable` without calling `reload()`, keeps the loop open, and reloads on recovery. No Swift changes required.
  - **Review `PageReader`** (`swift/Loopflow/Views/PageReader.swift`): skips `frame.body == nil` and stays subscribed; automatically resumes live reloads on recovery (previously killed permanently by a terminal `ServerMessage::Error`).
  - **Relayed server subscriptions** (`Producer::on_machine` -> `PeerSubscription` -> peer's `Producer::files`): forwards `unavailable` frames directly on the existing pipe; deduplicates identical frames in `Delivery::deliver`.
- **Absent / error states:**
  - Workspace missing (`NotFound`) or unbound (`Invalid`) at `open`: fails immediately with `ServerMessage::Error` before `ready = true` (unchanged).
  - Workspace live, checkout `.git` absent on disk (missing at open or moved aside): `Reading { unavailable: null, body: { checkout: null, revision: null, scratch_files: [] } }`, with stat-only `1s` polling until `.git` appears or the Workspace ends.
  - Workspace ended or rebound away in SQLite: `Reading { unavailable: null, body: { checkout: null, revision: null, scratch_files: [] } }`, with **zero** polling.
  - Watch preparation or backend installation refused (`ENOSPC`, `EACCES`, `FSEventStreamStart`, etc.), or runtime watch error: drops failed watch guard, emits `Reading { unavailable: "<reason>", body: null }`, retries with `1s..60s` exponential backoff.
  - Watch installation stalls past `2s` bound: keeps watch registered (`Pending`), emits `Reading { unavailable: "filesystem watch did not start in time", body: null }`, and immediately promotes to live if `observe-fs` later finishes installing (or transitions to the real OS error if it fails).
  - Non-`Unavailable` errors (e.g., store skew): terminate the subscription with `ServerMessage::Error` verbatim.

## Boundaries & security

- **Latency & responsiveness bounds:**
  - `WATCH_INSTALL_WAIT = 2s`: well under Desktop's `ServerLink.baselineDeadline` (`15s`) and `PeerSubscription` `READ_TIME` (`45s`), so a stalled watcher never recycles the client's `ServerLink` connection.
  - Async wait in `Producer::files` holds 0 Tokio blocking threads, 0 `Materializing` permits, and 0 `observe::Cache` / `FsWatches` locks.
  - `RETRY_BASE = 1s`, doubling up to `RETRY_CAP = 60s` (identical to `read_stream.rs`). Unrelated SQLite planning writes do not reset or bypass backoff when the Workspace's recorded checkout path is unchanged; joining siblings receive the held `unavailable` frame immediately without triggering an extra watch attempt; explicit `Mark` checkpoints probe once without resetting backoff on failure.
  - `CHECKOUT_POLL_INTERVAL = 1s`: active only while `failures == 0` and a live recorded Workspace's checkout is missing on disk. Runs a single `path.join(".git").exists()` stat (~2µs) with 0 SQLite queries, 0 subprocesses, and 0 extra threads. When watched or ended, polling is completely off (preserving `scripts/performance-budgets.json` `server_idle` budgets: 0 spawns, 0 store opens, ≤21 threads).
- **Platform parity & differences:**
  - **macOS (`FSEvents`):** single stream per root with `WATCH_ROOT`; moving a checkout aside emits `ROOT_CHANGED` -> `Rescan` -> `follow_record` drops watch and emits `checkout: null` -> `1s` poll detects return.
  - **Linux (`inotify` via `notify`):** recursive `watch_root` can fail after `WatchPaths::checkout` succeeds (`max_user_watches` / `ENOSPC` or unreadable subdir `EACCES`); `IN_MOVE_SELF` / `Remove` wakes `follow_record` when moved aside -> `1s` poll detects return; `CheckoutIdentity` (`(dev, ino)` of checkout and `.git`) catches fast in-place replacement where `.git` never disappears between wakes.
- **Security & privacy:** No changes to auth, secrets, Modal/Daytona forwarding, telemetry, mobile/Tailscale server auth, or install/release publishing. Existing canonicalization and symlink/path checks in `WatchPaths::checkout` and `ops::workspace::live` remain intact. `lf security-review` is not needed.

## What goes

- **Changed/removed behavior:**
  - Remove the spurious post-open install-rescan wake from `TaskFilesWatch` (previously tested as a second `watch.reading()` in `ops::task::workspace::tests::check_file_events`); the first reading now completes after watch installation and folds the baseline scan into that single reading.
  - Remove unconditional `route_fs_events` delivery to `WatchState::Pending` / `WatchState::Failed` watches in `observe/fs.rs`.
- **Exclusions:**
  - No changes to Swift UI, `TaskFilesRevision` DTO, SQLite schema/migrations, or `scripts/performance-budgets.json`.
  - No retry of `native_watcher` initialization inside `FsWatcher::start` if `inotify_init1` itself failed at process start (out of scope; directory-level `watch_root` refusal is the target failure mode).

## Passes

### Pass 1: Fix `observe/fs.rs` routing and reshape `TaskFilesWatch` for bounded install & checkout identity

- **Files:** `rust/loopflow-execution/src/observe/fs.rs`, `rust/loopflow-execution/src/observe/fs/tests.rs`, `rust/loopflow-execution/src/ops/task/workspace.rs`.
- **Changes:**
  1. In `observe/fs.rs::route_fs_events`, skip watches whose `watch.state != WatchState::Installed` so `Pending`/`Failed` watches never receive partial path events before `finish_watches` delivers their verdict.
  2. Expose a `#[cfg(any(test, feature = "test-support"))]` controllable fake watcher hook on `observe::Cache` (reusing the existing `Backend` / `BackendControl` design from `observe/fs/tests.rs`, no production traits or parameters) so both `loopflow-execution` and `loopflow` tests can deterministically refuse or block `watch_root`.
  3. In `ops/task/workspace.rs`:
     - Track `recorded_path: Option<PathBuf>`, `CheckoutIdentity` (`(dev, ino)` of checkout and `.git`), and `InstallState` (`Pending`, `Installed`, `Failed(String)`) inside `PendingPaths` with a `Condvar`.
     - Add non-blocking `poll_reading(&mut self) -> Result<TaskFilesReading<'_>>` (`Ready(&TaskFilesRevision)` | `Pending`), `missing_checkout(&self) -> Option<&Path>`, and `record_changed(&mut self) -> Result<bool>` (to check whether a planning write actually changed the Workspace record while in backoff).
     - Keep `reading(&mut self) -> Result<&TaskFilesRevision>` working for synchronous callers by waiting up to `WATCH_INSTALL_WAIT` (`2s`) on the `Condvar` when `poll_reading()` returns `Pending`, returning an error on refusal or stall timeout (without mutating `current.checkout` to a failed path).
     - On `InstallState::Failed` or runtime `batch.error`, drop `self.watching = None` and return `Err`.
- **Tests:** Update `check_file_events` for the folded baseline reading; add unit tests for initial refusal (no good reading returned), stalled watcher bounded timeout + recovery, missing-at-open recovery, moved-aside/restored recovery, and in-place inode replacement.

### Pass 2: Async bounded wait, backoff retry, and checkout recovery in `Producer::files`

- **Files:** `rust/loopflow/src/server/subscriptions.rs`.
- **Changes:**
  1. Reshape `Producer::files` to drive `TaskFilesWatch::poll_reading()`:
     - When `Pending`: release any blocking work and await `self.wake.notified()` up to `install_deadline` (`WATCH_INSTALL_WAIT = 2s`) without holding a blocking thread or `Materializing` permit. If the deadline expires while still `Pending`, keep `watching` registered and publish `own_frame(Some("filesystem watch did not start in time"), None)` with backoff.
     - When `Ready`: reset `failures = 0`, mark `latest.ready = true`, publish `own_frame(None, Some(&body))` (acquiring `Materializing::reserve()` only at publish time). If `files.missing_checkout()` is `Some(path)`, arm the `1s` stat-only timer (`path.join(".git").exists()`) in `tokio::select!` alongside `self.wake.notified()` and `wait_planning_change`.
     - When `Err(error)`: if `Error::refused(&error, ErrorCode::Unavailable).code != ErrorCode::Unavailable`, return `Err(error)`. Otherwise mark `latest.ready = true`, publish `own_frame(Some(error.to_string()), None)`, increment `failures`, and wait `retry_delay(failures)` (`1s..60s`) in `tokio::select!`. While in backoff:
       - Unrelated planning writes check `record_changed()` and stay in backoff if unchanged.
       - Joining siblings (`generation > applied`, `marked <= applied`) immediately re-publish the held unavailable frame without bypassing backoff.
       - Explicit checkpoints (`marked > applied`) attempt one immediate read without resetting `failures` if it still fails.
- **Tests:** Add focused tests in `server::subscriptions::tests`:
  1. Direct subscription initial watch refusal -> steady `unavailable` frame, zero good frames, exponential backoff retained across retries and unrelated planning writes, automatic recovery + live edit when refusal clears.
  2. Relayed subscription (`machine: Some(peer)`) initial watch refusal -> steady `unavailable` frame, zero good frames, recovery + live edit when refusal clears.
  3. Stalled watcher (`watch_root` blocked) -> unrelated Work read completes immediately with `max_blocking_threads(2)`, subscription emits `unavailable` at the bounded wait, and transitions to live when `watch_root` unblocks.
  4. Native remove/restore checkout (and missing-at-open checkout) -> `checkout: null` -> restore without planning write -> `checkout: Some(path)` -> subsequent file edit advances `revision`.

### Pass 3: Real Linux `inotify` refusal test and end-to-end verification

- **Files:** `rust/loopflow-execution/src/ops/task/workspace.rs` (and/or `rust/loopflow/src/server/subscriptions.rs`).
- **Changes:**
  1. Add a `#[cfg(target_os = "linux")]` test using a real `TestRepo` checkout with an unreadable subdirectory (`chmod 0o000`, skipped only if `geteuid() == 0`) through the real `notify` / `inotify` backend: verify `WatchPaths::checkout` succeeds while `inotify` refuses, initial reading produces steady `unavailable` with zero good frames, retry stays unavailable, and `chmod 0o755` recovers to deliver a subsequent file edit.
  2. Run focused Rust tests (`loopflow-execution`, `loopflow`), `cargo fmt`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, and a live local `lf server` QA check (direct checkout move-aside, restore without planning write, and edit).
