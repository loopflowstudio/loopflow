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
| `observe::watch_checkout_paths` (free function) | `collapsed` | Collapsed into `Cache::watch_checkout_paths(self: &Arc<Self>, ...)` beside `Cache::hold_checkout_watches` and `Cache::watch_transcripts`; eliminates the lone free function hardcoding `Cache::shared()`. |
| `FsEventQueue::push` | `survives` | Each notify event can carry several paths. The fake and native watchers both push one event at a time. |
| `FakeFsWatch` / `Cache::with_fake_watcher` (`rust/loopflow-execution/src/observe/fs/tests.rs`) | `survives` | `#[cfg(test)]` helper built on `fake_cache()`/`Backend`; drops pause controls for immediate commits and adds worker-barrier `flush()` + `push()` for cross-module tests without duplicating `Backend` or exposing `FsWatcher` internals. |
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

- **Determinism & runtime:** Zero sleeps, zero wall-clock timeouts, zero OS FSEvents streams. Only synchronous temp-dir Git commands (`git init`, `git worktree add`, `git check-ignore`), a temporary SQLite store (`loopflow_storage::test_fixture::task`), and the `observe-fs` worker thread driven by a non-blocking fake `notify::Watcher` backend with multi-path events and a worker acknowledgment independent of the wake callback; completes in <1 s on slow runners on both macOS and Linux.
- **Mock side effects, not internal wiring:** Mocks only the OS `notify::Watcher` backend at `observe::fs` (extending the existing `FsWatcher::start` fake-backend pattern in `observe/fs/tests.rs`). Zero factory traits, zero test-only production parameters on `TaskFilesWatch::open`, and zero `#[cfg(test)]` path-mapping wrappers.
- **Security and privacy:** No changes to auth, secrets, credential forwarding, telemetry, outbound data, install/release publishing, wire DTOs, or SQLite schema. `lf security-review` is not needed.

## What goes

- **Deleted:** `observe::watch_checkout_paths` standalone free function (collapsed into `Cache::watch_checkout_paths`). `swift/LoopflowTests/TaskFilesTests.swift`, `TaskFilesStore.swift`, and `TaskFileObservation.swift` were already removed on `main` in PR #2177 (`c777cc5592`).
- **Exclusions:**
  - No `swift/` changes (Desktop/Mobile already test duplicate-frame suppression deterministically, and this Task runs on `code`).
  - No new live-FSEvents sleep test (native FSEvents delivery is already covered in `rust/loopflow-execution/src/observe/fs/tests.rs`).

## Passes

Pass 1 complete in `2535fdbdbc`. The fake watcher drives `TaskFilesWatch` on both checkout layouts. Treating journal writes as tree changes made the regression fail. With the classifier restored, macOS passed both workspace tests in 0.56 s, all seven watcher tests in 0.92 s, `cargo fmt --check` and `git diff --check`. Linux remains for CI.

## Deferred findings

- **Desktop vs Mobile `scratch_files` consumer asymmetry** (*separate outcome*, small Swift change): `WorkFilesTreeStore.receive` (`swift/LoopflowMac/Work/WorkFilesView.swift:67-73`) stores `private var revision: TaskFilesRevision?` and compares `revision != next` across the whole struct (including `scratchFiles`), so any edit to `.lf/scratch/plan.md` or a compiled review page reloads every expanded directory in Desktop's file tree even though `TaskFilesRevision.revision` did not move. Mobile's `TaskFilesTree.watchFiles` (`swift/LoopflowMobile/TaskFilesTree.swift:182-189`) checks only `machineID`, `checkout`, and `revision`, ignoring `scratchFiles` completely so new/deleted scratch files do not appear until a working-tree change occurs.
- **Note — `Subscriptions::files` wakes `Delivery` on unchanged readings:** `Subscriptions::files` (`rust/loopflow/src/server/subscriptions.rs:824-839`) calls `self.publish(...)` after every `files.reading()` even when `TaskFilesRevision` did not change; `Delivery::run` (`subscriptions.rs:348`) drops unchanged frames via `ReadingClock::Default`, so no wire traffic or client refresh happens. Only worth optimizing if profiling shows wake churn during heavy builds.
- **Note — bounded-memory overflow fallback:** Batches exceeding 1024 unique paths in `PendingPaths` or 4096 queued events in `FsEventQueue` intentionally collapse to `""` (`tree: true, scratch: true`). A massive build (`cargo build`, `npm install`) can therefore trigger an occasional coarse refresh as bounded-memory degradation, not a feedback loop.
- **Note — watch-install and FSEvents-restart rescans:** `finish_watches` (`observe/fs.rs:479-481`) emits `""` on initial watch install (`!was_installed`) and macOS FSEvents stream restarts (`restarted`) to close watch-gap races.
