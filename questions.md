# Kickoff assumptions (LOO-975)

- **Replaced deleted Swift test with Rust `TaskFilesWatch` regression coverage rather than closing with no code change:** `swift/LoopflowTests/TaskFilesTests.swift` (and the Swift FSEvents observer `TaskFileObservation` / `TaskFilesStore`) were already deleted in PR #2177 (`c777cc5592`), so the flaky macOS CI failure is already gone on `main`. Rather than leaving the ignored-write feedback loop (originally from LOO-557 / PR #1641) tested only via a narrow `classify_changes` unit test, this plan adds a deterministic, zero-sleep regression test on `TaskFilesWatch` (`rust/loopflow-execution/src/ops/task/workspace.rs`) covering `.lf/journal/traces/...` (via `git::exclude`), `target/...`, linked Git worktrees, `WatchPaths::relative`, and `ReadingClock::Default` frame suppression. Reversible: if no new Rust test is wanted, the branch can be dropped and LOO-975 completed as superseded by PR #2177.

## Implementation choices

- Reused `loopflow_storage::test_fixture::task()` and `seed_task` for the bound ephemeral workspace. A parent temp directory owns both Git checkouts so the linked checkout is cleaned up too.
- Wait for the worker to acknowledge a batch independently of callback delivery. A lost wake then fails a count assertion, and an access-only event can be checked for zero wakes without sleeping.
- Compression uses one multi-path notify event per change. Task Files reads paths together after filtering access events. The separate access check and worker acknowledgment keep the zero-wake assertion deterministic.
