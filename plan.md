# Plan: Keep Task Files’ ignored-write regression test deterministic (LOO-975)

## Outcome & demo

The flaky Swift test `ignoredWritesFromReadsNeverScheduleAnotherRead` (`swift/LoopflowTests/TaskFilesTests.swift:640`, which used fixed `Task.sleep` windows against live macOS FSEvents) and the Swift-local file observer it tested (`TaskFilesStore`, `TaskFileObservation`) were deleted on `main` in PR #2177 (`c777cc5592`).

Live Task Files observation for both Desktop and Mobile now runs through one server subscription: `workspace.files.watch` → `TaskFilesWatch` (`rust/loopflow-execution/src/ops/task/workspace.rs`). Today `workspace.rs` only tests `classify_changes` on `target/out` and `.lf/scratch/`; it does not cover `.lf/journal/traces/...` excluded via `git::exclude`, linked Git worktrees, `WatchPaths::relative` path normalization, `TaskFilesWatch::reading()`, or `ReadingClock::Default` frame suppression.

**Outcome:** Add a deterministic, zero-sleep Rust regression test on `TaskFilesWatch` proving the exact LOO-975 property where it lives now — ignored writes caused by reads (`.lf/journal/traces/...` via `git::exclude`, `target/...` via `.gitignore`, plus their parent directories) never advance `TaskFilesRevision` or change its `ReadingClock::Default` wire identity, while real working-tree writes and `.git/` metadata edits do — across both a main checkout and a linked Git worktree.

**Demo (headless acceptance check):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::task::workspace:: < /dev/null
```

Passes in <1 s with zero sleeps and zero live OS FSEvents streams.

## Noun inventory

| Noun | Status | Role / Disposition |
| --- | --- | --- |
| `TaskFilesTests.swift` / `ignoredWritesFromReadsNeverScheduleAnotherRead` | `deleted` | Already deleted on `main` in PR #2177 (`c777cc5592`) with `TaskFilesStore` and `TaskFileObservation`. |
| `TaskFilesWatch` (`rust/loopflow-execution/src/ops/task/workspace.rs`) | `survives` | Canonical server-side checkout file watcher behind `workspace.files.watch`. |
| `PendingPaths` (`rust/loopflow-execution/src/ops/task/workspace.rs`) | `survives` | Coalesces checkout-relative watch events between `reading()` calls; extract `PendingPaths::record` from the inline closure in `watch()`. |
| `classify_changes` (`rust/loopflow-execution/src/ops/task/workspace.rs`) | `survives` | Classifies checkout-relative paths into working-tree (`tree`) vs `.lf/scratch/` (`scratch`) using `crate::git::ignored_paths`. |
| `TaskFilesRevision` (`rust/loopflow-execution/src/ops/task/workspace.rs`, `swift/Loopflow/Models/TaskWorkspace.swift`) | `survives` | Wire DTO carrying opaque `revision` and `scratch_files`. |
| `WatchPaths` (`rust/loopflow-execution/src/observe/fs.rs`) | `survives` | Resolves canonical checkout root + Git metadata dir and maps OS event paths to checkout-relative strings; exposed to crate unit tests via `#[cfg(test)] checkout_relative_paths`. |
| `ReadingClock::Default` (`rust/loopflow-execution/src/read_stream.rs`) | `survives` | Hashes `(unavailable, body)` so `Subscriptions::files` suppresses duplicate frames when `TaskFilesRevision` does not change. |
| `WorkFilesTreeStore` (`swift/LoopflowMac/Work/WorkFilesView.swift`) & `TaskFilesTree` (`swift/LoopflowMobile/TaskFilesTree.swift`) | `survives` | Desktop and Mobile `workspace.files.watch` consumers; unchanged. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical path:** `observe::fs::FsWatcher` (`WatchPaths::relative`) → `TaskFilesWatch` (`PendingPaths::record` → `reading()` → `classify_changes` → `git::ignored_paths`) → `Subscriptions::files` (`rust/loopflow/src/server/subscriptions.rs:810-839`, deduplicated by `ReadingClock::Default.identity` at line 348) → `TaskFilesRevision`.
- **Consumers:**
  - Desktop `WorkFilesTreeStore.receive` (`swift/LoopflowMac/Work/WorkFilesView.swift:67-73`) — already deterministically tests identical-frame suppression in `WorkCompanionTests.treePaginatesAndOnlyRefreshesOpenDirectoriesOnReconnect` (`swift/LoopflowTests/WorkCompanionTests.swift:94-116`).
  - Mobile `TaskFilesTree.watchFiles` (`swift/LoopflowMobile/TaskFilesTree.swift:169-190`) — reloads only on `machineID`, `checkout`, or `revision` change (or recovery).
  - Desktop `WorkChangesView` (`swift/LoopflowMac/Work/WorkChangesView.swift`) refreshes on explicit user action or machine reconnect, not on `workspace.files.watch`.
- **Verified probe:** `git check-ignore --stdin -z` returns `IGNORED` for `.lf/journal`, `.lf/journal/traces`, `.lf/journal/traces/<id>`, `.lf/journal/traces/<id>/events.jsonl`, `target`, `target/sub`, `target/sub/out`, and deleted paths under `.lf/journal/traces/` in both a main repo and a linked worktree when `.lf/journal/` is installed via `.git/info/exclude` (common git dir) and `target/` via `.gitignore`.
- **Absent / error states:**
  - Unbound workspace: `TaskFilesWatch::open` refuses; retired workspace clears `checkout`/`revision` to `None` in `follow_record()` (covered in `rust/loopflow/tests/task_diff_tests.rs:213-308`).
  - `git check-ignore` error: `classify_changes` logs once (`ignore_failed`) and falls back to `ChangeKind { tree: true, scratch: true }`.
  - Event overflow (>1024 paths or `""` rescan): `PendingPaths::record` collapses to `""` → `tree: true, scratch: true`.

## Boundaries & security

- **Determinism & runtime:** Zero sleeps, zero wall-clock timeouts, zero background watcher threads, zero OS FSEvents streams. Only synchronous temp-dir Git commands (`git init`, `git worktree add`, `git check-ignore`) and an ephemeral SQLite store (`store::opening::open_ephemeral`); completes in <1 s on slow runners.
- **No test-only production wiring:** Uses `PendingPaths::record` (real production method) and `#[cfg(test)]` helpers only; no factory traits or test-only parameters on `TaskFilesWatch`.
- **Security and privacy:** No changes to auth, secrets, credential forwarding, telemetry, outbound data, install/release publishing, wire DTOs, or SQLite schema. `lf security-review` is not needed.

## What goes

- **Deleted:** Nothing to delete on this branch; `swift/LoopflowTests/TaskFilesTests.swift`, `TaskFilesStore.swift`, and `TaskFileObservation.swift` were already removed on `main` in PR #2177 (`c777cc5592`).
- **Exclusions:**
  - No `swift/` changes (Desktop/Mobile already test duplicate-frame suppression deterministically, and this Task runs on `code`).
  - No new live-FSEvents sleep test (native FSEvents delivery is already covered in `rust/loopflow-execution/src/observe/fs/tests.rs`).

## Passes

### Pass 1: Deterministic `TaskFilesWatch` ignored-write regression test

1. **`rust/loopflow-execution/src/ops/task/workspace.rs`**:
   - Extract `PendingPaths::record(&mut self, event: notify::Result<Vec<String>>)` and call it from `TaskFilesWatch::watch`.
2. **`rust/loopflow-execution/src/observe/fs.rs`**:
   - Add `#[cfg(test)] pub(crate) fn checkout_relative_paths(checkout: &Path, paths: &[PathBuf]) -> anyhow::Result<Vec<String>>` backed by `WatchPaths::checkout` and `WatchPaths::relative` (preserving canonicalization and worktree metadata dir mapping).
3. **`rust/loopflow-execution/src/ops/task/workspace.rs` (`mod tests`)**:
   - Add `ignored_writes_from_reads_never_advance_revision` covering both a main repository checkout (`TestRepo::new()`) and a linked Git worktree (`repo.create_named_worktree("files")`):
     - Exclude `.lf/journal/` via `crate::git::exclude(checkout, ".lf/journal/")` and add `target/\n` to `.gitignore`; commit `tracked.txt`.
     - Open an ephemeral SQLite store (`crate::store::opening::open_ephemeral`), register the repository and a bound workspace row pointing at `checkout`, and construct `TaskFilesWatch` with `CheckoutWatch { _watcher: FsWatchGuard::default(), pending, ignore_failed: false }` and `current.checkout = Some(checkout)` so `reading()` executes real `follow_record()` + `PendingPaths` drain + `classify_changes` without starting OS FSEvents.
     - Verify the full feedback-loop scenario:
       1. Baseline `reading()` yields `revision = R0` and `ReadingClock::Default` identity `I0`.
       2. Deliver real canonicalized paths for ignored writes from a read — `.lf/journal/traces/<id>/events.jsonl`, its parent directory `.lf/journal/traces/<id>`, `target/<id>`, and `target` — through `checkout_relative_paths` → `PendingPaths::record` → `reading()`. Assert `revision == R0`, `scratch_files` unchanged, and `ReadingClock::Default` identity `== I0`.
       3. Write `"two\n"` to `tracked.txt` and deliver its canonicalized path → `reading()`. Assert `revision == R1 != R0` and identity `I1 != I0`.
       4. Deliver new ignored writes caused by that re-read (`.lf/journal/traces/<id2>/events.jsonl` and `target/<id2>`) → `reading()`. Assert `revision == R1` and identity `== I1` (reads caused by a real edit never schedule another read).
       5. Deliver a mixed batch (`target/<id3>` + `tracked.txt`) → assert `revision == R2 != R1`.
       6. Deliver the checkout's Git metadata `HEAD` path (main `.git/HEAD` or worktree `<main>/.git/worktrees/files/HEAD`) → assert `WatchPaths::relative` maps it to `.git/HEAD` and `reading()` bumps `revision` to `R3 != R2`.
4. **Verification:**
   - `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::workspace:: < /dev/null`
   - `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib observe::fs::tests:: < /dev/null`
   - `cargo fmt --check`
