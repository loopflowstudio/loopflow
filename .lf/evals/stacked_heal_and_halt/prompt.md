Two linked bugs caused a stacked Task (LOO-669) to loop `demo -> gate -> land` 38 times in Auto-Ship:

1. **Stale stacked fork base after parent squash-merge:** When a stacked Task's parent PR squash-merges into `main` and the child branch is rebased onto `main`, the child's `HEAD` contains the parent's `merge_commit` but no longer contains the parent's pre-squash tip commit that was recorded as the child's base. Every sync then fails with `UnsafeSyncBase`.
   - Fix `task_stack` so when the parent PR has merged and the child's `HEAD` contains the parent's `merge_commit`, it uses that merge commit as the fork base so sync and land proceed normally.
   - Keep the fail-closed invariant: a child whose `HEAD` contains neither the recorded base nor the parent's merge commit must still be refused by `validate_fork_base`.

2. **Infinite Auto-Ship retries on repeated identical failures:** `lf task run` makes up to 3 attempts, and Auto-Ship (`lf ship`) kept restarting the exact same deterministic refusal forever.
   - When all attempts of a Task run fail with the same failure cause, end the run with a distinct repeated-failure error carrying that cause.
   - In `lf ship`, withdraw Auto-Ship on that repeated failure, record the reason in the Task's history (`Stopped shipping: Loopflow: <cause>`), and do not kill the ship process it is running inside so the command finishes cleanly and `lf ship --stop` afterwards reports the Task is not shipping. Failures whose cause changes between attempts keep normal retries.
