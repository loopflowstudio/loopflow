# Abandon Work in Loopflow Desktop

## Outcome & demo

Loopflow Desktop's sidebar triage bar adds **Abandon…** alongside **Unattend**, **Pause**, and **Complete**. Selecting one or more Work rows and clicking **Abandon…** previews open children with `work.completion { ending: "abandon" }` and always opens `EndWorkSheet` before writing, naming the consequence (cancels the Work, closes its PRs, deletes its branches) and offering **Abandon Work** (no open children) or child settlement (**Abandon Children** / **Finish Children** / **Move Children to …**) with `.destructive` buttons and no Return default. Confirming writes `work.abandon { children }` children-first without adding to ⌘Z or posting a Reopen Notice; canceling keeps the selection and writes nothing; an `open_children` refusal re-previews and reopens the sheet for the refused parents without settling anything.

**Headless acceptance check:**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkReviewTests|LiveWorkTransportTests|DesignDisciplineTests|DesignRatchetTests' < /dev/null
```

Proves Desktop builds, the new controller/sheet tests pass against both `WorkFixtureTransport` and a live `lf` server (`LiveWorkTransportTests`), Mobile and Desktop share `WorkEnding.consequence`, and design discipline/ratchet checks stay green.

**Visual check (required before publishing):**

```bash
uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"
LOOPFLOW_SNAPSHOT_DENSITY=comfortable uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta" --skip-build --output .lf/scratch/screenshots-comfortable
```

Inspect every new and renamed PNG across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, including the sidebar triage bar in both Compact (244 pt) and Comfortable (268 pt) densities.

## Noun inventory

No SQLite migration, no wire or DTO change (`work.completion { ending }` and `work.abandon { children }` shipped in protocol 70 / #2509).

| Noun | Disposition | Reason / target |
|---|---|---|
| `WorkTriageAction.abandon` | survives | Fourth triage case (`"Abandon…"`, verb `"abandoned"`, `ending: .abandon`, `init(_ ending: WorkEnding)`). |
| `WorkWindow.ChildQuestion` | deleted | Replaced by `WorkWindow.EndingQuestion`. |
| `WorkWindow.completing` | deleted | Replaced by `WorkWindow.asking` (matches Mobile's `WorkFeed.asking`). |
| `WorkWindow.canCompleteWithoutAsking` | deleted | Replaced by `preview(_ ending:for:) -> CompletionPreview?` (nil after posting the failed-check Notice). |
| `applyTriage(confirmed:)` | never added | Asking and writing are two functions, not one function re-entered with a flag: `triage` previews and may set `asking`; `answer` writes. `applyTriage` becomes `write(_ action:, works:, children: TaskChildChoice?)` and never previews before writing. |
| `WorkWindow.answer(_:with:)` | survives | Takes `TaskChildPolicy?`; nil is the childless **Abandon Work** confirmation, the same shape as Mobile's `feed.answer(question, with: nil)`. |
| `WorkWindow.EndingQuestion` | survives | Carries `ending`, eligible `[Work]` in sidebar order (so batch headlines/names stay stable even if the feed drops a row), and `CompletionPreview` (with empty `parents` allowed for `.abandon`). |
| `WorkEnding.consequence` | survives | Single shared sentence on `swift/Loopflow/Models/WorkScopes.swift` (`nil` for `.complete`, `"Cancels the Work, closes its PRs and deletes its branches."` for `.abandon`), read by both Desktop and Mobile. |
| Mobile private consequence string | deleted | Collapsed into `WorkEnding.consequence` in `swift/LoopflowiOS/WorkListView.swift`. |
| `CompleteChildrenSheet` | deleted | Renamed to `EndWorkSheet` (`swift/LoopflowMac/Work/EndWorkSheet.swift`) because it now confirms childless abandon as well as open-children settlement. |
| `completeChildren*` snapshot scenes | deleted | Renamed to `endWorkComplete*` alongside new `endWorkAbandon*` and `sidebarTriage` scenes in `OffscreenSnapshotHarnessTests.swift`. |
| `WorkTransport.completionPreview(_:ending:)` | collapsed | Adds `ending: WorkEnding` to the existing `completionPreview` method instead of adding a second preview API. |
| `WorkTransport.abandonWork(_:children:)` | survives | Thin transport method mirroring `completeWork` / `reopenWork`, backed by existing `ServedWrite.workAbandon`. |
| Abandon undo / Reopen Notice | excluded | Not added: `work.reopen` restores planning state only, never closed PRs or deleted branches/checkouts, so advertising undo would overpromise (matches Mobile). |

Migration-only pieces: none.

## Source of truth & affected surfaces

**Canonical API (unchanged, protocol 70):**
- Read: `ServedRead.workCompletion(works: [WorkId], ending: WorkEnding) -> CompletionPreview`. On `.complete`, the Machine skips parents with an unmerged PR; on `.abandon`, it keeps them (`rust/loopflow-storage/src/sqlite/children.rs:613`).
- Write: `ServedWrite.workAbandon(work: WorkId, children: TaskChildChoice?) -> String` (plus `ServerAnswer.revisions`). Inside one immediate SQLite transaction (`abandon_task_now`), the Machine verifies `children.seen` covers every affected open descendant (returning `open_children` without mutating if anything is missing or newly filed), abandons the parent, marks merged descendants `done`, and abandons the rest. A childless Work accepts `children: nil` or a batch `TaskChildChoice` cleanly (`check_completion_children` returns `false` when zero open children exist).

**Consumers updated:**
- `swift/Loopflow/Models/WorkScopes.swift` — add `WorkEnding.consequence: String?`.
- `swift/Loopflow/Services/WorkTransport.swift` — thread `ending: WorkEnding` onto `completionPreview`; add `abandonWork(_:children:) async throws -> Revisions?`.
- `swift/LoopflowMac/Work/LiveWorkTransport.swift` — pass `ending` in `completionPreview`; implement `abandonWork` via `answer(.workAbandon(work:children:), requestID: UUID().uuidString).revisions`.
- `swift/LoopflowMac/Work/WorkStore.swift` — add `.abandon` case, `verb`, `ending`, and `init(_ ending: WorkEnding)` on `WorkTriageAction`. `canApply(.abandon, to:)` reuses the existing open / non-repository / live-Machine check with no new branch.
- `swift/LoopflowMac/Work/WorkWindow.swift` — replace `ChildQuestion` / `completing` / `canCompleteWithoutAsking` with `EndingQuestion` / `asking` / `preview(_:for:)`.
  - Ask and write are separate steps; no `confirmed` flag. Both hold `triaging` for their duration.
  - `triage(_ action:, works:)` (ask): when `action.ending` is set, filter `eligible = works.filter { store.canApply(action, to: $0) }.compactMap(store.projection.work)` and call `preview(ending, for: eligible.map(\.id))`. A nil preview returns (Notice already posted). If `ending == .abandon || !preview.parents.isEmpty`, set `asking` and return. Otherwise fall through to `write(action, works: works, children: nil)`.
  - `answer(_ question:, with policy: TaskChildPolicy?)`: guards `asking?.id == question.id`, clears `asking`, then `write(WorkTriageAction(question.ending), works: question.works.map(\.id), children: policy.map { TaskChildChoice(policy: $0, seen: question.preview.descendants) })`. It never previews first, so a childless abandon (`policy == nil`) cannot loop back into the sheet.
  - `write(_ action:, works:, children:)` loop (reverse sidebar order, children before parents): `.abandon` calls `abandonWork(id, children: answer)` and `store.confirm(id, ended: true, at: revisions)`, removes `id` from `selectedWorkIDs`, and never appends to `undoBatches` or `parents`.
  - `open_children` catch (`where action.ending != nil && error.openChildren`): collect `(work, error)` for refused rows. After the loop, re-preview only the refused parents with the same `ending`. If `!preview.parents.isEmpty`, reopen `asking` and post no Notice; if `preview.parents.isEmpty` (children cleared concurrently), post the refusal Notice and never auto-retry (matches Mobile `WorkListView.swift:198`).
  - `canTriage` and `canUndoTriage` both gate on `asking == nil`.
- `swift/LoopflowMac/Work/EndWorkSheet.swift` (replaces `CompleteChildrenSheet.swift`) — handles both endings and both `parents.isEmpty` and `!parents.isEmpty`:
  - Headline: `question.ending.question(issue:openChildren:)` where `issue` is single Work `displayName`, `"\(parents.count) parents"` for multi-parent complete (unchanged), or `"\(question.works.count) selected Work"` for multi-Work abandon.
  - List:
    - Complete: unchanged (children of single parent, or parent `textStrong` + children `text` for multi-parent).
    - Abandon, 1 Work, no open children: no list.
    - Abandon, 1 Work, open children: children in `text`.
    - Abandon, >1 Work, no open children: each selected Work in `text`.
    - Abandon, >1 Work, open children: each selected Work in `textStrong` with its open children from `preview.parents` beneath in `text`.
  - Metadata: `MetaText(consequence)` when `question.ending.consequence != nil`, followed by the child notes (`allMerged` or `openGrandchildren` + mixed-children note) whenever `!parents.isEmpty`. The two mixed-children notes name the button in both endings — `"Abandon Children also ends their open children."` and `"Abandon Children marks merged children done and abandons the rest."` — because a bare "Abandoning…" inside an abandon sheet reads as the parent's abandonment and would be false for **Move Children**. `docs/surfaces.md` already phrases it this way.
  - Buttons (same left-to-right slots as Complete):
    - Cancel: `.neutral`, `.cancelAction` (Esc), clears `window.asking = nil`.
    - No open children (abandon only): **Abandon Work** (`.destructive`, no `.defaultAction`), calling `window.answer(question, with: nil)`.
    - Open children, `allMerged`: **Move Children to …** + **Finish Children**. Under `.complete`: `.neutral` + `.accent` (`.defaultAction`). Under `.abandon`: both `.destructive`, no `.defaultAction`.
    - Open children, `!allMerged`: **Abandon Children** + **Move Children to …**. Under `.complete`: `.destructive` + `.accent` (`.defaultAction`). Under `.abandon`: both `.destructive`, no `.defaultAction`.
- `swift/LoopflowMac/Work/WorkWindowView.swift` — bind `.sheet(item: $window.asking)` to `EndWorkSheet`.
- `swift/LoopflowMac/Work/WorkSidebarView.swift` — triage bar renders all four `WorkTriageAction` cases plus **Clear** (disabled when `window.triaging || window.asking != nil`). Width probe: at Compact (244 pt, 228 pt inner) and Comfortable (268 pt, 252 pt inner), five `LoopflowButtonStyle(.quiet)` buttons (`Spacing.sm` horizontal padding each) need ~294 pt and clip in a single `HStack`. Wrap the bar in `ViewThatFits(in: .horizontal)` with `.fixedSize()` on each button: single-row fallback when wide, two-row layout (`Unattend · Pause · Complete` over `Abandon…` + `Spacer` + `Clear`) at sidebar width.
- `swift/LoopflowiOS/WorkListView.swift` — replace the private consequence string literal with `ending.consequence`.
- `swift/LoopflowTests/WorkFixtureTransport.swift` — update `completionPreview(_:ending:)` (`ending == .abandon || !hasUnmergedPR(id)`), add `abandonWork(_:children:)` recording `("abandon", work, children)` and ending the Work with `reason: "abandoned"`.
- `docs/surfaces.md` and `docs/work.md` — update Desktop triage bar, End Work / open-children sheet behavior, and remove stale statements that only Mobile abandons Work or asks before abandoning.

**Absent & error states:**
- Preview fails (offline Machine / transport error): posts `"Couldn’t check open children"` Notice, keeps selection, writes nothing, `asking` remains `nil`.
- Write refused with `open_children`: nothing settled for that parent; re-previews and reopens sheet with fresh descendants, or posts refusal Notice if no open children remain.
- Write refused for other reason (e.g. live running descendant or already done): posts `"<Work> couldn't be abandoned: …"` Notice and leaves that row in selection.
- Unconfirmed write after lost link: `LiveWorkTransport.answer` retries with the same `requestID` for up to 60 s, then throws `UnconfirmedWrite`; Notice reports `"may not have been abandoned"`.
- Retained checkout (dirty worktree): `work.abandon` returns only the label string today; retained checkouts stay a protocol follow-up (not fabricated client-side).

## Visual Intent

- **Chrome budget.** Zero new chrome outside the existing triage bar and modal sheet. At sidebar width (244 pt Compact / 268 pt Comfortable), the existing triage bar wraps cleanly into two quiet rows (`Unattend · Pause · Complete` / `Abandon…` … `Clear`) via `ViewThatFits(in: .horizontal)` with `.fixedSize()` buttons so no label truncates; no pane header, window header, or composer chrome changes.
- **Hierarchy.** Inside `EndWorkSheet`: `Typography.lede` question dominates, followed by `Typography.textStrong`/`Typography.text` names, `MetaText` consequence and child notes, then trailing action buttons. In the sidebar triage bar, **Abandon…** stays `.quiet` like its neighbors so the sidebar remains neutral; failure ink (`.destructive`) appears only inside the confirmation sheet on buttons that end Work, and no `.accent` or Return default appears on destructive sheets.
- **Surfaces and themes.** Composes strictly from `SheetSurface`, `LoopflowButtonStyle` (`.quiet`, `.neutral`, `.destructive`, `.accent` on complete only), `MetaText`, `Typography.lede/textStrong/text`, `Spacing`, and `Mark.hairline`. No new primitives, no leading stripes, no pills/badges, no hardcoded colors or sizes.
- **Visual verification.** Rename the three complete scenes (`end-work-complete`, `end-work-complete-finish`, `end-work-complete-batch`) and add four new scenes:
  - `end-work-abandon` (single childless Work, 480×180)
  - `end-work-abandon-children` (single parent with open children, 480×240)
  - `end-work-abandon-batch` (multi-Work selection with open children, 480×360)
  - `sidebar-triage` (scoped sidebar with selected rows showing the triage bar, 840×560, captured in both Compact and Comfortable densities)
  Inspect every rendered PNG directly in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Boundaries & security

- **Authority & atomicity:** Never infer open children client-side; `work.completion` and the Machine's in-transaction `seen` recheck are the sole authority. Every parent write echoes the preview's full `descendants` as `seen`.
- **Retry & recovery:** `LiveWorkTransport.answer` retries lost links with one idempotency key for 60 s wall time before throwing `UnconfirmedWrite`. `asking` stays single-flight (`triaging || asking != nil` blocks concurrent triage and ⌘Z; stale sheet callbacks check `asking?.id == question.id`).
- **Scale:** `EndWorkSheet` caps list height at `density.rowHeight * 8` with `ViewThatFits` → `ScrollView`, preserving existing sheet scroll behavior for large batches.
- **Security and privacy:** No auth, secrets, outbound data, credential forwarding, or untrusted input surfaces change; `lf security-review` is not required.

## What goes

**Deleted / replaced in the same PR:**
- `swift/LoopflowMac/Work/CompleteChildrenSheet.swift` (replaced by `EndWorkSheet.swift`)
- `WorkWindow.ChildQuestion`, `WorkWindow.completing`, `WorkWindow.canCompleteWithoutAsking`
- Private consequence string literal in `swift/LoopflowiOS/WorkListView.swift`
- `completeChildren`, `completeChildrenFinish`, `completeChildrenBatch` scene enum cases/names in `OffscreenSnapshotHarnessTests.swift`
- Stale statements in `docs/surfaces.md` and `docs/work.md` saying Desktop lacks Abandon or only Mobile prompts on parent abandon

**Preserved unchanged:**
- Complete's skip-sheet behavior for childless Work, Reopen Notice for completed parents, ⌘Z for Unattend and childless Complete, and Review's inline **Complete** button.

**Exclusions (follow-ups, not in this PR):**
- Abandon action from the Work page header/menu (this Task adds the sidebar triage action only).
- Surfacing a retained dirty checkout after abandon (requires protocol change carrying `cleaned` on `work.abandon`).

## Passes

1. **Transport, controller, and live/fixture tests** (highest risk first — validates that `answer` writes without re-previewing, batch `seen` echoes, unmerged PR preview, and `open_children` recovery end-to-end):
   - Update `WorkTransport`, `LiveWorkTransport`, `WorkStore`, `WorkWindow`, `WorkFixtureTransport`.
   - Update existing `WorkDesktopNavigationTests`, `LiveWorkTransportTests`, and `WorkReviewTests` for `asking` / `EndingQuestion`.
   - Add `WorkDesktopNavigationTests`: childless abandon asks first (`triageWrites` empty until answered, then `("abandon", id, nil)`, `canUndoTriage == false`); Cancel keeps selection and writes nothing; parent answered `.rehome` and `.abandon` writes policy with `seen == preview.descendants` and writes selected child before parent; parent with open PR is still previewed and abandoned; `open_children` on write re-asks with `ending == .abandon` and posts no Notice (and posts refusal if recheck finds no parents); Pause/Complete/⌘Z disabled while `asking != nil`; ineligible repository filtered out of `EndingQuestion.works`.
   - Add `LiveWorkTransportTests` proving real `lf` server childless abandon and parent abandon (`.rehome` and `.abandon`) plus stale-sheet refresh.
   - Run targeted `scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|LiveWorkTransportTests'`.

2. **Shared consequence and `EndWorkSheet`**:
   - Add `WorkEnding.consequence` to `swift/Loopflow/Models/WorkScopes.swift`; adopt it in `swift/LoopflowiOS/WorkListView.swift`.
   - Replace `CompleteChildrenSheet.swift` with `EndWorkSheet.swift`, bind in `WorkWindowView.swift`.
   - Update `WorkReviewTests` and add sheet interaction tests covering childless abandon, parent abandon (mixed and `allMerged`), batch abandon, and no `.defaultAction` on abandon.
   - Run `scripts/test_desktop.sh --filter 'WorkReviewTests|DesignDisciplineTests|DesignRatchetTests'`.

3. **Sidebar triage bar, screenshots, and docs**:
   - Update `WorkSidebarView.swift` triage bar with `ViewThatFits(in: .horizontal)` + `.fixedSize()` two-row wrap and disable `Clear` while `asking != nil`.
   - Update `OffscreenSnapshotHarnessTests.swift` with renamed `end-work-complete*` scenes plus `end-work-abandon`, `end-work-abandon-children`, `end-work-abandon-batch`, and `sidebar-triage`.
   - Render and inspect screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (both densities for `sidebar-triage`), fixing any clipping or spacing issues.
   - Verify `docs/surfaces.md` and `docs/work.md` (drafted in `write-docs`) against final copy/screenshots; run full Swift check list (`WorkDesktopNavigationTests`, `WorkReviewTests`, `LiveWorkTransportTests`, `DesignDisciplineTests`, `DesignRatchetTests`, `ChromaBudgetTests`, `OffscreenSnapshotHarnessTests` snapshot capture) and commit any lowered ratchet baseline.

## Edited docs

- `docs/surfaces.md` — Desktop sidebar triage bar (**Abandon…**), confirmation and open-children sheet behavior, non-undoable abandon semantics, and aligned Mobile comparison.
- `docs/work.md` — updated `Finish` and `End Work` sections for Desktop **Abandon…** parity with Mobile.

## Deferred findings

For `ship-review`. None blocks this Task.

1. **The consequence sentence promises cleanup the Machine may not do.** `abandon` commits the cancellation, then attempts cleanup; a dirty checkout or a live Run leaves the checkout, branch and PR in place and the Machine reports `cleaned: false` (`rust/loopflow-execution/src/ops/task/lifecycle.rs:127`). The CLI prints `canceled; checkout and branches retained`; the served `work.abandon` answer keeps only `.label` (`rust/loopflow/src/lf/commands/write.rs:443`), so Desktop and Mobile both say "closes its PRs and deletes its branches" and never learn otherwise. Separate outcome: change the `work.abandon` answer from `String` to `{ label, cleaned }` (protocol bump, DTO fixture, Swift mirror, one Notice on each surface). Irreversible only in the sense that it is a wire shape. Until then the shared sentence stays as Mobile shipped it.
2. **Single-Work abandon is reachable only through multi-select.** The triage bar appears after ⌘/⇧-click; the sidebar row's context menu (`WorkWindow.windowActions`) has no lifecycle actions and the Work page has none either (already listed under Exclusions). Mobile has **Abandon Work…** in `···`. Separate outcome, small: one context-menu item calling `triage(.abandon, works: [id])`.
3. **Child notes are written twice.** Mobile's `EndingQuestion.message` and Desktop's sheet each spell out the all-merged and open-grandchildren notes, already with different wording. They could sit beside `CompletionPreview.moveTitle` in `WorkScopes.swift`. Note; not needed for this outcome.
4. **Two-row bar vs. icon controls.** Recorded direction prefers icon buttons over text buttons in sidebars. The plan keeps text labels because four lifecycle verbs have no unambiguous glyphs, and the wrap puts **Abandon…** on its own row away from **Complete**. Alternative if the screenshots look heavy: `RexIconButton("xmark", "Clear selection")` for **Clear**. Decide on `sidebar-triage` (questions.md 6).
5. **Complete with an ineligible row in the selection** posts a failure Notice when no sheet is needed and silently drops the row when a sheet is. Abandon always asks, so it always drops. Existing inconsistency, note only.
