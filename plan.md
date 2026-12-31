# Abandon Work in Loopflow Desktop

Indivisible change, one PR, Swift only. No protocol, Rust, or migration change:
`work.completion { ending }` and `work.abandon { children }` shipped in #2509
(protocol 70) and Mobile already uses both.

## What a person does

Select rows in the Desktop sidebar. The bottom bar reads
**Unattend · Pause · Complete · Abandon… · Clear**. **Abandon…** always opens
one sheet before anything is written, because abandoning closes PRs and deletes
branches and checkouts (even unpushed commits on a clean checkout) and Desktop
cannot put those back.

| Selection | Sheet |
|---|---|
| One Work, no open children | "Abandon sync?" · consequence line · **Cancel** / **Abandon Work** |
| One parent | "Abandon delivery? 2 children are open" · the children · consequence line · child notes · **Cancel** / **Abandon Children** / **Move Children to …** |
| Several Work | "Abandon 3 selected Work? 2 children are open" · every selected Work by name, its open children beneath · same notes and buttons (or **Abandon Work** when none has children) |

Cancel (Esc) writes nothing and keeps the selection. On success the rows leave
the sidebar and the selection; nothing else is announced. A refusal posts the
usual "… couldn't be abandoned: …" Notice. If a child was filed while the sheet
was open, the Machine refuses with `open_children`, nothing is settled, and the
sheet returns for the refused parents with the new list.

Abandon does not join ⌘Z and posts no **Reopen** Notice. Reopening restores the
planning state only, never the branch or PR, so an "undo" here would promise
more than it does. This matches Mobile.

## Observations

- `WorkTriageAction` (`swift/LoopflowMac/Work/WorkStore.swift:7`) is unattend,
  pause, complete; the bar in `WorkSidebarView.swift:83` iterates `allCases`
  and uses `rawValue` as the label.
- `WorkWindow.applyTriage` hardcodes `.complete` in the preview step, in
  `answer`, and in the `open_children` recheck. `LiveWorkTransport.completionPreview`
  hardcodes `ending: .complete`.
- `CompleteChildrenSheet` already asks `WorkEnding.complete.question(...)` and
  `CompletionPreview.moveTitle` from shared `swift/Loopflow/Models/WorkScopes.swift`.
- Mobile keeps the consequence sentence ("Cancels the Work, closes its PRs and
  deletes its branches.") privately in `WorkListView.swift` `EndingQuestion.message`.
- The served `work.abandon` answers with a label string only. A retained
  checkout (dirty worktree) is journaled on the Machine and never reaches
  Desktop or Mobile.
- No snapshot scene shows the triage bar, so five labels at sidebar width are
  unverified today.

## Data structures

```swift
// WorkStore.swift
enum WorkTriageAction: String, CaseIterable {
    case unattend = "Unattend", pause = "Pause", complete = "Complete", abandon = "Abandon…"
    var verb: String            // + "abandoned"
    var ending: WorkEnding?     // .complete / .abandon, nil for unattend and pause
}

// WorkWindow.swift — replaces ChildQuestion; `completing` becomes `asking` (Mobile's name)
struct EndingQuestion: Identifiable {
    let id = UUID()
    let ending: WorkEnding
    let works: [Work]              // eligible selection, sidebar order; names stay stable in the sheet
    let preview: CompletionPreview // parents may be empty only for .abandon
}
var asking: EndingQuestion?

// swift/Loopflow/Models/WorkScopes.swift — one sentence for Desktop and Mobile
extension WorkEnding { var consequence: String? }  // nil for .complete
```

## Key functions

```swift
// WorkTransport (+ LiveWorkTransport, WorkFixtureTransport)
func completionPreview(_ works: [WorkId], ending: WorkEnding) async throws -> CompletionPreview
func abandonWork(_ work: WorkId, children: TaskChildChoice?) async throws -> Revisions?

// WorkWindow
private func preview(_ ending: WorkEnding, _ works: [WorkId]) async -> CompletionPreview?
    // nil after posting "Couldn’t check open children"
func answer(_ question: EndingQuestion, with policy: TaskChildPolicy?) async
    // nil policy only when preview.parents is empty; choice echoes preview.descendants as `seen`
private func applyTriage(_ action:, works:, answer:)
```

`applyTriage` rules, replacing `canCompleteWithoutAsking`:

- **First pass, no answer.** Complete asks only when `preview.parents` is
  nonempty (unchanged). Abandon always sets `asking` and returns.
- **Write loop.** Children before parents (unchanged). `.abandon` calls
  `abandonWork`, then `store.confirm(id, ended: true, at:)`. It never appends to
  `undoBatches` or `parents`.
- **`open_children` recheck.** Preview the refused Work with the same ending;
  ask again if parents remain, otherwise post the refusal. Shared by both endings.
- `store.canApply(.abandon, …)` takes the existing open / non-repository /
  live-Machine branch with no new case. `canTriage` already blocks every action
  while a question is up.

## The sheet

`CompleteChildrenSheet` becomes `EndWorkSheet` (it now also confirms a
childless abandon); snapshot scene names follow. Layout stays one `VStack` in
`SheetSurface`:

1. `Text(question.ending.question(issue:openChildren:))`, `Typography.lede`.
   `issue` is the single Work's name, "N parents" for complete (unchanged), or
   "N selected Work" for a batch abandon.
2. The list. Complete: unchanged. Abandon with one Work: its children, or no
   list. Abandon batch: each selected Work in `textStrong`, children in `text`.
3. `MetaText(consequence)` for abandon, then the existing child notes when
   `parents` is nonempty.
4. Buttons. Same positions as complete so the eye finds them. Under abandon
   every proceeding button is `.destructive`, there is no `.accent` and no
   `.defaultAction` (Return must not delete branches); Cancel keeps Esc. With
   no parents the only proceeding button is **Abandon Work**.

Mobile's `EndingQuestion.message` reads `ending.consequence` instead of its
literal.

## Visual Intent

- **Chrome budget.** No new chrome. One more label in the existing triage bar;
  one existing sheet gains a variant. Nothing folds.
- **Hierarchy.** In the sheet the question dominates, then the names, then
  metadata, then buttons. In the bar **Abandon…** stays `.quiet` like its
  neighbors; red appears only inside the sheet, on the buttons that end Work.
- **Surfaces and themes.** `SheetSurface`, `LoopflowButtonStyle` (`.quiet`,
  `.neutral`, `.destructive`), `MetaText`, `Typography.lede/text/textStrong`.
  No new primitive, no green, no accent in the abandon variant.
- **Visual verification.** New scenes: abandon one Work, abandon a parent,
  abandon a batch, and the sidebar with a selection showing the bar. Inspect
  each PNG in Loopflow Dark, Loopflow Light, and Terracotta, both densities for
  the bar. If five labels clip at sidebar width, wrap the bar with
  `ViewThatFits` the way the filter chips above it already do.

## Constraints

- Every abandon write echoes the preview's full `descendants` as `seen`.
- No client-side guess about children: the preview and the Machine's
  in-transaction recheck are the only authority.
- No wire or DTO change, so no new fixture under `tests/fixtures/dto/`.

## Verify

```bash
uv run python scripts/test.py --list     # pick the Swift suite this branch reaches
uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"
```

`WorkDesktopNavigationTests` additions, each failing if the feature breaks:

- Abandoning a childless Work asks first; `triageWrites` is empty until
  answered; then one `("abandon", id, nil)`; `canUndoTriage` is false.
- Cancel leaves `triageWrites` empty and the selection intact.
- A parent answered `.rehome` / `.abandon` writes that policy with
  `seen == preview.descendants`; selected child is written before its parent.
- A parent with an open PR is still asked about (complete would skip it).
- `open_children` on the write re-asks with `ending == .abandon` and posts no Notice.
- Pause and Complete are disabled while the question is up.

Expected: those tests pass, existing complete tests pass after the rename, and
the four scenes render in three themes with no clipped label.

## Delete — do not maintain

- `WorkWindow.ChildQuestion`, `completing`, `canCompleteWithoutAsking` — replaced, not wrapped.
- `CompleteChildrenSheet` name and the three `completeChildren*` scene names.
- Mobile's private consequence literal.
- `docs/surfaces.md` and `docs/work.md` lines saying Desktop has no Abandon or
  that only Mobile asks when abandoning a parent.

Must survive: complete's "ask only for parents", the Reopen Notice for
completed parents, ⌘Z for Unattend and Complete, Review's **Complete** button.

## Slices

1. Transport and controller: `ending` on the preview, `abandonWork`,
   `EndingQuestion`, `applyTriage` rules, fixture transport, controller tests.
2. `EndWorkSheet` variants and shared `consequence`; Mobile reads it.
3. Bar label, new snapshot scenes, screenshot review in three themes.
4. Docs: `docs/surfaces.md` triage and children sections, `docs/work.md` End Work.

## Follow-ups, not in this PR

- Abandon from the Work page itself (only the sidebar bar reaches it here).
- Surfacing a retained checkout after abandon; needs the served answer to
  carry `cleaned`, a protocol change.
