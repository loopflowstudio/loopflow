# Preserve inline code and find highlights under Desktop text selections

Task `e1f2ac` (follow-up to #2357, which layered diff-word highlights in `DiffSurface`).

## Outcome & demo

Dragging a Desktop text selection across Markdown prose, headings, quotes, table cells, fenced code blocks, or Chat tool bodies keeps inline code wells (`codeWell`) and current find matches (`keyboardFocus` at 45%) visible underneath the translucent selection tint instead of blanking them out. `DiffSurface` and `ChatTurnDiffCard` share the same primitive so one mechanism owns selection-safe run backgrounds across Desktop and Mobile.

**Headless acceptance check** (from `swift/`, `LF_*` unset, `< /dev/null`):

```bash
swift test --filter "HighlightedTextTests|MarkdownReferenceTests|ChatTurnDiffTests|WorkCompanionTests|DesignDisciplineTests|DesignRatchetTests"
uv run python scripts/check_swift_multiplatform_boundaries.py
```

`HighlightedTextTests` proves:
1. Run splitting removes `backgroundColor` from the selectable top `Text` and preserves highlights on an inkless, non-selectable background `Text` (and omits the background layer when no run carries `backgroundColor`).
2. Highlight rects match single-layer `Text` **0-diff pixel-for-pixel** across 150, 197, and 280 pt widths with body font, inline code font, bold/italic/strikethrough, and `MarkdownBlocks.lineSpacing`, and composited bitmaps (excluding linked decoration strokes, see implementation findings) match within CoreGraphics layer antialiasing tolerance (`<= 0.05` channel delta). The reference for every case is single-layer `Text` of the same string **with `.link` removed**: single-layer linked text inflates wells into the line-spacing gap (see probe facts), so a linked paragraph is expected to differ from its own single-layer render and to equal the unlinked one.
3. All four call sites (`MarkdownBlocks.Row`, `MarkdownCodeWell`, `ChatTimelineRowViews.payload`, `DiffSurface`/`ChatTurnDiffFile`) render run backgrounds through `HighlightedText` with zero `backgroundColor` on the top layer.

**The rule is unconditional.** Every `Text` built from an `AttributedString` that may carry `backgroundColor` goes through `HighlightedText`, whether or not selection is on. `ChatTurnDiffFile.lineLabel` has no `.textSelection(.enabled)` today and Mobile has no range selection, so neither strictly needs the wash; they take it anyway so there is one render path and one resting look to verify.

**Interactive demo (Dev app):** Open a Session whose reply contains a wrapped paragraph with inline code and a tool call, narrow the chat column until the inline code breaks across lines, press `⌘F` for a word in the tool body (and in Markdown), and drag a selection across both. Inline code wells and the amber find match stay visible and aligned under the translucent selection tint. (Offscreen snapshots render inactive windows with no selection, so `uv run python scripts/loopflow-dev.py screenshots` verifies resting parity only.)

## Noun inventory

| Noun | Status | Role / replacement |
| --- | --- | --- |
| `HighlightedText` (`swift/LoopflowDesign/Data/HighlightedText.swift`) | **survives** (new) | Sole `LoopflowDesign` view that renders `AttributedString` run backgrounds behind selectable text so TextKit 2 cannot strip them. |
| `AttributedString.backgroundColor` | **survives** | Canonical way callers declare a run highlight (inline code, find match, diff word); unchanged across `MarkdownBlocks.Row.styled`, `MarkdownBlocks.Block.highlighted`, and `ChatTimelineRowViews.highlighted`. |
| `DiffSurface.Row.plainCode` | **deleted** | Replaced by `DiffSurface.Row.code(wordFill:) -> AttributedString` rendered via `HighlightedText`. |
| `DiffSurface.Row.highlightedCode(wordFill:)` | **deleted** | Collapsed into `DiffSurface.Row.code(wordFill:) -> AttributedString`. |
| `LoopflowPalette.diffLine(_:selected:cursor:)` | **survives** (reshaped) | Returns `(marker: String, code: AttributedString, fill: Color, gutter: Color)` instead of `highlightedCode: Text?`. |
| `DiffSurface.Row` blank-line `" "` fallback | **survives, unproven** | Stays inside `DiffSurface.Row.code(wordFill:)` (not in `HighlightedText`, so empty Markdown table cells and tool payloads stay genuinely empty). Both callers put a non-empty marker `Text` in the same `HStack`, so the row may hold its height without it; deletion test is under `## Deferred findings`. |
| Find-match fill `keyboardFocus.opacity(0.45)` | **survives, two owners** | Spelled twice (`MarkdownBlocks.swift:72`, `ChatTimelineRowViews.swift:442`). Untouched here; collapse is under `## Deferred findings`. |
| `MarkdownBlocks.Highlight` / `Block.highlighted` / `Row.styled` | **survives** | Keep existing bodies and tests; only the `Text(...)` render sites switch to `HighlightedText(...)`. |
| `MarkdownCodeWell` | **survives** | Switches `codeText` from `Text(text)` to `HighlightedText(text)` so find matches in fenced code blocks also survive selection. |
| `ChatTimelineRowViews.highlighted` | **survives** | Keeps its body; `payload` renders `HighlightedText(highlighted(...))`. |
| `TextSelectionPainter` | **survives** | Unchanged; remains the sole setter of `NSTextView.selectedTextAttributes`. |

No SQLite schema, wire DTO, or migration pieces.

## Design & probe facts

Probed on macOS 26.7 (`.lf/scratch/probe/probe.swift` + attribute/pixel parity probes):

- SwiftUI draws selectable `Text` itself until the first drag, then mounts a TextKit 2 `NSTextView` over it. That view strips `backgroundColor` from selected characters while remaining transparent behind the selection tint, so a background layer shows through.
- A twin `Text` inside `.background(alignment: .topLeading)` inherits environment modifiers (`.font`, `.fontWeight`, `.lineSpacing`, `.multilineTextAlignment`, `.lineLimit`) and wraps to identical lines (`Text.LayoutKey` reports identical sizes and line rects at 150, 197, and 280 pt, including inline code broken mid-token).
- **Empty wash fast path:** When no run has `backgroundColor != nil`, `wash` is `nil` and `HighlightedText` renders a single `Text(ink)` with zero extra layout.
- **Attribute stripping on `wash`:**
  - `wash.foregroundColor = .clear` (must clear the attribute, not just `.foregroundStyle`, because `MarkdownBlocks.Row.styled` sets per-run `foregroundColor` on code and links).
  - `wash.link = nil`, `wash.underlineStyle = nil`, `wash.strikethroughStyle = nil`. Probe confirmed:
    1. Zero ink/tint/underline/strikethrough pixel leaks even with `~~strikethrough~~`, `.tint(.green)`, and `.foregroundStyle(.purple)` active.
    2. Keeping `.link` on `wash` forces SwiftUI's AppKit interactive text backend, which inflates `backgroundColor` rects into the `4.5 pt` `lineSpacing` gap; stripping `.link` keeps `wash` on SwiftUI's lightweight `CGTextLayer` renderer, keeps glyph alignment identical (`y=[64..86]` centered inside `y=[58..88]`), and matches unlinked paragraph wells.
  - Fonts, characters, and `inlinePresentationIntent` (bold, italic, `.code`) remain untouched on `wash` so line breaks match identically.
- **Pixel parity tolerance:** Highlight boxes alone (clear ink) match single-layer `Text` with **0 diff pixels** (`maxDelta == 0.0`). With opaque ink on top of `wash`, CoreGraphics composites glyph antialiasing over a separate layer with `maxDelta <= 0.04` (`0` pixels `> 0.05`). `HighlightedTextTests` asserts both (0-diff highlight boxes + `<= 0.05` composited delta), never raw byte equality on full-ink bitmaps.
- **Blank diff rows:** `DiffSurface.Row.code(wordFill:)` returns `AttributedString(" ")` when `text.isEmpty`; `HighlightedText` preserves empty input verbatim rather than injecting a space into empty Markdown table cells or tool payloads.

```swift
/// Text whose run backgrounds stay visible under a Desktop text selection.
/// TextKit strips attributed backgrounds inside a selection, so highlights
/// render on an inkless, non-selectable copy laid out behind the ink.
public struct HighlightedText: View {
    private let ink: AttributedString
    private let wash: AttributedString?

    public init(_ text: AttributedString) {
        if text.runs.contains(where: { $0.backgroundColor != nil }) {
            var foreground = text
            foreground.backgroundColor = nil
            var background = text
            background.foregroundColor = .clear
            background.link = nil
            background.underlineStyle = nil
            background.strikethroughStyle = nil
            ink = foreground
            wash = background
        } else {
            ink = text
            wash = nil
        }
    }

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

## Source of truth & affected surfaces

- **Canonical representation:** `AttributedString` with `backgroundColor` runs. Callers style layout metrics (`.font`, `.fontWeight`, `.lineSpacing`, `.foregroundStyle`) outside `HighlightedText` so both layers receive identical environment values; per-run fonts travel inside the `AttributedString` (`scale.code` on macOS).
- **Direct callers (all 4 `AttributedString.backgroundColor` sites in `swift/`):**
  1. `swift/Loopflow/Views/MarkdownBlocks.swift` — `MarkdownBlocks.Row.content` (headings, paragraphs, quotes, table cells) and `MarkdownCodeWell.codeText` (fenced code blocks). Automatically covers Chat replies, Briefs, `LandedDetail`, and Mobile `TaskWorkspaceView` (both standalone chat and bound Work sessions).
  2. `swift/Loopflow/Views/Chat/ChatTimelineRowViews.swift` — `payload` (tool input/output find matches).
  3. `swift/LoopflowDesign/Data/DiffSurface.swift` — `DiffSurface.line` (Companion Changes diff words).
  4. `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift` — `ChatTurnDiffFile.lineLabel` (Chat turn diff words).
- **Sibling surfaces verified unaffected:**
  - `CodeSurface` / `CodeSyntaxHighlighter`: sets only `foregroundColor`, never `backgroundColor`.
  - `ChatSelectionCiteMac`: `wash` has `.textSelection(.disabled)` and `.allowsHitTesting(false)`, so only `Text(ink)` becomes a selectable `NSTextField`; selection citation works unchanged.
  - Review pages (`rust/loopflow-definitions/src/builtins/page/theme.css`): browsers preserve element backgrounds under translucent `::selection` (handled in #2357).
  - Mobile (iOS): compiles `HighlightedText` identically with zero `#if os(...)` splits (`scripts/check_swift_multiplatform_boundaries.py`).
- **Docs updated (written in `write-docs`):**
  - `DESIGN.md` — added `HighlightedText` under `### Data` and updated the `Text selection` bullet under `### Colour invariants` from diff-words-only to run backgrounds via `HighlightedText`.
  - `swift/LoopflowDesign/Themes/README.md` — replaced the stale caveat under `### Text selection` so it documents that inline code wells and find highlights in Markdown and Chat tool output also show through Desktop text selections.
- **Absent / empty states:** No highlight runs → `wash == nil` (single `Text`). Empty string → empty `Text` (only `DiffSurface.Row.code` substitutes `" "` for blank diff rows). Inactive windows → macOS unemphasized gray selection (already documented in `swift/LoopflowDesign/Themes/README.md:99`).

## Boundaries & security

- **Performance:** Plain text without `backgroundColor` pays one `runs.contains` scan and renders a single `Text`. Any block with a run background lays out two `Text` views. Inline code alone triggers that, and agent replies use inline code in most paragraphs, so in Chat the second layout is the common case, not the exception; Mobile pays it with no selection to protect. Accepted without caching. The exit if scrolling shows it is a `#if os(macOS)` around the split in `HighlightedText.init` (with the required fallback branch), which gives Mobile the single-layer path back.
- **Multiplatform:** `HighlightedText` lives in `swift/LoopflowDesign/Data/` using pure SwiftUI (no AppKit/UIKit imports, no `#if os(...)`).
- **Design discipline:** Because `backgroundColor` is legitimately set inside helper functions rather than inline inside `Text(...)`, a regex check in `DesignDisciplineTests` would either miss indirect calls or false-positive. Enforce the rule via `DESIGN.md` prose plus caller tests in `HighlightedTextTests`.
- **Security and privacy:** Pure presentation layer over already-rendered `AttributedString` values. No auth, secrets, outbound data, install/release changes, or untrusted input parsing changes; `lf security-review` is not needed.

## What goes

- **Deleted symbols:** `DiffSurface.Row.plainCode`, `DiffSurface.Row.highlightedCode(wordFill:)`, the inline `.background { paint.highlightedCode?... }` block in `DiffSurface.line`, and the `(paint.highlightedCode ?? row.plainCode)` fallback in `ChatTurnDiffCard.swift:263`.
- **Rewritten test assertions** (tied to the deleted `plainCode` / `highlightedCode` split):
  - `swift/LoopflowTests/WorkCompanionTests.swift` (~369–375 and ~412–419): assert `code.attributedString()` has zero `backgroundColor` runs and `code.background().find(ViewType.Text.self).attributedString()` has `foregroundColor == .clear` and the expected `backgroundColor` run.
  - `swift/LoopflowTests/ChatTurnDiffTests.swift` (~66–72 and ~127–129): assert changed-word highlights live on `HighlightedText`'s background wash with clear foreground (not on the top `Text`), and truncated rows with no changed spans have zero `backgroundColor` runs and an empty background.
- **Unchanged / survives:** `DiffSurface.Row.text`, `Row.isHunk`, span-based `init`, and `MarkdownReferenceTests.highlightTargetsOneCellWithoutReplacingItsFormatting`.
- **Exclusions (separate future work if desired):** Rounded/padded inline code pills via `Text.LayoutKey` (changes resting visuals), and custom inactive-window selection rendering.

## Passes

1. Built in `4500250cf6` — shared `HighlightedText`, empty/plain fast path and pixel tests at 150/197/280 pt. See the linked decoration finding below.
2. Built in `39b64ab194` — switched all four callers and removed the separate diff renderer. Tool find coverage extends `SessionChatViewTests.findMakesCollapsedReadOutputVisibleAndClosingRestoresTheRows`.
3. Verified `39b64ab194` — focused Swift, design and boundary checks passed. Inspected Chat, pinned diffs and Changes in all three themes under `.lf/scratch/screenshots/` and `catalog/`. Active-window demo remains for review.

## Visual Intent

- **Chrome budget.** None added, none removed. Zero changes to `WindowHeader`, `PaneHeader`, `Composer`, or controls.
- **Hierarchy.** Unchanged at rest (with a minor cleanup on paragraphs containing both a link and inline code: wells now stay flush to the glyph line box instead of bleeding into the `4.5 pt` `lineSpacing` gap). Under a selection, inline code wells and find matches remain below body ink and above the translucent selection tint; nothing new competes in a one-second squint.
- **Surfaces and themes.** Introduces `LoopflowDesign`'s `HighlightedText`; reuses existing `codeWell`, `keyboardFocus` at 45%, `diffAdded.word` / `diffRemoved.word`, and `.codeWell()`. Zero new colors, zero changes to the 24 bundled themes.
- **Visual verification.** Render and inspect `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` on Loopflow Dark, Loopflow Light, and Terracotta to verify resting chat prose, tool bodies, diff cards, and Changes rows match `main` (apart from cleaner non-bleeding wells on linked paragraphs). Check active selection compositing interactively in the Dev app per the demo across the same three themes.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Second layout is the common case in Chat, and Mobile pays it for a Desktop-only problem.** Kept: one unconditional rule, one render path. Alternative: gate the split to macOS inside `HighlightedText.init` (about 6 lines, plus Mobile resting screenshots become a second look to verify). Take it only on a measured scroll regression.
- **`HighlightedText` joins three other "highlight" nouns** (`MarkdownBlocks.Highlight` is a find-match location, `DiffHighlight` is a palette color pair, `CodeSyntaxHighlighter` sets foreground only and does not use this view). Inline code wells are not highlights either. Kept the name; the `DESIGN.md` entry must define the view by "run backgrounds" and say syntax color does not need it. A rename touches four call sites and stays cheap.
- **Blank diff-row `" "` fallback may be dead.** Note, not a fix: delete it in `Row.code(wordFill:)`, render Changes and a Chat turn diff with an empty context line, and keep the deletion if row height and baseline hold.
- **Find-match fill has two owners.** Separate outcome, about 10 lines: one `LoopflowPalette` member replaces both `keyboardFocus.opacity(0.45)` spellings.
- **`<= 0.05` composited tolerance tests CoreGraphics as much as the view.** Note: the 0-diff highlight-box comparison and the attribute invariants carry the proof; if the tolerance ever flakes across macOS versions, drop that assertion before widening it.

## Implementation findings

The initial all-ink parity assumption failed for decorated links. AppKit positions underline and strike strokes differently with a link than the single-layer unlinked reference (up to 178/255 at the underline). With Loopflow Dark colors, other ink differed by at most 8/255. Keep the 0.05 tolerance on linked ink without these strokes and on unlinked ink with strikethrough. Compare decorated linked backgrounds exactly and verify decorations remain on the selectable text. Artificial high-contrast purple ink against red exceeded 0.05 too, so use the real palette.

Offscreen drag evidence in `.lf/scratch/probe/` uses the built MarkdownBlocks and ChatTimelineRowView. Synthetic drags selected each string once (87 and 50 UTF-16 units). The offscreen window paints macOS opaque inactive gray even with the theme in selectedTextAttributes. For the six `*-simulated-tint.png` captures only, the scratch probes replaced that gray on the selection layers with each theme’s textSelectionPaint. Inline code aligned on both lines and both find matches showed through in Loopflow Dark, Loopflow Light and Terracotta. This isolates compositing. Verify actual active-window tint delivery in the Dev app during review.
