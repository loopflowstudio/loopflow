# Turn-diff disclosure lives in SessionChatModel

Task 8a225d. Indivisible change, one PR, `mobile` flow (shared chat view plus an iPhone capture).

## Problem

A checkout-changes card in Chat opens a patch well. Whether it is open is `@State` inside
`ChatTurnDiffCard` (`swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift:22`). Every other chat row
keeps that fact in `SessionChatModel`. Consequences today:

- A hosted iPhone test has no way to open the well, so no Simulator capture shows a patch.
- When the lazy stack drops the card, or the chat view is rebuilt, the well snaps shut.
- Opening the well skips `disclose`, so it never bumps `disclosureRevision` like other rows.

## Desired experience

Open a patch, scroll away or switch panels, come back: it is still open. Nothing else about the
card changes — same heading, chevron, well, buttons.

## Observations

- `SessionTurnDiff.turn` is re-derived on every read (`turn_snapshots.rs:729`, `turn_keys`). It
  flips `nil → key` when the transcript catches up, and `key → nil` when a second turn overlaps.
  The view re-reads one second after each turn change. Every other field comes from immutable
  capture refs.
- So the whole value is not a stable identity. Keyed on it, a well opened on an unjoined card
  closes the moment the join arrives — the bug this Task removes, by another door.
- The model never sees the diff list; it is view state (`SessionChatView.turnDiffReading`).
- `HeldServer` answers `work.diff` only for `path == changedPath`. The card reads with
  `path: null, base: before_oid, head: after_oid`, so on iPhone fixtures the read is `notFound`.
- `testChatShowsCheckoutSnapshots` calls `stream.loadTurnDiffs()` a second time only to learn
  which intervals the server holds.

## Data structure

One identity for "this capture interval", without the join. In `ChatTimelineProjection.swift`
(view side; the contract file stays a pure wire mirror):

```swift
extension SessionTurnDiff {
    struct Capture: Hashable { let beforeOID: String?; let afterOID: String?; let recordedAt: UnixSeconds }
    var capture: Capture { .init(beforeOID: beforeOID, afterOID: afterOID, recordedAt: recordedAt) }
}
```

`recordedAt` stays in: the OIDs are trees, so edit → revert → same edit repeats a pair.

In `SessionChatModel`, beside `expandedKeys`:

```swift
private var expandedDiffs: Set<SessionTurnDiff.Capture> = []
func isExpanded(_ diff: SessionTurnDiff) -> Bool
func toggleExpanded(_ diff: SessionTurnDiff)   // through disclose { }
```

No presence guard and no pruning. The model has no diff list to check against, the set grows only
by taps, and a stale entry matches nothing. The API takes the whole `SessionTurnDiff`, as the
brief asks; only the stored key drops the join.

`ChatTimelineTarget.diff(SessionTurnDiff)` keeps whole-value identity. A join flip still remounts
the card and re-reads the patch, but it comes back open.

## Key changes

- `ChatTurnDiffCard`: drop `@State expanded`; take `let model: SessionChatModel` (as
  `ChatTimelineRowView` does, so the read is scoped to the card body). Button runs
  `willToggleDisclosure(expanded)` then `model.toggleExpanded(interval)`. `.task(id: expanded)`
  stays, so a remounted open card reloads its patch.
- `SessionChatView.timeline`: pass `model`.
- Patch, `fileLimit`, fork outcome stay card `@State`.

## Tests

macOS (`swift/LoopflowTests`):

- `SessionChatModelTests`: toggle an unjoined interval → expanded, `isFollowingLatest == false`,
  `disclosureRevision` changed. The same capture with a `turn` filled in is still expanded. A
  different `recordedAt` is not. Toggle again → closed.
- `SessionChatViewTests`: open the patch, drop `window.contentView`, host a new `SessionChatView`
  on the same model → `main.swift` appears with no press. This is what a lazy-stack recycle does,
  made deterministic. Fails on `main`.
- `ChatTurnDiffTests.expandedTurnFlagsOnlyTruncatedPatches`: pass `SessionChatModel()`.
- `findAndFocusReturnFromInsideAnExpandedDiff` is the riskiest existing test: opening now bumps
  `disclosureRevision`, which feeds the scroll-offset transaction. Run it first.

iPhone (`swift/LoopflowiOSTests`):

- `HeldServer.showTurnDiffs(joining:)` returns the decoded `[SessionTurnDiff]`
  (`@discardableResult`).
- `HeldServer` answers `work.diff` with a null `path`: three files, 18 added, 2 removed lines, to
  agree with the fixture heading `3 files · +18 −2`; short lines, sized to fit one 375×844
  screen. Records `patchReads`.
- `testChatShowsCheckoutSnapshots`, per theme: use the returned diffs (second `loadTurnDiffs()`
  gone); keep the summary assertion; capture `chat-checkout-snapshots-<theme>` collapsed via
  `capture(window, name:)`; `stream.model.toggleExpanded(diffs[0])`; wait for one `patchReads`
  entry whose `base`/`head` are the interval's OIDs; `stream.model.jumpToLatest()` so the well is
  on screen; capture `chat-checkout-patch-<theme>` with `capturePixels` and assert the theme's
  `diffAdded` and `diffRemoved` fills are in the image.
- `checkColor` moves from `MachineThemeTests` into `SimulatorCapture.swift`; `capturePixels`
  gains a `width` parameter.
- `.lf/qa/iphone-simulator.md`: determinism expectation `0 of 3` → `0 of 6`; one line on the
  null-path `work.diff` answer. File is at 147 of 150 lines — trim to fit.

## Delete — do not maintain

- `@State private var expanded` in `ChatTurnDiffCard`.
- The in-test `stream.loadTurnDiffs()` at `SessionChatTests.swift:763`.
- `MachineThemeTests`' private `checkColor` (moved, not copied).

Must survive: `willToggleDisclosure` (it sets `collapseRevision`, view state), the
`ChatTurnDiffCard.summary` text, AX value "Expanded"/"Collapsed", and `press:`-driven Desktop
snapshot scenes.

## Slices

1. Model identity + API + model test.
2. Card and view wiring; run `findAndFocusReturnFromInsideAnExpandedDiff`, add the remount test.
3. `HeldServer` patch answer, iPhone test, captures in three themes.
4. Playbook edit; inspect all six PNGs.

## Verify

```sh
uv run python scripts/test.py --list
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/SessionChatTests/testChatShowsCheckoutSnapshots
```

Expect six PNGs in `.lf/scratch/screenshots/`: three collapsed, byte-identical to `main`
(`scripts/diff_screenshots.py` against a base run), and three with heading, chevron down, and a
code well showing added and removed lines. Then the playbook's two-run determinism check:
`0 of 6 differ`. macOS: the focused Swift suites for `SessionChatModelTests`,
`SessionChatViewTests`, `ChatTurnDiffTests`.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. Card, header, and composer unchanged.
- **Hierarchy.** Unchanged: meta-weight heading with chevron; the well recedes (closed) by
  default; file path is the heading inside the well.
- **Surfaces and themes.** Reuses `codeWell()`, `LoopflowButtonStyle`, `InlineCallout`,
  `palette.diffLine`. No new colour; green stays diff-added only.
- **Visual verification.** Simulator captures above in Loopflow Light, Loopflow Dark, Terracotta,
  each PNG opened and inspected. Desktop: `uv run python scripts/loopflow-dev.py screenshots`,
  turn-diff scene unchanged against `main`.

## Not in this change

- Keeping the loaded patch across a remount (re-read costs one `work.diff` and a brief spinner).
- Scrolling a well that opens below the fold into view; other disclosures keep the viewport too.
- "Expand all in turn" including joined diffs.
