Before this change, a Task whose completion request failed after its Run had ended still showed as Idle in `lf ready`, the Desktop Waiting list and Mobile, so someone had to notice it on their own. Now a failed completion with no active Run and no hold counts as Waiting everywhere the other waits already appear.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Count failed queued completion as Waiting · 51272a
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

The Rust machine-state projection now derives one machine-state reason per Work. A person-addressed checkpoint, a blocked PR landing, or a failed queued completion each produce that reason, and `WorkExecution.status` and `sentence` come from the same value. A failed completion only counts while the primary Run is absent or ended, so a repair Run clears the wait but keeps the "Completion failed" label. Pending completions (`waiting`) still leave status unchanged and yield to PR repair.

The Machine state is the source of truth, so Desktop and Mobile read `status`, `failedCompletion`, and the waiting list without recomputing anything. Desktop's Waiting popover and `⌘⇧U` now include failed completions, which open the Companion pane. Collapsed parents count waiting children but still do not inherit their labels.

**Removed:** the `Completion failed` label no longer implies Idle. `lf ready` and `lf work ls` print failed completions with the Task's label and sentence.

**Added storage:** one partial index, `work_local_completion` on `work_local(completion_request)`, so the machine-state query can find pending completions without a full scan.

**Limits:** a failed completion on a Task that is already Waiting for a checkpoint still shows the checkpoint sentence, so the completion is not listed separately. If the failure persists when a Run ends, the Task returns to Waiting and can trigger another notification.

## User interface changes

- Commands: `lf ready` now lists failed queued completions alongside checkpoints and blocked landings. `lf work ls` shows such Work as `waiting`. No arguments changed.
- Views: Desktop Waiting popover, `⌘⇧U` next-waiting, the sidebar `● N` count, and the **All Work** and Brief → Children State column show `Waiting · Completion failed`. Mobile **Waiting** list and detail show the completion sentence. Notifications fire once when the completion appears and again if it returns after repair.

None recorded for the Task or design that introduced queued completions.

## Model changes

Model sizes were not measured for this draft; run `uv run python scripts/model_size.py` on the branch and `origin/main` before publishing to fill these counts.

- Tables: unchanged
- Columns: unchanged
- Migrations: one index added (`work_local_completion`)
- `-- leaving:` marks: none

## Walkthrough

Request completion for a Task whose PR is then closed without merging. The Task moves to **Completion failed** in Desktop's sidebar and appears in `lf ready` with its sentence, such as `PR #1979 was closed without merging; publish again or abandon the Task`. Running `lf work reopen` clears both the label and the Waiting item. This flow is covered by the CLI and Swift tests in the branch; I did not run it live.

## Post-merge checks

- Confirm `lf ready` on a Machine with a closed-unmerged PR lists the Task once, not once per Workspace.
- Watch the Waiting count after a repair Run ends with the PR still closed; it should return to Waiting and notify once more.
- Check that the new partial index is used on large `work_local` tables with `EXPLAIN QUERY PLAN`.

## Swift CI repair

The Swift runner exited during `answersUseTheFullUnsignedCheckpointRange` on both this PR and its base on `main`. Both builds reused the same SwiftPM cache across different source fingerprints. The earlier passing run on the same runner image rebuilt the test object. CI now restores compiled SwiftPM tests only for an exact input key, so Swift input changes trigger a clean build. The unsigned range test remains enabled and passed locally.
