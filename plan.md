# Completion refusal reads once and names the PR's actual phase

Task `20d976`. Small, indivisible change (~150 lines across Rust, Swift test fixtures/assertions, and one doc example) landing in one PR on the `desktop` flow.

## Outcome & demo

Every completion refusal names what the active PR row actually is (`Working`, `Publishing`, `Open`, or `Abandoned`) with the pull request as the subject and no `Task <id> cannot complete:` wrapper:

| `PrPhase` | `pr.github()` | Refusal sentence |
| --- | --- | --- |
| `Working` | none | `No pull request has been published; publish and merge one, or abandon the Task` |
| `Publishing` | none | `The pull request has not opened; merge it once it does, or abandon the Task` (covers a failed publish too, where the row's action reads `retry publication`) |
| `Open` | `Some(n)` | `PR #{n} has not merged; merge it or abandon the Task` |
| `Open` / `_` (`#[non_exhaustive]`) | `None` | `The pull request has not merged; merge it or abandon the Task` |
| `Abandoned` | `Some(n)` | `PR #{n} was closed without merging; publish again or abandon the Task` |
| `Abandoned` | `None` | `The pull request was closed without merging; publish again or abandon the Task` |
| `Merged` | any | `None` |

No trailing period: `completion_pending_text` adds `. Retry: …`, CLI prints `Error: {sentence}`, and existing stored pending reasons have no trailing period.

What appears on screen:

- CLI: `Error: PR #1979 has not merged; merge it or abandon the Task`
- Desktop / Mobile Notice (`Notice.write`): `Resume after sleep couldn't be completed: PR #1979 has not merged; merge it or abandon the Task` (replaces the doubled `Resume after sleep couldn't be completed: Task Resume after sleep cannot complete: its pull request has not merged; …`)
- Pending completion (`completion_pending_text`): `Completion pending: PR #1979 has not merged; merge it or abandon the Task. Retry: lf task complete LOO-12`, derived from the PR row as it stands now: a request made before publishing reads the `Open` sentence once the PR opens, and a store upgraded mid-wait never shows the old doubled text.

**Headless acceptance check:**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::tests::completion < /dev/null
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|OffscreenSnapshotHarnessTests'
uv run python scripts/loopflow-dev.py screenshots
```

The Rust phase test proves all five `PrPhase` variants (including `Abandoned` with and without a GitHub PR number on an open Task) produce their exact sentences and `None` for `Merged`; the Swift tests assert the exact single-framed Notice text; and the `work-notice-parent-pr` PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` show `<title> couldn't be completed: PR #1979 has not merged; merge it or abandon the Task` with no doubled frame or truncation.

## Passes

Pass 1 complete in `2dfc9b0a46` with the doc example in `c467054d97`. All 12 focused Rust tests, 3 Desktop navigation tests and 97 screenshot cases passed. Inspected all three `.lf/scratch/screenshots/desktop-work-notice-parent-pr-narrow-*.png` images at 840×560. The fixture uses “Resume after sleep” and the pause/resume CLI test opens PR #42.

Built concept review at `0bb41ecfca`: outcome holds, no review targets raised. Reran `commands::waves::tests` (19 pass) after the compress commit.

## Deferred findings

For `ship-review`; none blocks this change. Detail in `.lf/scratch/concept-review.html`.

- **Pending line hides a failed GitHub read while the PR row blocks.** `task_complete` and `settle_completion` store the read error (`ops/task.rs:2446`, `:2842`), but `completion_pending_text` prints the PR sentence whenever the row is unmerged. The failing command still prints the real error; `lf work show` afterwards does not. Showing both needs a typed stored reason, not a string. Note, not a fix.
- **Notice fixture names PR #1979 on a scene whose Workspace still offers Publish.** It tests framing, not phases. Note.
- **Two recoveries for a closed PR.** The row action (`ops/task_actions.rs:167`) says `reopen the same PR or abandon the Task`; the refusal says `publish again or abandon the Task`. Both are true; only `publish again` works for a closed row with no GitHub number. Aligning the row action is about five lines plus pinned test strings.
- **Queued leaf completion reads as a failure** (question 5): `Error:`, `couldn't be completed`, and `Retry: lf task complete …` for a request that settles on merge. Also the retry names `lf task complete` where docs say `lf work complete`.
- **At the end with a Workspace and no diff.** A held Task reads ``Task is at the end. `lf task complete X` finishes it.`` and the command then refuses on its `Working` row (`task_graph_launch_tests.rs:205-215`). Whether an unpublished row with nothing to deliver should block completion is a rule change.

