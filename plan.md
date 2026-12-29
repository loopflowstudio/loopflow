# Unify Mobile TaskDiffView onto DiffSurface (Task 0415fa)

Indivisible change, one small PR (~-80 / +25 lines). Runs on the `mobile` flow.

## Problem (observed)

`TaskDiffView` (`swift/LoopflowiOS/TaskWorkspaceView.swift:843`) renders a file's diff from
`PatchLine.parse` rows with its own styling. Against Desktop's `DiffSurface`
(`swift/LoopflowDesign/Data/DiffSurface.swift`) it:
- has no `.textSelection(.enabled)` — you can't copy a line on the phone;
- paints hunk headers in `palette.text` instead of `palette.textSecondary`;
- shows raw patch rows (`diff --git`, `index`, `---`/`+++`, `\ No newline`) and `+`/`-` as part of the text,
  with no line-number gutter and no word-level highlight.

Both clients already read the same `TaskDiffSnapshot` (`RegistryQuery.workDiff`), and Desktop's
`CompanionPatch` turns it into `[DiffSurface.Row]` via `ReviewDiff.parse(patch).files.first?.rows`.

## What to build

`TaskDiffView.Patch` stores `rows: [DiffSurface.Row]`, `maximum`, `target`, `binary`, `truncated`:

```swift
let rows = snapshot.binary ? [] : ReviewDiff.parse(snapshot.patch).files.first?.rows ?? []
let target = line.flatMap { number in rows.firstIndex { $0.new == number } }
let maximum = rows.reduce(0) { max($0, $1.old ?? 0, $1.new ?? 0) }
```

Body for `.value`, mirroring `WorkChangesView.preview()`:

```swift
VStack(spacing: 0) {
    if diff.truncated { InlineCallout("The rest of this diff is too long to show.") }
    if diff.rows.isEmpty { StateView("No text changes") }
    else { DiffSurface(rows: diff.rows, maximum: diff.maximum, cursor: diff.target, selected: []) }
}
```

`DiffSurface.select` becomes optional (`((Int) -> Void)?`); `nil` attaches no tap gesture. On the phone a
tap would move the cursor and `scrollTo(... y: 0.5)` would re-center the line under your finger, which
reads as a jump. Desktop keeps passing its closure. The target line opens centered with `selectionFill`
(the cursor), replacing the old top-leading `CodeScroll` jump.

The fallback stays: a `line` with no matching new-side row swaps the sheet to `.file(path:line:)`.

## Delete — do not maintain

- `PatchLine` (`swift/Loopflow/Models/TaskWorkspace.swift:176-205`) — only `TaskDiffView` uses it.
- `SessionLinksTests.diffRowsFollowNewLineNumbersAcrossHunks` — tests `PatchLine`. Replace it with one
  test of what Mobile now relies on: `ReviewDiff.parse(...).files.first?.rows` gives the right `new`
  numbers across two hunks, skips `\ No newline`, and strips CRLF (`DiffPatch.swift:24` drops `\r`, but no
  test pins it). The fixture needs a `diff --git` header — `ReviewDiff.parse` ignores lines before one,
  which `PatchLine` did not; `workDiff` patches carry it (Desktop relies on the same).
- `TaskDiffView`'s `@Environment(\.theme)` and its hand-built row `switch`. `CodeScroll` stays (TaskFileView uses it).

Must survive: the binary `StateView`, the retry `StateView`, the `.ground(\.stage)` background, the file fallback.

## Visual Intent

- **Hierarchy:** code first; gutter numbers and hunk headers recede into `textSecondary`, same as Desktop.
- **Density:** Desktop's `DiffSurface` density (mono rows, `Spacing.xxs` vertical); no extra card or border.
- **Color:** only `palette.diffLine` (added/removed line and word fills, `codeWell` hunks); no new tokens.
- **Motion:** none beyond opening on the target line.

Open visual check: DiffSurface has no horizontal inset; the old mobile rows had `Spacing.md`. Look at the
simulator screenshot — if the gutter hugs the screen edge, pad the DiffSurface from the call site, not inside it.

## Demo

Simulator, Loopflow Mobile → a Task → Changes → tap a changed file. You see line numbers, `+`/`−` markers,
word-level fills, a muted hunk header, and you can long-press to select and copy a line. From a chat
file link with a line number, the diff opens centered on that line.

## Verify

- `swift build` for the iOS and macOS targets (DiffSurface signature change touches `WorkChangesView`).
- Focused tests: the `ReviewDiff` suite in `swift/LoopflowTests`, and `LoopflowiOSTests`.
- `uv run python scripts/check_repo_rules.py`, `scripts/check_swift_multiplatform_boundaries.py`.
- Simulator screenshot of the diff sheet before and after, kept in `.lf/scratch/screenshots/`.

## Slices

1. Make `DiffSurface.select` optional; Desktop call site unchanged in behavior.
2. Swap `TaskDiffView` onto `DiffSurface`; delete `PatchLine` and its test (after the coverage check).
3. Screenshot on Simulator; fix inset if needed.
