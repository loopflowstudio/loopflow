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
- Desktop / Mobile Notice (`Notice.write`): `Pair a second Mac couldn't be completed: PR #1979 has not merged; merge it or abandon the Task` (replaces the doubled `Pair a second Mac couldn't be completed: Task Pair a second Mac cannot complete: its pull request has not merged; …`)
- Pending completion (`completion_pending_text`): `Completion pending: PR #1979 has not merged; merge it or abandon the Task. Retry: lf task complete LOO-12`, derived from the PR row as it stands now: a request made before publishing reads the `Open` sentence once the PR opens, and a store upgraded mid-wait never shows the old doubled text.

**Headless acceptance check:**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::tests::completion < /dev/null
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|OffscreenSnapshotHarnessTests'
uv run python scripts/loopflow-dev.py screenshots
```

The Rust table test proves all five `PrPhase` variants (including `Abandoned` with and without a GitHub PR number on an open Task) produce their exact sentences and `None` for `Merged`; the Swift tests assert the exact single-framed Notice text; and the `work-notice-parent-pr` PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` show `<title> couldn't be completed: PR #1979 has not merged; merge it or abandon the Task` with no doubled frame or truncation.

## Noun inventory

| Noun | Disposition | Role |
| --- | --- | --- |
| `completion_refusal(pr, identifier)` `identifier` parameter & `Task {id} cannot complete:` lead | **deleted** | Every reader frames the Task itself (or the caller just passed the ID to `lf work complete`). Removing the parameter prevents doubled frames without client-side stripping. |
| `completion_refusal(pr: Option<&TaskPr>) -> Option<String>` | **survives** | Canonical Rust source of the PR completion-refusal sentence, keyed by `pr.phase()` and `pr.github()`. |
| `TaskPr::blocks_completion` | **survives** | Canonical boolean predicate (`phase() != PrPhase::Merged`) used by storage (`children.rs`), retirement (`retirement.rs`), and the `task_complete` GitHub-refresh guard. Unchanged. |
| `task_completion_refusal` | **survives** | Async helper loading `store.active_task_pr(&task.id)` and delegating to `completion_refusal(pr.as_ref())`. |
| `PrPhase` (`Working`, `Publishing`, `Open`, `Merged`, `Abandoned`) | **survives** | Existing `#[non_exhaustive]` phase enum driving the refusal wording; no new enum or wrapper. |
| `Notice.write` / `FailureText.join` (Swift) | **survives** | Existing Desktop and Mobile write-failure framing (`"<title> couldn't be completed: <sentence>"`). Unchanged; zero production Swift edits. |
| `TaskActionEvidence.completion_refusal: Option<&str>` | **deleted** | Unreadable: `finished_action` runs only when `Finished::of` holds (PR merged, or no PR at `end`), where the refusal is always `None`. Its one live reader, `derive_task_condition` (`waves.rs:2331`), needs a boolean and takes it from `status` and `latest_pr_phase` in the same evidence. |
| `work_local.completion_error` as the PR sentence | **collapsed into a read** | Still written, and still the source for non-PR reasons (GitHub unreachable, superseded). While the PR blocks, readers print `completion_refusal(pr)` instead of the stored copy. |
| `WorkFixtureTransport` refusal sentence | **collapsed** | One literal, `PR #1979 has not merged; merge it or abandon the Task`. Every Swift test and screenshot scene sets `.open`; Rust's table test owns the other phases, so no Swift phase switch. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical source:** `completion_refusal(pr: Option<&TaskPr>) -> Option<String>` in `rust/loopflow-execution/src/ops/task.rs`. Invariant: `completion_refusal(pr).is_some() == pr.is_some_and(TaskPr::blocks_completion)` holds for every `PrPhase` (including future `#[non_exhaustive]` variants via `_`).
- **Verified reachability of `Abandoned`:** When a PR is closed on GitHub without merging, `reconcile_task_pr_observation` (`ops/task/delivery.rs:1190`) sets `pr.abandoned_at` while keeping `historical = 0` and the Task open; `active_task_pr_on` (`sqlite/workspaces.rs:1148`) returns that row; `blocks_completion()` returns `true`; and `reserve_workspace_pr` (`sqlite/workspaces.rs:371`) archives settled rows and creates a new PR row, so `publish again or abandon the Task` is truthful.
- **Consumers (all carry the Rust sentence verbatim, no client stripping):**
  1. `ops/task.rs` (`task_complete`, `task_completion_refusal`, `settle_completion`) → CLI `lf work complete` (`Error: {sentence}`), server RPC `work.complete` (`conflict`, `data: null`), and stored `fail_task_completion` reason surfaced by `completion_pending_text`.
  2. `ops/task/snapshot.rs` and `lf/commands/waves.rs` (`snapshot_task_detail`) → `completion_pending_text(task, &completion_refusal(pr.as_ref()).unwrap_or(stored))` → the `Completion pending:` line in `lf work show` and the pane. Both already hold the PR row. The sentence no longer enters `TaskActionEvidence`.
  3. Desktop (`WorkStore.triageFailure` → `Notice.write`) and Mobile (`WorkListView` → `PendingChanges.make` → `Notice.write`) → `"<title> couldn't be completed: <sentence>"`.
  4. `docs/work.md` (updated in place during `write-docs`, lines 566–573) — prose covers all blocking PR states and CLI example reads `Error: PR #1979 has not merged; merge it or abandon the Task`. (`release/unreleased/protocol-67-completion-preview.md` does not quote the sentence and needs no edit.)
- **Absent / error states:**
  - `pr == None` or `PrPhase::Merged` → `completion_refusal` returns `None` (no PR blocker).
  - GitHub unreachable during `task_complete` refresh → `Observation::Degraded { reason, .. }` still takes precedence over `completion_refusal` (untouched).
  - `WorkStatus::Abandoned` Task → still returns the abandoned-Task refusal before PR checks (untouched).
  - Stored `work_local` pending reasons written before this change are not migrated and are not shown while the PR blocks; the reader derives the sentence. A stored reason shows only when the current PR does not block.

## Boundaries & security

- Zero wire-shape, error-code, `data`, or schema changes (`work.complete` stays `conflict` with `data: null`; `open_children` remains the only structured reason Desktop branches on).
- Zero new I/O, queries, or allocations beyond one formatted `String`.
- `lf security-review` is not needed: pure wording change in an existing refusal string with no auth, secrets, outbound data, or untrusted input changes.

## What goes

**Deleted / replaced in this change:**
- `identifier: &str` parameter on `completion_refusal` and the `Task {identifier} cannot complete:` lead in `rust/loopflow-execution/src/ops/task.rs`, plus the label arguments at `ops/task.rs:2450` and `ops/task.rs:2887`.
- `TaskActionEvidence.completion_refusal`, the refusal branch of `finished_action` (`ops/task_actions.rs:222-226`), and every `completion_refusal: None` in evidence literals. `derive_task_condition` (`waves.rs:2331`) reads `status != Abandoned && latest_pr_phase.is_some_and(|phase| phase != PrPhase::Merged)`; its test at `waves.rs:3714` sets `latest_pr_phase: Some(PrPhase::Open)`.
- Old doubled/phase-blind refusal assertions:
  - `Working` phase tests → assert exact `Working` sentence:
    - `rust/loopflow-execution/src/ops/task/tests.rs:3089` (`an_unmerged_parent_refuses_before_checking_any_child_choice`)
    - `rust/loopflow-execution/src/ops/task/tests.rs:3112` (`a_child_choice_on_an_unmerged_leaf_still_requests_completion` — currently asserts `.contains("not merged")` against a `Working` PR)
    - `rust/loopflow/tests/work/task_graph_launch_tests.rs:215` and `:3292` (unpublished `Working` PRs)
  - `Open` phase tests → assert exact `Open` sentence with PR number:
    - `rust/loopflow/tests/session_cli_tests.rs:1113` (PR `#1995`)
    - `rust/loopflow/tests/work/pr_tests.rs:1061` and `:1349` (PR `#912`)
  - Swift fixture & exact Notice checks:
    - `swift/LoopflowTests/WorkFixtureTransport.swift:439`
    - `swift/LoopflowTests/WorkDesktopNavigationTests.swift:1042-1043` and `:1081` (become exact full-Notice equality checks)
    - `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift:469` (becomes exact full-Notice equality check)

**Exclusions (not in this change):**
- Queued leaf completion still posts a `couldn't be completed` Notice even though completion will settle once the PR merges (product behavior decision tracked in `.lf/scratch/questions.md`).
- Mobile Simulator captures: Mobile shares `Notice.write` verbatim and no Mobile view or fixture changes.

## Visual Intent

- **Chrome budget.** No chrome is added, folded, or removed. The existing floating `NoticeView` loses ~45 characters of duplicated prefix text.
- **Hierarchy.** Unchanged. The transient Notice stays above the canvas with the Work title leading and the refusal sentence following once; top-edge alignment and `Heading > Content > Control/Metadata` are untouched.
- **Surfaces and themes.** Reuses the existing `LoopflowDesign` `NoticeView` float surface with zero new primitives, color changes, or production Swift edits across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect the rendered `work-notice-parent-pr` PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm the single-framed Notice reads cleanly without truncating the reason at the narrow `840×560` viewport.

## Passes

### Pass 1: Phase-specific refusal, call sites, tests, doc example, and screenshot proof

1. Update `completion_refusal(pr: Option<&TaskPr>) -> Option<String>` in `rust/loopflow-execution/src/ops/task.rs` to match on `pr.phase()` (with `pr.github()` number and `#[non_exhaustive]` wildcard arm) and drop the `identifier` argument. Delete `TaskActionEvidence.completion_refusal` and its dead branch; move the `snapshot.rs` and `waves.rs` calls to feed `completion_pending_text` as in consumer 2.
2. Add a table test in `rust/loopflow-execution/src/ops/task/tests.rs` covering `None`, `Working`, `Publishing`, `Open`, `Abandoned` (with and without GitHub PR number), and `Merged`, plus verifying an `Abandoned` active row on an open Task reaches `task_complete`'s refusal path, and that a completion requested on a `Working` row reads the `Open` sentence in `completion_pending` after the PR opens.
3. Update the existing Rust unit/integration test assertions (`ops/task/tests.rs`, `session_cli_tests.rs`, `work/pr_tests.rs`, `work/task_graph_launch_tests.rs`). (`docs/work.md` is already updated.)
4. Update `WorkFixtureTransport.swift:439` to throw the one `Open` literal (`PR #1979 has not merged; merge it or abandon the Task`), tighten `WorkDesktopNavigationTests.swift` and `OffscreenSnapshotHarnessTests.swift` to exact Notice text assertions, run focused Rust + Swift tests, render `uv run python scripts/loopflow-dev.py screenshots`, and inspect `work-notice-parent-pr` in all three themes.

## Deferred findings

For `ship-review`; none blocks this change. Detail in `.lf/scratch/concept-review.html`.

- **Two recoveries for a closed PR.** The row action (`ops/task_actions.rs:167`) says `reopen the same PR or abandon the Task`; the refusal says `publish again or abandon the Task`. Both are true; only `publish again` works for a closed row with no GitHub number. Aligning the row action is about five lines plus pinned test strings.
- **Queued leaf completion reads as a failure** (question 5): `Error:`, `couldn't be completed`, and `Retry: lf task complete …` for a request that settles on merge. Also the retry names `lf task complete` where docs say `lf work complete`.
- **At the end with a Workspace and no diff.** A held Task reads ``Task is at the end. `lf task complete X` finishes it.`` and the command then refuses on its `Working` row (`task_graph_launch_tests.rs:205-215`). Whether an unpublished row with nothing to deliver should block completion is a rule change.

