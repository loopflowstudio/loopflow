# Open questions — 20d976

## Assumed, reversible

1. **The CLI error stops naming the Task.** `lf work complete LOO-12` prints
   `Error: PR #1979 has not merged; merge it or abandon the Task`. Assumed fine because the command
   takes one identifier and the PR number is the new fact. The alternative (`LOO-12's pull request
   has not merged; …`) would repeat the Task in Desktop Notices (title, then identifier).

2. **"Publish and merge one" for a Working row.** Assumed the primary path forward is publishing.
   Releasing the Workspace also clears an unpublished row (`release_task_workspace_in`), so a Task
   with nothing to deliver has a third way out that the sentence leaves implicit to stay concise.

3. **The pending line derives its sentence from the current PR row.** Concept review found the
   phase-specific sentence can go stale in `work_local.completion_error` (request on a `Working`
   row, then publish), and that `TaskActionEvidence.completion_refusal` is unreadable. Assumed:
   delete the evidence field and have the two pending readers print `completion_refusal(pr)` while
   the PR blocks. The alternative keeps the stored snapshot and accepts stale or pre-upgrade text
   until the merge.

4. **`Publishing` reads `The pull request has not opened; merge it once it does, or abandon the
   Task`.** `Publishing` also covers a failed publish, so "is still being published" could be false.

- **Scope of the compression pass.** Keep every sentence and completion rule. The CLI can share
  presentation, merge request and CI facts from the open PR because both consumers read those
  facts only for `PrPhase::Open`. Keep the full phase for pending completion and Task status.

- **Breakpoint test setup.** Treat migration replay as fixture setup and finish it before starting
  the review server. The test still checks resume and worker execution through the served CLI.

## Resolved by code probe

- **Abandoned active rows on open Tasks reach `completion_refusal` and can be republished.**
  `reconcile_task_pr_observation` (`ops/task/delivery.rs:1190`) sets `abandoned_at` while keeping
  `historical = 0` and the Task open; `active_task_pr_on` (`sqlite/workspaces.rs:1148`) returns it;
  `blocks_completion()` is `true`; and `reserve_workspace_pr` (`sqlite/workspaces.rs:371`) archives
  settled rows and creates a new PR row (reopening on GitHub also clears `abandoned_at`). Both
  `Abandoned` arms (with and without a GitHub PR number) stay in `completion_refusal`.

- **Screenshot title.** The first capture identified the actual parent as `Resume after sleep`. Pin that title in the full Notice assertion and keep the current scene. `Pair a second Mac` is a different fixture.

## Genuinely open, not decided here

5. **A queued leaf completion is reported as a failure.** For a leaf with an unmerged PR,
   `task_complete` queues the request and returns the refusal; the Task completes when the merge is
   observed. Desktop shows `couldn't be completed`, and the sentence says `merge it or abandon the
   Task` without saying completion will follow. Whether that should read as "will complete when PR
   #N merges" is a product question about queued completion, outside wording polish.
