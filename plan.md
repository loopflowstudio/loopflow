# a2db7a — Refuse a parent on its unmerged PR before asking about children

## Outcome & demo

Completing a parent Work that has both open children and an unmerged PR refuses on the PR without asking a moot question about its children:

- **Desktop, single blocked parent:** click Complete → no `CompleteChildrenSheet` → window Notice shows `<title> couldn't be completed: Task <label> cannot complete: its pull request has not merged; merge it or abandon the Task`; selection stays intact.
- **Desktop, PR merged on GitHub since last status read (recorded phase still open):** click Complete → Machine reconciles PR fresh from GitHub → marks PR merged and returns `open_children` → Desktop re-previews and opens `CompleteChildrenSheet`. Never a false refusal.
- **Desktop, mixed batch (blocked parent + askable parent):** sheet lists only the askable parent; answering completes the askable parent and posts the PR refusal Notice for the blocked parent.
- **CLI:** bare `lf work complete <parent>` reports the PR refusal sentence immediately instead of printing the `--children` prompt first.

## Completed passes

- Machine and CLI, `ac73e4871f`. The preview checks `TaskPr::blocks_completion` after direct children and before descending. The write confirms published PRs before checking the choice. Protocol 67 stays unchanged.
- Desktop, `4c369c9c3f`. Existing triage handles both refusal and re-preview. Added navigation tests and the rendered `work-notice-parent-pr` scene.
- Docs and release note, `54156f847b` and `845d88192a`. A refresh can record PR observations even on refusal. Children stay open and the parent queues no completion.

## Verification

All 13 focused Rust tests and 7 Desktop tests passed. The CLI test invokes the built `lf work complete INF-123` against a disposable store with a stubbed open GitHub PR. The PR tests live in the library target. The schema from `lf server describe --json` matched the fixture byte for byte. SQLite used the task ID and sequence index for the active PR lookup. Full suites remain with CI.

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::children::completion_tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib -- ops::task::tests::an_unmerged_parent ops::task::tests::a_child_choice_on_an_unmerged_leaf ops::task::tests::abandoning_children_waits ops::task::tests::a_completion_refused_inside < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') LOOPFLOW_TEST_LF="$PWD/target/debug/lf" cargo test -p loopflow --lib pr_tests::task_complete_ < /dev/null
uv run python scripts/loopflow-dev.py screenshots
scripts/test_desktop.sh --skip-build --filter 'WorkDesktopNavigationTests/(unmergedParent|freshlyMergedParent|mixedBatchAsks|parentQuestionHolds|mixedDestinations|unseenGrandchild|selectedChildCompletes)'
```

Inspected 15 PNGs under `.lf/scratch/screenshots/` for both `desktop-work-notice-*` scenes and all three `desktop-complete-children*` sheets in Loopflow Dark, Loopflow Light and Terracotta. The new 840×560 Notice fits in two lines with no clipping in each theme. The title repeats in the fixture. The existing shared sentence is unchanged.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Brief's mechanism vs the plan's (challenge to a recorded brief, reversible).** The brief asks for a refusal sentence in `work.completion` from the recorded PR phase. The plan keeps the outcome and has `work.complete` say it after a fresh GitHub read. Concept review agrees with the plan: the preview names questions, the write gives verdicts, and the live store shows the state is only ever transient around a merge. No wire change, so adding `refused` later costs one protocol bump and nothing else. Detail in `.lf/scratch/questions.md` #1.
- **Move button can name the wrong destination in a nested selection (note, no real case).** With blocked parent `Q` and its child parent `P` both selected, the sheet says `P`'s children move to the nearest open ancestor outside the selection, but `Q` stays open and receives them. The live store has no parent with an unmerged PR today, so no such chain exists. Fix if it shows up: leave blocked parents out of the set `rehome_destination_in` skips, about ten lines and one test in `children.rs`.
- **Refusal sentence for a PR that was never published (note).** `completion_refusal` says "its pull request has not merged; merge it or abandon the Task" for a `Working` row too, where there is no pull request to merge. This change makes that sentence the first thing Desktop shows. No open parent is in that state today. Separate outcome if it appears: one sentence variant in `completion_refusal`, shared by CLI, `lf status` and retirement.
- **Loopflow Mobile** still asks from its local child count and learns of the PR after the choice; tracked in `2349e4`.
