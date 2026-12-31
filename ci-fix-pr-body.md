Before, completing a Task whose PR had not merged got one generic refusal, `cannot complete: its pull request has not merged`, whatever state the PR was in. A queued completion also kept the wording it was saved with, even after the PR changed. Now the refusal names the PR and its current state, and a queued completion is described from the PR as it is now.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Polish completion refusal wording for unpublished PRs and Desktop Notices · 20d976
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

The refusal wording depends on the PR's phase:

- No PR published yet: `No pull request has been published; publish and merge one, or abandon the Task`
- Publishing, not yet opened: `The pull request has not opened; merge it once it does, or abandon the Task`
- Open: `PR #1979 has not merged; merge it or abandon the Task`
- Closed without merging: `PR #1979 was closed without merging; publish again or abandon the Task`, or `The pull request was closed...` when the PR has no number yet
- Merged: no refusal

One sentence fit only the open-PR case. The other states need different next steps, so people would otherwise merge or retry when they should publish or abandon.

- `Completion pending:` lines in snapshots are built from the current PR while it still blocks completion. Otherwise they fall back to the stored reason.
- A finished Task with no open children and an unmerged PR now reads its finished state (`Finished; complete the Task`) in next-action text. The refusal appears when completion is attempted. Before, the refusal itself was the next-action reason.
- Whether a Task counts as unresolved now comes from the PR phase directly, not from a refusal computed beforehand. Abandoned Tasks are exempt.
- `completion_refusal` is removed from `TaskActionEvidence` and from the snapshot path. It is private to the ops module and takes only the PR.
- `completion_pending` (a `pub fn`) is removed. `completion_pending_text` now takes the PR as well as the stored reason.
- `docs/work.md` shows the new `lf work complete` refusal text.

**Walkthrough:** For a Task whose PR #1979 is open, `lf work complete LOO-12` now prints `Error: PR #1979 has not merged; merge it or abandon the Task` and leaves the children in place. This is the wording the updated tests assert. I did not run it against a live Task.

## User interface changes

- Commands: none added or removed. The refusal text from `lf task complete` and `lf work complete` changes as above.
- Views: Desktop completion notices and Task detail show the new sentences. A finished Task with an unmerged PR reads `Finished; complete the Task` until completion is attempted.
- Additions: none recorded.

## Model changes

No stored-model change: no migration, table, column, or `loopflow-storage` file is touched. Public Rust surface: `completion_pending` is removed, `completion_refusal` is private, and `completion_pending_text` takes a PR. I did not run `scripts/model_size.py` for this description, so the storage function and SQL call-site counts are not given here.

## Risks and untried checks

- Desktop has not been checked on a rendered screen. The Swift snapshot harness expectations were updated to the new text, but no screenshot was taken.
- After deploy, watch finished Tasks with an unmerged PR. They now read `Finished; complete the Task` where they used to show the refusal.
- Watch Tasks whose PR was closed without merging. Their unresolved state is now derived from the PR phase, so some may move from settled to unsettled in the Work view.

## CI repair

The merge-group run hit `SQLITE_BUSY` when `breakpoint_runs_the_released_pending_worker_once` replayed the legacy graph migration while the fixture server could write to the same database. The test now finishes the migration before starting the server and still verifies that the pending worker runs once through the served CLI.
