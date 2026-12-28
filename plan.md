# Highlights that survive a Desktop text selection

Task e1f2ac. Follow-up to #2357, which fixed this for diff words only.

## Problem

Drag across a chat reply on Desktop and every inline code well inside the
selection disappears; the current find match disappears the same way. The
selection tint is translucent since #2357, so what should show through is
there to be seen, and AppKit throws it away.

Four places paint a highlight as `AttributedString.backgroundColor` on
selectable text:

| Site | What vanishes |
| --- | --- |
| `MarkdownBlocks.Row.styled` (`MarkdownBlocks.swift:149`) | inline code wells in headings, paragraphs, quotes, table cells |
| `MarkdownBlocks.Block.highlighted` (`:297`) | find match in any Markdown block |
| `MarkdownCodeWell` (`:258`) | find match inside a fenced code block — not named in the brief, same path |
| `ChatTimelineRowViews.highlighted` (`:438`) | find match in a tool body |

## Observed (probe, macOS 26.7, `.lf/scratch/probe/probe.swift`)

Run: `swiftc -O -parse-as-library -o /tmp/probe .lf/scratch/probe/probe.swift && /tmp/probe <out-dir> 60 35 140 100 <width>`.
It hosts a wrapped selectable `Text` offscreen, drags a selection, and dumps
the view tree, per-line ink extents and PNGs.

- Until the first drag, SwiftUI draws the text itself. On drag it mounts a
  TextKit 2 `NSTextView` over it and that view draws the text from then on.
- That view drops `backgroundColor` for every selected character and keeps it
  for the rest. Confirmed in pixels.
- The view is transparent outside the selection: a layer behind it shows.
- A second `Text` with the same string, fonts and line spacing, placed with
  `.background {}`, wraps to the same lines as the selectable one
  (`Text.LayoutKey` reports identical line/run counts) at 150, 197 and 280 pt,
  including an inline code run broken mid-token across two lines.
- Glyph positions before and after the `NSTextView` takes over agree to
  within 1 px per line, so a SwiftUI-laid-out layer stays under the glyphs
  TextKit draws.
- **Not observed:** the translucent tint composited over the layer. The probe
  window is never truly active, and there the selection is AppKit's opaque
  inactive grey (0.863 white) regardless of `selectedTextAttributes`. See
  questions.md.

## What to build

One design-system view, `HighlightedText`, in
`swift/LoopflowDesign/Data/HighlightedText.swift`. It takes the same
`AttributedString` callers build today and draws it as two layers: the ink on
top, the backgrounds underneath where a selection cannot strip them.

`backgroundColor` on the attributed string stays the one way to declare a
highlight. `styled`, `Block.highlighted` and the chat `highlighted` helper keep
their bodies and their tests; only the `Text(...)` that renders their result
changes. DiffSurface's private pair (`plainCode` / `highlightedCode`) folds
into the same view.

Indivisible change, one PR, built in the slices below.

```swift
/// Text whose run backgrounds stay visible under a Desktop selection.
/// TextKit removes attributed backgrounds from selected text, so they are
/// drawn by a second, inkless copy laid out behind the first.
public struct HighlightedText: View {
    public init(_ text: AttributedString)

    public var body: some View {
        Text(ink)
            .background(alignment: .topLeading) {
                if let wash {
                    Text(wash)
                        .textSelection(.disabled)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
    }
}
```

- `ink`: the input with `backgroundColor` removed from every run.
- `wash`: `nil` when no run has a background (most paragraphs: one `Text`, no
  extra layout). Otherwise the input with `foregroundColor = .clear` on the
  whole string and `link` and `underlineStyle` removed. Fonts, inline intents
  and characters are untouched — they decide where lines break.
- An empty string renders as `" "` so a blank diff row keeps its line height
  (today's `plainCode` rule).

## Constraints

- **Style from outside.** Callers style with view modifiers on
  `HighlightedText` (`.font`, `.fontWeight`, `.lineSpacing`,
  `.foregroundStyle`), which reach both layers through the environment.
  Anything that changes metrics on one layer only breaks alignment; per-run
  fonts go in the attributed string, as inline code already does.
- **The wash must opt out of selection.** `MarkdownBlocks` enables selection on
  its whole `VStack`; without `.textSelection(.disabled)` the wash becomes a
  second selectable text view under the first.
- **Per-run foreground beats `.foregroundStyle`.** `styled` sets
  `foregroundColor` on code and link runs, so the wash clears the attribute,
  not the style.
- **`.background`, not `ZStack`.** The ink alone defines size and baseline, so
  `HStack(alignment: .firstTextBaseline)` rows and table cells lay out as
  before.
- iOS takes the same path. UIKit selection there is a whole-text copy menu, so
  the layers only cost a second layout on highlighted blocks.
- No palette, theme or contrast-rule change: #2357 already checks the tint over
  `codeWell`; `keyboardFocus` at 45% is the existing find paint.

## Call sites

- `MarkdownBlocks.Row.content`: heading, paragraph, quote and each table cell
  render `HighlightedText(styled(...))`.
- `MarkdownCodeWell.codeText`: `HighlightedText(text)`, keeping `.codeFont()`
  on macOS and the mono font on iOS.
- `ChatTimelineRowViews.payload`: `HighlightedText(highlighted(...))` with the
  existing `.font(Typography.mono)` and `.textSelection(.enabled)`.
- `DiffSurface.Row`: one `var code: AttributedString` built from `spans` and
  the word fill; `palette.diffLine` returns `code: AttributedString`;
  `DiffSurface.line` and `ChatTurnDiffCard.lineLabel` render
  `HighlightedText(paint.code)`.

## Delete — do not maintain

- `DiffSurface.Row.plainCode` and `highlightedCode(wordFill:)`, the inline
  `.background { paint.highlightedCode?... }` in `DiffSurface.line`, and the
  `highlightedCode ?? plainCode` fallback in `ChatTurnDiffCard.swift:263`.
- Test assertions tied to that shape: `WorkCompanionTests` ~365–376 and ~416,
  `ChatTurnDiffTests` ~66–72. Rewrite against `HighlightedText`'s two layers.
- Survives: `Row.text`, `Row.isHunk`, span-based init, the `" "` blank-row
  rule, and `MarkdownReferenceTests.highlightTargetsOneCellWithoutReplacingItsFormatting`
  unchanged.

## Slices (riskiest first)

1. `HighlightedText` plus its tests (below). The pixel test is the risk: it
   proves wrap alignment in the real renderer before any caller moves.
2. Markdown: `Row.content` and `MarkdownCodeWell`.
3. Chat tool body.
4. DiffSurface and `ChatTurnDiffCard` onto the view; delete the old pair.
5. `DESIGN.md` Data section: one line for `HighlightedText`, and the rule
   "paint run backgrounds on selectable text through it".
   Add a `DesignDisciplineTests` check that no `Text(` outside
   `HighlightedText.swift` is fed an attributed string with `backgroundColor`
   only if it can be made mechanical by grep without false positives;
   otherwise leave the rule in prose.

## Verify

Headless, from `swift/` (`LF_*` unset, `< /dev/null`):

```bash
swift test --filter HighlightedTextTests
swift test --filter "MarkdownReferenceTests|ChatTurnDiffTests|WorkCompanionTests|SessionChatViewTests"
```

`HighlightedTextTests` (new, `swift/LoopflowTests/`):

- **Split.** For a string with a code run and a find run: the top `Text` has no
  run with `backgroundColor`; the background `Text` has the same characters and
  per-run fonts, both backgrounds, clear foreground everywhere, no `link`.
- **No highlight, no second layer.** Plain input has an empty background.
- **Wrap alignment in pixels.** Render `HighlightedText(s)` and `Text(s)` with
  `OffscreenSnapshot.render` at 150, 197 and 280 pt with body font and
  `MarkdownBlocks.lineSpacing`; the bitmaps are equal. A wash that wraps
  differently, or loses a font, fails here.
- **Markdown and chat.** Inspect `MarkdownBlocks.Row` for a paragraph with
  inline code, a table cell with a find match, a fenced block with a find
  match, and a chat payload with a current match: each exposes the highlight on
  the background layer and none on the selectable layer.

Expected: all pass; `MarkdownReferenceTests` passes untouched.

## Demo

Dev build, a Session whose reply has a paragraph with inline code and a tool
call. Narrow the chat column until the inline code wraps. Press ⌘F and type a
word that occurs in the tool body. Drag from above the paragraph to below the
tool body. Before: wells and the amber match blank out inside the selection.
After: both stay visible, tinted by the selection.

`uv run python scripts/loopflow-dev.py screenshots` cannot show this: offscreen
windows are inactive and never hold a selection. The screenshots confirm only
that unselected rendering is unchanged.

## Visual Intent

- **Chrome budget.** None added, none removed. No header, composer or control
  changes.
- **Hierarchy.** Unchanged at rest. Under a selection, inline code and the find
  match keep their place below body ink and above the selection tint; nothing
  new competes in a squint.
- **Surfaces and themes.** New `LoopflowDesign` primitive `HighlightedText`;
  reuses `codeWell`, `keyboardFocus` at 45%, `diffAdded.word` /
  `diffRemoved.word` and `.codeWell()`. No new colour, no change to the 24
  bundled themes.
- **Visual verification.** `screenshots` and `screenshots --catalog` on
  Loopflow Dark, Loopflow Light and Terracotta: chat prose, tool bodies, diff
  rows and notes pixel-match `main` unselected. The selected state is checked
  by hand in the Dev app per the demo, in the same three themes.

## Follow-ups (not in this PR)

- With wells on their own layer they no longer have to be square
  line-height boxes. `Text.LayoutKey` gives exact run rects, so inline code
  could become a rounded, slightly padded well. That changes the resting look
  and needs its own visual pass.
- Inactive-window selection, if questions.md #1 holds.
