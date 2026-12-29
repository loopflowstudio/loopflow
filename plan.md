# Unify Mobile TaskFileView onto CodeSurface

Indivisible change, one PR, ~-50 lines in `swift/LoopflowiOS/TaskWorkspaceView.swift`.

## Observations
- Mobile `TaskFileView.source` (TaskWorkspaceView.swift ~806) renders the whole file as one or three
  `Text(verbatim:)` blocks in a private `CodeScroll` wrapper (TaskWorkspaceView.swift ~749). The target
  line is painted with `.ground(\.surfaceMuted)` and scrolled to `.topLeading`. It has no line
  numbers and no syntax colour, and it reads `@Environment(\.theme)` only for `theme.palette.text`.
- `LoopflowDesign.CodeSurface(source:path:line:)` (swift/LoopflowDesign/Data/CodeSurface.swift)
  already covers everything CodeScroll was written for: `.defaultScrollAnchor(.topLeading, for: .alignment)`
  stops a two-axis ScrollView from centring short files, it draws a gutter and syntax colour, puts
  `selectionFill` behind the target line, and scrolls that line to the vertical centre. Mac
  `WorkFilesView` (swift/LoopflowMac/Work/WorkFilesView.swift:239) already uses it, and Mobile's
  `TaskDiffView` already uses its sibling `DiffSurface`.
- Mac shows "This file is empty" when the content is `""`. Mobile currently shows a blank stage.

## Build
In `TaskFileView`:
```swift
} else if content.isEmpty {
    StateView("This file is empty")
} else {
    CodeSurface(source: content, path: path, line: line)
}
```
`.frame(maxWidth:maxHeight:)` and `.ground(\.stage)` stay on the outer Group. CodeSurface pads
itself by `Spacing.md`, which matches the old inset.

## Delete — do not maintain
- `private struct CodeScroll` and its doc comment.
- `TaskFileView.source(_:)` and `TaskFileView.around(_:in:)`.
- `@Environment(\.theme) private var theme` on `TaskFileView` only (line ~776). The other two
  `theme` reads in this file belong to other views and are out of scope.
- What must survive: opening `.file(path:line:)` still lands on that line, review pages
  (`review != nil`) still go to `MobileReviewPage`, and the loading, failed and non-text states
  are unchanged.

## Demo
In the Simulator, open a Task, go to Changes, tap a changed `.swift` or `.rs` file, and open a file
reference from chat (`path:line`). The file shows numbered lines with syntax colour, the cited line
is centred under a selection fill, short files start at the top left, and long-pressing a line
offers Copy.

## Verify
- Build LoopflowiOS (scheme per `scripts/loopflow-dev.py`). `rg -n "CodeScroll" swift`
  should come back empty (`surfaceMuted` stays in other Mobile views).
- `MobileSheetStackTests` and `MobileRemoteTaskWorkspaceTests` should pass unchanged.
- Take Simulator screenshots of a short file, a long file opened at a line, and an empty file
  (the `mobile` flow requires them before publishing).

## Visual Intent
1. Surface: `stage` ground with CodeSurface's own padding, and no card or border.
2. Type: `Typography.mono` for code and `textSecondary` for gutter numbers, through CodeSurface.
3. Emphasis: the cited line gets `selectionFill`, and nothing else is marked.
4. Motion: none beyond the initial scroll to the cited line.

## Open tension
Selection becomes per line. The old view's single `Text` let a long press copy the whole file,
while CodeSurface's per-line `.textSelection` copies one line at a time on iOS. The brief chose
CodeSurface, and Mac behaves the same way. A "Copy file" action is a possible follow-up and is
not built here.
