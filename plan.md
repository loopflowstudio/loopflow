# Theme text-selection colors on Review pages and Loopflow Mobile

Follow-up to #2339 (Desktop). Design only; nothing built yet.

## What a person sees

Select text anywhere Loopflow draws it and the highlight is the theme's
text-selection color with readable glyphs: Desktop fields (shipped), Review
pages in a browser, Desktop or Mobile, and Mobile's composer and fields.

Demo: `lf page build` a page holding prose, a code block and a diff; open it
with `lf page show`, drag across an added line and a paragraph. Both show the
same quiet grey step as a selected Desktop composer, in light and dark. Then
in the Simulator, select text in the Chat composer and in a Review page.

## Observations (measured at e073c31ee0)

- Review pages never follow the active theme. `theme.css` is generated from
  Loopflow Light and Dark by `scripts/theme_catalogue.py` (`PAGE_ROLES`) and
  switches on `prefers-color-scheme`. Selection today is the browser default.
- Selecting text is the note gesture on a page (`runtime.js` selection pill),
  and diff rows are a main target.
- A solid Loopflow Light fill (`#e5e5e2`) disappears on page surfaces other
  than white: 1.26:1 on `--lf-bg`, 1.14 on `--lf-surface-muted` (code, `pre`),
  1.04 on `--lf-surface-element`, 1.01 on `--lf-success-fill` (added diff rows),
  1.07 on `--lf-failure-fill`. Dark holds 1.38–2.06 everywhere. Every other
  bundled theme is ≥ 1.46 on its own muted and element surfaces; Loopflow Light
  is the outlier, and it is the one pages use.
- Mobile has no selection API like `selectedTextAttributes`. UIKit draws the
  highlight from `tintColor` at a system alpha and leaves glyph color alone.
  Tints today are ad hoc: `text` on the deck, list and workspace; `accentInk`
  on Machine connection and New Task; `linkInk` on Markdown (for link color).
- iOS 17+ exposes `UITextSelectionDisplayInteraction.highlightView`, but only
  for text views the app owns. Deployment target is iOS 18.

## Review pages (indivisible, small)

Two generated variables per appearance and one rule in `base.css`:

```css
::selection { background: var(--lf-text-selection-fill); color: var(--lf-text-selection-ink); }
```

`--lf-text-selection-ink` is the theme's `text-selection-ink`.
`--lf-text-selection-fill` is the theme's fill written as a tint of that ink:
`rgba(ink, a)`, with `a` solved so it lands on `text-selection-fill` over
`surface` (Light 0.116, Dark 0.213). Over white it is Desktop's fill within
2/255; over a code well or a diff row it keeps the same step instead of
vanishing (Light: 1.26:1 on every page ground, added rows included, rather than 1.01; Dark ink stays ≥ 4.72:1).

`scripts/theme_catalogue.py`:

```python
def selection_tint(theme: dict) -> str   # "rgba(r, g, b, a)"
```

- Solve `a` by least squares across channels; raise if any channel misses the
  fill by more than 3/255 over `surface`.
- Raise if ink on the composite is under 4.5:1, or the composite under 1.2:1,
  against any page ground: `background`, `surface`, `surface-muted`,
  `surface-element`, and the four tone fills. Generation fails; no fallback.
- `_page_root` adds both tokens. `PAGE_ROLES` gains `text-selection-ink`.

Repositories override either variable in `.lf/theme.css` with any color.
`docs/orchestration.md` (near the `--lf-accent` example) gains the two names.

## Loopflow Mobile (follow-up increment, same PR if the probe is clean)

One derived color in `LoopflowDesign`, used only by text surfaces:

```swift
extension PaletteDefinition {
    /// Opaque tint whose UIKit selection highlight lands on `textSelectionFill` over `surface`.
    public var textSelectionTint: ThemeRGB
}
extension View { public func textSelectionTint() -> some View }   // iOS: .tint(palette…); macOS: self
```

`tint = surface + (fill − surface) / systemAlpha`, clamped to gamut. A fill
too far from the surface to reach (Contrast Light) clamps to the nearest
reachable highlight.

Applied at: `InputField`'s `TextField`, the composer `Editor.tintColor`,
`MobileReviewPage`'s `WKWebView.tintColor` (iOS WebKit is assumed to ignore
`::selection` and draw from tint), and the raw `TextField`/`TextEditor` sites
in `LoopflowiOS` and `Loopflow/Views/Chat`. Screen-level `.tint(text)` and
Markdown's `.tint(linkInk)` stay: they color controls and links.

Limits to state in the docs, not hide: the caret and handles take the same
tint; selected glyphs keep their own color, so `text-selection-ink` shows only
where it equals `text` (true for all 24 bundled themes).

## Constraints

- `LoopflowDesign` stays free of app imports; the tint is palette math.
- No second selection rule on Desktop; `TextSelectionPainter` is untouched.
- Handwritten theme values do not change here.

## Delete — do not maintain

- README line "Loopflow Mobile uses its tint" and the DESIGN.md Text selection
  bullet's Desktop-only wording: rewrite to the three surfaces.
- `.tint(theme.palette.accentInk)` on `MachineConnectionView` and
  `MobileNewTaskView` where its only job is the field caret (check each for
  tinted buttons before removing).
- Nothing else: no earlier page or Mobile selection attempt exists.

## Slices, riskiest first

1. **Simulator probe.** Select all in a `UITextView` and in a `WKWebView`
   page on a known ground; sample the highlight pixel. Yields `systemAlpha`,
   whether iOS WebKit honors `::selection`, and whether
   `Text.textSelection(.enabled)` draws a range highlight at all. If the alpha
   is not a constant, Mobile falls back to `tint = textSelectionInk` (neutral,
   matches derived themes by construction) and the open question below stands.
2. **Pages.** Generator, `theme.css`, `base.css`, docs.
3. **Mobile.** Token, modifier, call sites, docs.

## Verify

- `uv run python scripts/theme_catalogue.py --check` → no stale files.
- `uv run pytest python/tests/test_theme_catalogue.py` with a new case:
  composite over `surface` within 3/255 of the fill for both themes, and the
  contrast floors above.
- `cargo test -p loopflow --test page_tests` (one at a time, `LF_*` unset): a
  built page contains the `::selection` rule and both variables; the existing
  override-order test still passes.
- `ThemeTests`: `textSelectionTint` at the measured alpha composites to the
  fill within tolerance for Loopflow Light, Dark and Terracotta; clamps for
  Contrast Light.
- Screenshots: a page with a selection across prose, code and an added diff
  row in light and dark; Simulator captures of a composer selection.

## Visual Intent

- **Chrome budget.** No chrome added, folded or removed.
- **Hierarchy.** Unchanged. A selection is a quiet fill step under the same
  glyphs; it never outranks headings or the note highlight's accent underline.
- **Surfaces and themes.** No new primitives. One palette-derived tint in
  `LoopflowDesign/Tokens`; `InputField` adopts it. Neutral in all 24 themes
  except where a theme's own fill carries hue.
- **Visual verification.** Page screenshots (light, dark) with selections on
  white, code well and diff rows; Simulator captures of the composer and a
  Review page in Loopflow Dark, Loopflow Light and Terracotta.

## Follow-ups (not in this Task)

- Review pages shown in Desktop and Mobile wear the active theme (host injects
  `--lf-*`), instead of always Loopflow Light/Dark by system appearance.
- Loopflow Light's solid fill has the same 1.01–1.14:1 collision on Desktop
  code wells and diff lines; the theme check compares the fill to `surface`
  only.

Wave: flow (already placed).
