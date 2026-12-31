# a2db7a — Refuse a parent on its unmerged PR before asking about children

## Outcome & demo

Completing a parent Work that has both open children and an unmerged PR refuses on the PR without asking a moot question about its children:

- **Desktop, single blocked parent:** click Complete → no `CompleteChildrenSheet` → window Notice shows `<title> couldn't be completed: Task <label> cannot complete: its pull request has not merged; merge it or abandon the Task`; selection stays intact.
- **Desktop, PR merged on GitHub since last status read (recorded phase still open):** click Complete → Machine reconciles PR fresh from GitHub → marks PR merged and returns `open_children` → Desktop re-previews and opens `CompleteChildrenSheet`. Never a false refusal.
- **Desktop, mixed batch (blocked parent + askable parent):** sheet lists only the askable parent; answering completes the askable parent and posts the PR refusal Notice for the blocked parent.
- **CLI:** bare `lf work complete <parent>` reports the PR refusal sentence immediately instead of printing the `--children` prompt first.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::children::completion_tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test work pr_tests:: < /dev/null
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests'
uv run python scripts/loopflow-dev.py screenshots
```

Additionally, against a scratch store containing a parent with one open child and an unmerged active PR row, `lf work complete <parent>` exits non-zero with `cannot complete: its pull request has not merged` (not `say what happens to it`).

## Noun inventory

| Noun | Disposition | Rationale |
|---|---|---|
| `CompletionPreview` (`work.completion` payload) | **survives** | Wire shape unchanged (protocol 67). Its one job is naming the questions to ask: `parents` now means selected parents whose children need a choice, so a parent whose recorded active PR is unmerged is left out. The verdict on that parent stays with `work.complete`, which reads GitHub fresh. The doc comment on `parents` changes with the meaning (see Pass 1). |
| `CompletionPreview.refused` / per-parent refusal wire field (brief proposal) | **deleted** | Dropped after probe: nothing reconciles PR phase in the background (`reconcile_task_pr` / `reconcile_checkout_pr` run only on commands). Skipping `work.complete` from recorded PR phase would falsely refuse PRs merged via GitHub auto-merge or the browser and prevent healing (`docs/work.md:539`). Live store on 2026-12-31: 125 open parents with open children, 123 with no PR row, 2 recorded merged, 0 recorded unmerged. The state only exists between publish and merge, so someone clicking Complete on such a parent has most likely just merged it, which is the case a recorded sentence gets wrong. |
| Protocol revision 68 | **deleted** | Avoided by keeping `CompletionPreview` unchanged; prevents an unnecessary hard-cutover bump right after protocol 67 (PR #2491). |
| `completion_refusal` (`loopflow-execution`) | **survives** | Canonical PR refusal sentence shared by `task_complete`, `lf status`, and retirement. Not duplicated or moved into `loopflow-storage`. |
| `unmerged(pr)` (`loopflow-storage`, private helper beside `merged`) | **collapsed** | Replaces the two inline `pr.phase() != PrPhase::Merged` checks in `complete_task` / `complete_task_now` and drives `completion_preview`'s omission check. |
| `SqliteStore::open_task_child_count` | **survives** | Existing query; distinguishes parent plain-`conflict` refusal from leaf pending-completion queuing inside `task_complete`'s PR refusal branch. |
| `SqliteStore::check_completion_children` | **survives** | Validates `ChildChoice` coverage before `live_abandon_refusal` and again inside `complete_task_now`'s write lock; drops the obsolete "before PR reconciliation" ordering. |
| `WorkWindow.applyTriage` / `canCompleteWithoutAsking` / `CompleteChildrenSheet` / `NoticeCenter` | **survives** | Unchanged Swift production code: already proceeds to bare `work.complete` when `preview.parents` is empty, posts write-refusal Notices, and re-previews on `open_children`. |

**Migration-only pieces:** None (no SQLite migration, no wire revision bump).

## Source of truth & affected surfaces

- **Canonical PR state:** `pull_requests` table (`active_task_pr_on` in SQLite), reconciled fresh from GitHub only on explicit commands (`task_complete` calls `reconcile_task_pr_observation(..., PrReadFreshness::Fresh)` for published unmerged PRs).
- **Machine `work.completion` (`SqliteStore::completion_preview`):**
  - Reads one SQLite savepoint with no GitHub contact.
  - For each eligible selected Work, collects unselected open descendants into a local `subtree` vec. If `children.is_empty()` or `unmerged(active_task_pr_on(&tx, id)?.as_ref())` is true, skips the parent without appending `subtree` to `descendants` (keeping blocked subtrees out of `descendants`, `all_merged`, and `open_grandchildren`).
  - Absent active PR (`None`, e.g., an unplaced planning Task or Area) has `unmerged(None) == false` and still prompts for open children.
  - Absent registry returns the same empty `CompletionPreview` as today.
  - Nested selection edge case: if a blocked parent `Q` and its ready child `P` are both selected (`Q -> P -> C`), `Q` stays in `selected` for `rehome_destination_in` (matching existing recovery when any selected parent fails a write: `P` rehomes `C` to `Q`, then `Q` reconciles/fails with a Notice). If ready parent `Q` and blocked child `P` are both selected (`Q -> P -> C`), `P` fails with PR conflict and stays open, `Q` returns `open_children`, and Desktop re-previews `[Q]` showing `P` under `Q`.
- **Machine `work.complete` & CLI `lf work complete` (`ops::task::task_complete`):**
  - Flow becomes:
    ```
    task_work_status (Done / Abandoned)
      → load active PR & reconcile fresh if published && phase != Merged
      → if refusal (degraded GitHub or completion_refusal):
          if open_task_child_count(&task.id) > 0 → Err(refused(refusal))  // plain conflict, no data.reason, nothing queued
          else → queue pending completion + Err(task_error(refusal))      // leaf wait-for-merge preserved
      → open = check_completion_children(&task.id, children)              // open_children conflict if stale seen
      → if open && children.is_none() → Err(open_children_error(open_children_refusal))
      → if open && Abandon → live_abandon_refusal
      → complete_task_now (re-verifies PR and children under IMMEDIATE write lock)
    ```
  - Absent/unreachable GitHub during reconciliation sets `Observation::Degraded { reason }` and fails closed with `Err(refused(reason))` for parents (writing nothing).
  - Decision carried from 84e1cb ship-review: leaf wait-for-merge queuing stays consistent across CLI and Desktop batches.
- **Loopflow Desktop (`swift/LoopflowMac/Work/WorkWindow.swift`):**
  - Both sidebar **Complete** (`WorkSidebarView`) and Review **Open merged** (`WorkReviewView`) route through `window.triage(.complete, works:)`.
  - No production Swift edits required; covered by `WorkFixtureTransport`, `WorkDesktopNavigationTests`, and rendered snapshot `work-notice-parent-pr`.
- **Sibling surfaces:**
  - **Loopflow Mobile (`swift/LoopflowiOS/WorkListView.swift`):** currently prompts from local `row.openChildren > 0` without calling `work.completion` and sends `seen: null`. Tracked separately in `2349e4`; inherits this preview behavior automatically upon adopting `work.completion`.
  - **`work.abandon` / `lf abandon`:** unaffected; abandoning a Task with an unmerged PR is explicitly allowed (the PR refusal sentence itself points to abandoning).
  - **Chat vs work session launches:** unaffected (Work completion lifecycle only).

## Boundaries & security

- **Latency & scale:** `completion_preview` remains one SQLite savepoint with zero network I/O. Checking `children.is_empty()` before `active_task_pr_on` avoids querying `pull_requests` for leaves in large batch selections. `task_complete` makes at most one fresh GitHub REST read for a published unmerged PR (same as completing a leaf today) and zero GitHub reads for `Working` (unpublished) PRs or PR-less Tasks.
- **Recovery:** If a PR merged externally while recorded open, bare `work.complete` heals SQLite to `Merged` and returns `open_children`, triggering Desktop's existing re-preview so no child is ever settled unseen. If a child arrives or closes during the GitHub read, `open_task_child_count` / `check_completion_children` / `complete_task_now` under the write lock reflect the post-read state.
- **Security & privacy:** No changes to auth, secrets, credential forwarding, outbound data destinations, mobile/Tailscale server auth, or install/release publishing. `lf security-review` is not needed.

## What goes

- Delete the obsolete "check the choice before PR reconciliation" ordering rule:
  - Update the doc comment on `SqliteStore::check_completion_children` in `rust/loopflow-storage/src/sqlite/children.rs`.
  - Replace the matching sentence in `docs/server.md` ("The Machine checks the choice before PR reconciliation…").
- **Exclusions (do not add or change):**
  - No `refused` field on `CompletionPreview`, no new or changed fixtures under `rust/loopflow-execution/tests/fixtures/dto/server/`, no protocol 68 bump. The only fixture that moves is the regenerated `description` in `tests/fixtures/dto/server_schema.json`.
  - No production Swift changes in `swift/Loopflow/` or `swift/LoopflowMac/` or `swift/LoopflowiOS/`.
  - No rewrite of `completion_refusal` / `triageFailure` Notice wording (judge the existing doubled wording on the rendered `work-notice-parent-pr` screenshot; see `.lf/scratch/questions.md`).

## Passes

One PR, three focused passes (riskiest first):

### Pass 1 — Machine preview omission, `task_complete` reorder, and Rust tests
1. **`rust/loopflow-storage/src/sqlite/children.rs`:**
   - Add private `fn unmerged(pr: Option<&TaskPr>) -> bool { pr.is_some_and(|pr| pr.phase() != PrPhase::Merged) }` beside `merged`.
   - Reuse `unmerged` in `complete_task` and `complete_task_now`.
   - In `completion_preview`, collect each parent's descendants into a local `subtree` vec and skip the parent when `children.is_empty() || unmerged(active_task_pr_on(&tx, id)?.as_ref())`, extending `descendants` only when kept.
   - Update `check_completion_children` doc comment ("Check the choice before live-work checks. Repeat under the write lock.").
   - `rust/loopflow-model/src/contract/work.rs`: reword the doc comment on `CompletionPreview.parents` (today "Selected parents with unselected open children, in request order.") to say it lists the parents whose children need a choice and leaves out a parent whose recorded PR has not merged. That text is pinned as a `description` in `tests/fixtures/dto/server_schema.json`; regenerate it with `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`. `scripts/check_repo_rules.py` treats `description` as an annotation, so the wire shape and revision 67 stand.
   - Add `completion_tests` covering: unmerged (`Working` and `Open`) parent omitted and its subtree excluded from `descendants`, `all_merged`, and `open_grandchildren`; mixed batch with unmerged + askable parent evaluates `all_merged` only on kept descendants; marking the PR `Merged` brings the parent back into `preview.parents`; PR-less parent remains in `preview.parents`.
2. **`rust/loopflow-execution/src/ops/task.rs`:**
   - Reorder `task_complete` so active PR load + fresh reconciliation + refusal check run before `check_completion_children`. Inside the refusal branch, check `store.sqlite.open_task_child_count(&task.id).map_err(task_error)? > 0`: parents return `Err(refused(refusal))` (plain `conflict`, no `data.reason`, nothing queued); leaves still queue pending completion.
   - Add tests in `rust/loopflow-execution/src/ops/task/tests.rs`: parent with open child and unmerged PR refuses with the PR sentence and `error.data == None` for `children: None`, stale `seen: Some(vec![])`, and `seen: None`, queues nothing pending, and leaves child open; existing `a_child_choice_on_an_unmerged_leaf_still_requests_completion` keeps passing.
   - Add a test in `rust/loopflow/tests/work/pr_tests.rs` (reusing `gh_merged_pr_script()`): parent with open child and warm recorded `Open` PR whose PR merged on GitHub reconciles fresh to `Merged` and returns `conflict` with `data.reason = "open_children"` (and `completion_preview` now returns the parent).

### Pass 2 — Desktop navigation tests and rendered snapshot verification
1. **`swift/LoopflowTests/WorkFixtureTransport.swift`:**
   - Add `private var unmerged: Set<WorkId> = []` and `func setUnmerged(_ ids: [WorkId])`.
   - In `completionPreview`, skip any parent in `unmerged` (before visiting its descendants).
   - In `completeWork`, invoke `triageWrite` hook first; if `unmerged.contains(work)`, throw `ServerError(code: "conflict", failure: .sentence("Task \(label) cannot complete: its pull request has not merged; merge it or abandon the Task"), data: .null)` without appending to `triageWrites`.
2. **`swift/LoopflowTests/WorkDesktopNavigationTests.swift`:**
   - Single parent with open children and unmerged PR: `triage(.complete, ...)` opens no sheet (`window.completing == nil`), posts Notice with the PR refusal sentence, keeps selection, writes nothing.
   - Merged-since-record parent: `setUnmerged([parent])` omits parent from initial preview; `handleTriageWrites` clears `unmerged` and throws `Self.openChildren` (simulating fresh GitHub reconciliation); Desktop re-previews and opens `CompleteChildrenSheet` with no Notice.
   - Mixed batch (blocked parent + askable parent): sheet lists only askable parent; answering completes askable parent and posts PR refusal Notice for blocked parent.
3. **`swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift`:**
   - Add scene `workNoticeParentPr = "LoopflowMac.WorkWindowView · Parent PR not merged"` (`work-notice-parent-pr`, `840×560`) beside `work-notice-refusal`: call `transport.setUnmerged([task])`, run `await window.triage(.complete, works: [task])`, assert `window.completing == nil` and Notice visible.
   - Render screenshots via `uv run python scripts/loopflow-dev.py screenshots` and inspect `work-notice-parent-pr`, `work-notice-refusal`, and `complete-children*` PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

### Pass 3 — Documentation and release note (drafted in `write-docs`)
- `docs/server.md` — updated "Previewing and settling open children": omitted parents with a recorded unmerged active PR from `work.completion` (`descendants`, `all_merged`, `open_grandchildren` scoped to kept `parents`) and documented PR-first fresh reconciliation + plain `conflict` before `open_children` in `work.complete`.
- `docs/surfaces.md` — updated "Changes show at once": documented Desktop skipping unmerged parents from the sheet, posting the refusal Notice on fresh check, and opening the sheet when a skipped parent's PR merged on GitHub.
- `docs/work.md` — updated "Finish" (with CLI refusal example) and "Membership and lifecycle": documented `lf work complete` checking a published PR fresh from GitHub and refusing on an unmerged PR (or unreachable GitHub) before listing open children.
- `release/unreleased/protocol-67-completion-preview.md` — added the unmerged-PR omission in `work.completion` and PR-first check order in `work.complete`.

## Visual Intent

- **Chrome budget.** Zero chrome added (`WindowHeader`, `PaneHeader`, and composer geometry are unchanged). One moot `CompleteChildrenSheet` presentation is removed from this path; the existing bottom window `NoticeView` carries the refusal.
- **Hierarchy.** The Work window remains unchanged in a one-second squint (`Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` untouched). The existing `Notice` overlay is the only new ink and auto-dismisses after six seconds.
- **Surfaces and themes.** Reuses `NoticeView` / `NoticeCenter` and `CompleteChildrenSheet` from `LoopflowDesign` as-is with zero new tokens, colors, or surfaces; the refusal uses the existing failure treatment across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect rendered PNGs for `work-notice-parent-pr`, `work-notice-refusal`, and `complete-children*` in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (checking in particular whether the doubled refusal wording reads cleanly within the Notice's 3-line wrap).

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Brief's mechanism vs the plan's (challenge to a recorded brief, reversible).** The brief asks for a refusal sentence in `work.completion` from the recorded PR phase. The plan keeps the outcome and has `work.complete` say it after a fresh GitHub read. Concept review agrees with the plan: the preview names questions, the write gives verdicts, and the live store shows the state is only ever transient around a merge. No wire change, so adding `refused` later costs one protocol bump and nothing else. Detail in `.lf/scratch/questions.md` #1.
- **Move button can name the wrong destination in a nested selection (note, no real case).** With blocked parent `Q` and its child parent `P` both selected, the sheet says `P`'s children move to the nearest open ancestor outside the selection, but `Q` stays open and receives them. The live store has no parent with an unmerged PR today, so no such chain exists. Fix if it shows up: leave blocked parents out of the set `rehome_destination_in` skips, about ten lines and one test in `children.rs`.
- **Refusal sentence for a PR that was never published (note).** `completion_refusal` says "its pull request has not merged; merge it or abandon the Task" for a `Working` row too, where there is no pull request to merge. This change makes that sentence the first thing Desktop shows. No open parent is in that state today. Separate outcome if it appears: one sentence variant in `completion_refusal`, shared by CLI, `lf status` and retirement.
- **Doubled Notice wording.** `<title> couldn't be completed: Task <label> cannot complete: …` is now the primary Desktop surface for this refusal instead of a rare follow-up. Judge on the rendered `work-notice-parent-pr` screenshot (`questions.md` #2).
- **Unmerged predicate has two owners.** After this change `unmerged(pr)` in `loopflow-storage` and `completion_refusal(pr).is_some()` in `loopflow-execution` both spell `phase() != Merged`. A `TaskPr` method would give one owner; small, separate cleanup.
- **Loopflow Mobile** still asks from its local child count and learns of the PR after the choice; tracked in `2349e4`.
