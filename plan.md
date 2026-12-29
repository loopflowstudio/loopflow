# Plan: Keep Task Files’ ignored-write regression test deterministic (LOO-975)

## Outcome & demo

The flaky Swift test `ignoredWritesFromReadsNeverScheduleAnotherRead` (`swift/LoopflowTests/TaskFilesTests.swift:640`, which used fixed `Task.sleep` windows against live macOS FSEvents) and the Swift-local file observer it tested (`TaskFilesStore`, `TaskFileObservation`) were deleted on `main` in PR #2177 (`c777cc5592`).

Live Task Files observation for both Desktop and Mobile now runs through one server subscription: `workspace.files.watch` → `TaskFilesWatch` (`rust/loopflow-execution/src/ops/task/workspace.rs`). Served `workspace.*` reads now run under `journal::request::isolate` (so served reads no longer write `.lf/journal/traces/...` themselves), while CLI `lf` commands run in a checkout (by agents, shell, or Desktop's `lf ws publish`), prompt files (`.lf/prompts/`), telemetry (`.lf/tmp/`), and builds (`target/`, `.build/`) still write git-ignored files inside watched checkouts. Today `workspace.rs` only tests `classify_changes` directly on `target/out` and `.lf/scratch/`; it does not exercise `TaskFilesWatch`, `observe::fs::FsWatcher` / `WatchPaths::checkout`, `.lf/journal/traces/...` excluded via `git::exclude`, linked Git worktrees, `EventKind::Access` filtering, or `ReadingClock::Default` frame identity stability.

**Outcome:** Align `watch_checkout_paths` onto `observe::Cache` (matching `hold_checkout_watches` and `watch_transcripts`), hold `observations: Arc<Cache>` on `TaskFilesWatch` (matching `read_stream::Reader`), and add a deterministic, zero-sleep Rust regression test driving `TaskFilesWatch` through `observe::fs`'s fake `notify::Watcher` backend. Prove that git-ignored writes (`.lf/journal/traces/...` via `git::exclude`, `target/...` via `.gitignore`, plus parent directories) and `EventKind::Access` events on tracked files never advance `TaskFilesRevision` or change its `ReadingClock::Default` wire identity, `.lf/scratch/...` updates `scratch_files` without bumping `revision`, and real working-tree writes and `.git/` metadata edits bump `revision` — across both a main checkout and a linked Git worktree.

**Demo (headless acceptance check):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::task::workspace:: < /dev/null
```

Passes in <1 s on macOS and Linux with zero sleeps and zero live OS FSEvents streams.

## Noun inventory

| Noun | Verdict | Role / Justification |
| --- | --- | --- |
| `TaskFilesTests.swift` / `ignoredWritesFromReadsNeverScheduleAnotherRead` | `deleted` | Already removed on `main` in PR #2177 (`c777cc5592`) with `TaskFilesStore` and `TaskFileObservation`. |
| `observe::watch_checkout_paths` (free function) | `collapsed` | Collapse into `Cache::watch_checkout_paths(self: &Arc<Self>, ...)` beside `Cache::hold_checkout_watches` and `Cache::watch_transcripts`; eliminates the lone free function hardcoding `Cache::shared()`. |
| Proposed `#[cfg(test)] checkout_relative_paths` wrapper | `deleted` | Rejected in concept review: bypassed `FsEventQueue`, `route_fs_events`, and `TaskFilesWatch::watch`. Replaced by driving the real pipeline with a fake `notify::Watcher` backend on `Cache`. |
| Proposed `PendingPaths::record` test-seam extraction | `deleted` | No longer needed as a test seam once `TaskFilesWatch::watch` runs its real callback; `PendingPaths` stays private to `workspace.rs`. |
| `TaskFilesWatch` (`rust/loopflow-execution/src/ops/task/workspace.rs`) | `survives` | Distinct behavior: follows one bound Workspace's checkout record via SQLite, manages its checkout watch on `observations: Arc<Cache>`, and maintains `TaskFilesRevision`. |
| `PendingPaths` (`rust/loopflow-execution/src/ops/task/workspace.rs`) | `survives` | Distinct behavior: mutex-guarded bounded path set (cap 1024 → `""` rescan) + error slot bridging the `observe-fs` callback and `TaskFilesWatch::reading()`. |
| `classify_changes` (`rust/loopflow-execution/src/ops/task/workspace.rs`) | `survives` | Distinct behavior: separates working-tree/Git changes (`tree`) from `.lf/scratch/` changes (`scratch`) via `crate::git::ignored_paths`. |
| `TaskFilesRevision` (`rust/loopflow-execution/src/ops/task/workspace.rs`, `swift/Loopflow/Models/TaskWorkspace.swift`) | `survives` | Distinct behavior: wire DTO separating working-tree `revision` from `scratch_files` stamps for Desktop/Mobile consumers. |
| `WatchPaths` (`rust/loopflow-execution/src/observe/fs.rs`) | `survives` | Distinct behavior: canonicalizes checkout root + Git metadata dir (separate `<main>/.git/worktrees/<name>` for linked worktrees) and maps OS paths to checkout-relative strings. |
| `ReadingClock::Default` (`rust/loopflow-execution/src/read_stream.rs`) | `survives` | Distinct behavior: hashes `(unavailable, body)` so `Subscriptions::files` / `Delivery::run` suppresses unchanged wire frames. |
| `WorkFilesTreeStore` (`swift/LoopflowMac/Work/WorkFilesView.swift`) & `TaskFilesTree` (`swift/LoopflowMobile/TaskFilesTree.swift`) | `survives` | Desktop and Mobile `workspace.files.watch` consumers; unchanged in this work. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical path:** `notify::Watcher` → `observe::fs::FsEventQueue` (drops `EventKind::Access`; handles overflow) → `route_fs_events` (`WatchPaths::relative`) → `TaskFilesWatch::watch` callback (`PendingPaths` + `wake()`) → `TaskFilesWatch::reading()` (`follow_record()` → drain `PendingPaths` → `classify_changes` → `git::ignored_paths`) → `Subscriptions::files` (`rust/loopflow/src/server/subscriptions.rs:810-839`, deduplicated by `ReadingClock::Default.identity` in `Delivery::run` at line 348) → `TaskFilesRevision`.
- **Consumers:**
  - Desktop `WorkFilesTreeStore.receive` (`swift/LoopflowMac/Work/WorkFilesView.swift:67-73`) — deterministically tests identical-frame suppression in `WorkCompanionTests.treePaginatesAndOnlyRefreshesOpenDirectoriesOnReconnect` (`swift/LoopflowTests/WorkCompanionTests.swift:94-116`).
  - Desktop `PageReader` (`swift/Loopflow/Views/PageReader.swift:61-70`) — uses `fileStamp(for: path)` (`scratchFiles` stamp for scratch pages, falling back to `revision`).
  - Mobile `TaskFilesTree.watchFiles` (`swift/LoopflowMobile/TaskFilesTree.swift:169-190`) — reloads only on `machineID`, `checkout`, or `revision` change (or recovery).
  - Desktop `WorkChangesView` (`swift/LoopflowMac/Work/WorkChangesView.swift`) refreshes on explicit user action or machine reconnect, not on `workspace.files.watch`.
- **Verified probe:** `git check-ignore --stdin -z` returns `IGNORED` for `.lf/journal`, `.lf/journal/traces`, `.lf/journal/traces/<id>`, `.lf/journal/traces/<id>/events.jsonl`, `target`, `target/sub`, `target/sub/out`, and deleted paths under `.lf/journal/traces/` in both a main repo and a linked worktree when `.lf/journal/` is installed via `.git/info/exclude` (common git dir) and `target/` via `.gitignore`.
- **Absent / error states:**
  - Unbound workspace: `TaskFilesWatch::open` refuses; retired workspace clears `checkout`/`revision` to `None` in `follow_record()` (covered in `rust/loopflow/tests/task_diff_tests.rs:213-308`).
  - `git check-ignore` error: `classify_changes` logs once (`ignore_failed`) and falls back to `ChangeKind { tree: true, scratch: true }`.
  - Event overflow (>1024 paths in `PendingPaths` or >4096 events in `FsEventQueue`): collapses to `""` → `tree: true, scratch: true`.

## Boundaries & security

- **Determinism & runtime:** Zero sleeps, zero wall-clock timeouts, zero OS FSEvents streams. Only synchronous temp-dir Git commands (`git init`, `git worktree add`, `git check-ignore`), an ephemeral SQLite store (`store::opening::open_ephemeral`), and the `observe-fs` worker thread driven by a non-blocking fake `notify::Watcher` backend with atomic `push_batch` + `wake` channel handshakes; completes in <1 s on slow runners on both macOS and Linux.
- **Mock side effects, not internal wiring:** Mocks only the OS `notify::Watcher` backend at `observe::fs` (extending the existing `FsWatcher::start` fake-backend pattern in `observe/fs/tests.rs`). Zero factory traits, zero test-only production parameters on `TaskFilesWatch::open`, and zero `#[cfg(test)]` path-mapping wrappers.
- **Security and privacy:** No changes to auth, secrets, credential forwarding, telemetry, outbound data, install/release publishing, wire DTOs, or SQLite schema. `lf security-review` is not needed.

## What goes

- **Deleted:** `observe::watch_checkout_paths` standalone free function (collapsed into `Cache::watch_checkout_paths`). `swift/LoopflowTests/TaskFilesTests.swift`, `TaskFilesStore.swift`, and `TaskFileObservation.swift` were already removed on `main` in PR #2177 (`c777cc5592`).
- **Exclusions:**
  - No `swift/` changes (Desktop/Mobile already test duplicate-frame suppression deterministically, and this Task runs on `code`).
  - No new live-FSEvents sleep test (native FSEvents delivery is already covered in `rust/loopflow-execution/src/observe/fs/tests.rs`).

## Passes

### Pass 1: Align `Cache::watch_checkout_paths` and add deterministic `TaskFilesWatch` ignored-write regression test

1. **`rust/loopflow-execution/src/observe/fs.rs` & `rust/loopflow-execution/src/observe.rs`**:
   - Move `watch_checkout_paths` onto `Cache::watch_checkout_paths(self: &Arc<Self>, checkout: &Path, changed: impl Fn(notify::Result<Vec<String>>) + Send + Sync + 'static) -> anyhow::Result<FsWatchGuard>` alongside `hold_checkout_watches` and `watch_transcripts`.
   - Remove the free-function `watch_checkout_paths` re-export from `observe.rs` and update `observe/fs/tests.rs:254` to call `Cache::shared().watch_checkout_paths(...)`.
   - Under `#[cfg(test)]`, expose a crate-internal fake-backend helper on `observe::fs` (e.g., `pub(crate) fn fake_watch_cache() -> (Arc<Cache>, FakeFsWatch)`) using `FsWatcher::start` with an immediate-commit `notify::Watcher` backend (no `resume` block so teardown never waits) and:
     - `next_batch(&self) -> HashSet<PathBuf>` returning the roots added by the latest `reconcile_watches` commit,
     - `push_batch(&self, events: impl IntoIterator<Item = notify::Result<notify::Event>>)` acquiring `FsEventQueue.state` once, applying the same `is_access()` filter and capacity cap as `push`, and calling `ready.notify_one()` once so the worker routes the entire batch into one deterministic `callback` + `wake()` cycle.
2. **`rust/loopflow-execution/src/ops/task/workspace.rs`**:
   - Add `observations: Arc<crate::observe::Cache>` to `TaskFilesWatch`, initialized to `crate::observe::Cache::shared()` in `TaskFilesWatch::open` (matching `read_stream::Reader`), and call `self.observations.watch_checkout_paths(checkout, ...)` in `TaskFilesWatch::watch`.
   - Add a `#[cfg(test)]` `TaskFilesWatch::open_with(record, store, observations, wake)` helper (or construct with `watching: None` and `current.checkout: None` in `mod tests`) so `follow_record()` transitions `None → Some(checkout)` and calls real `TaskFilesWatch::watch(checkout)`.
3. **`rust/loopflow-execution/src/ops/task/workspace.rs` (`mod tests`)**:
   - Add `ignored_writes_from_reads_never_advance_revision` covering both a main repository checkout (`TestRepo::new()`) and a linked Git worktree (`repo.create_named_worktree("files")`):
     - Exclude `.lf/journal/` via `crate::git::exclude(checkout, ".lf/journal/")`, exclude `.lf/scratch/` via `crate::git::scratch::ensure(checkout)`, add `target/\n` to `.gitignore`, and commit `tracked.txt`.
     - Open an ephemeral SQLite store (`crate::store::opening::open_ephemeral`), register the repository and a bound workspace row pointing at `checkout`, create `(cache, fs) = fake_watch_cache()`, and open `TaskFilesWatch` with an `mpsc` `wake` channel.
     - Exercise the real pipeline end to end:
       1. First `reading()` calls real `follow_record()` → `watch(checkout)`. Assert `fs.next_batch()` installed 1 root for the main repo and 2 roots (checkout + `<main>/.git/worktrees/files`) for the linked worktree. Receive the real initial `""` rescan on `wake_rx`, then call `reading()` to settle baseline `revision = Some(R0)` and `ReadingClock::Default` identity `I0`.
       2. Create ignored writes (`.lf/journal/traces/<id>/events.jsonl`, its parent `.lf/journal/traces/<id>`, `target/<id>`, and `target`) and deliver their canonicalized create/modify events plus an `EventKind::Access` event on `tracked.txt` in one `fs.push_batch(...)` → wait on `wake_rx` → `reading()`. Assert `revision == Some(R0)`, `scratch_files` unchanged, and `ReadingClock::Default` identity `== I0`.
       3. Write `.lf/scratch/plan.md` and deliver its canonicalized event via `fs.push_batch(...)` → wait on `wake_rx` → `reading()`. Assert `revision == Some(R0)` (unchanged) while `scratch_files` now contains `.lf/scratch/plan.md`, and capture identity `I1`.
       4. Write `"two\n"` to `tracked.txt` and deliver its canonicalized event → wait on `wake_rx` → `reading()`. Assert `revision == Some(R1)` with `R1 != R0` and identity `I2 != I1`.
       5. Deliver new ignored writes (`.lf/journal/traces/<id2>/events.jsonl` and `target/<id2>`) → wait on `wake_rx` → `reading()`. Assert `revision == Some(R1)` and identity `== I2`.
       6. Deliver a mixed batch (`target/<id3>` + `tracked.txt`) → wait on `wake_rx` → `reading()`. Assert `revision == Some(R2)` with `R2 != R1`.
       7. Deliver the checkout's Git metadata `HEAD` path (`.git/HEAD` for main repo; `<main>/.git/worktrees/files/HEAD` for linked worktree) → wait on `wake_rx` → `reading()`. Assert `revision == Some(R3)` with `R3 != R2`.
       8. Assert no stray wakes remain (`wake_rx.try_recv().is_err()`).
4. **Verification:**
   - `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::workspace:: < /dev/null`
   - `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib observe::fs::tests:: < /dev/null`
   - `cargo fmt --check`

## Deferred findings

- **Desktop vs Mobile `scratch_files` consumer asymmetry** (*separate outcome*, small Swift change): `WorkFilesTreeStore.receive` (`swift/LoopflowMac/Work/WorkFilesView.swift:67-73`) stores `private var revision: TaskFilesRevision?` and compares `revision != next` across the whole struct (including `scratchFiles`), so any edit to `.lf/scratch/plan.md` or a compiled review page reloads every expanded directory in Desktop's file tree even though `TaskFilesRevision.revision` did not move. Mobile's `TaskFilesTree.watchFiles` (`swift/LoopflowMobile/TaskFilesTree.swift:182-189`) checks only `machineID`, `checkout`, and `revision`, ignoring `scratchFiles` completely so new/deleted scratch files do not appear until a working-tree change occurs.
- **Note — `Subscriptions::files` wakes `Delivery` on unchanged readings:** `Subscriptions::files` (`rust/loopflow/src/server/subscriptions.rs:824-839`) calls `self.publish(...)` after every `files.reading()` even when `TaskFilesRevision` did not change; `Delivery::run` (`subscriptions.rs:348`) drops unchanged frames via `ReadingClock::Default`, so no wire traffic or client refresh happens. Only worth optimizing if profiling shows wake churn during heavy builds.
- **Note — bounded-memory overflow fallback:** Batches exceeding 1024 unique paths in `PendingPaths` or 4096 queued events in `FsEventQueue` intentionally collapse to `""` (`tree: true, scratch: true`). A massive build (`cargo build`, `npm install`) can therefore trigger an occasional coarse refresh as bounded-memory degradation, not a feedback loop.
- **Note — watch-install and FSEvents-restart rescans:** `finish_watches` (`observe/fs.rs:479-481`) emits `""` on initial watch install (`!was_installed`) and macOS FSEvents stream restarts (`restarted`) to close watch-gap races.
