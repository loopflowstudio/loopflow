# Open assumptions (Task 0415fa)

- Tap on a phone diff row does nothing (`select: nil`) rather than moving the cursor, because the cursor
  re-centers (`scrollTo(... y: 0.5)`) and jumps under the finger, and an enclosing tap gesture competes with
  text selection. Reversible: pass a closure if line notes come to Mobile.
- `maximum` stays an explicit `DiffSurface` parameter precomputed off `@MainActor` (in `@concurrent Patch.init`),
  preserving $O(1)$ gutter sizing inside `DiffSurface.body` rather than scanning `rows` on every re-render.
- Truncation notice moves from the end of the scroll to `InlineCallout("The rest of this diff is too long to show.", tone: .stopped)`
  above `DiffSurface`. Chose `tone: .stopped` (`textSecondary` ink) rather than `InlineCallout`'s default `.failure`
  red ink to match `DESIGN.md` (never use failure ink on diffs). Reversible: change `tone:` if Desktop/Mobile
  should match verbatim.
- `DiffSurface` takes a row-level `inset: CGFloat = 0` applied inside `line(at:metrics:width:)` (after
  `.fixedSize()`, before `LineWidth`, `.frame(minWidth: width)`, and `.background(paint.fill)`). Mobile passes
  `inset: Spacing.md` so the `ScrollView` and row fills stay full-bleed edge-to-edge while gutters align with
  `MobileSheetContainerView`'s header left edge and long lines keep trailing breathing room; Desktop keeps the
  default `0`. Reversible: adjust `inset` after inspecting the Simulator screenshots.
- Reuse `captureThemes()` for the diff sheet, including Terracotta Light alongside the three planned themes.
