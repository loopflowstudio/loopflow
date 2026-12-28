# Theme text-selection colors on Review pages and Loopflow Mobile

Follow-up to dd4516 (PR #2339, Desktop). Probes completed on iOS 26.5 Simulator at `e073c31ee0`.

## Outcome & demo

Select text anywhere Loopflow draws it and the highlight uses the active theme's text-selection color with readable glyphs: Desktop fields (`TextSelectionPainter`, shipped), compiled Review pages (browsers, Desktop `TaskHTMLView`, and Mobile `MobileReviewPage`), and Loopflow Mobile inputs (Chat composer, New Work editor, Machine address, Terminal reply, Chat inline fields, and `InputField`).

**One rule decides whose color it is: a selection takes the theme of the ground the text sits on.** Mobile inputs sit on the Machine theme. A Review page is a Loopflow Light or Loopflow Dark document wherever it opens, so the same page shows the same selection in a browser, Desktop, and Mobile, whatever theme the app around it uses.

**Headless acceptance check:**
```bash
uv run python scripts/theme_catalogue.py --check \
  && uv run pytest python/tests/test_theme_catalogue.py \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration page_tests::page_build_expands_diffs < /dev/null \
  && swift test --package-path swift --filter 'ThemeTests|DesignRatchetTests|DesignDisciplineTests' \
  && uv run python scripts/check_swift_multiplatform_boundaries.py \
  && uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests
```
Plus visual inspection of:
1. A compiled Review page (`lf page build` with prose, inline code, `<pre>`, added/removed `<lf-diff>` rows, and a noted `.lf-hl` span) with active selections in light and dark mode.
2. iOS Simulator PNG captures exported from `LoopflowiOSTests` showing selected text in the Chat composer and a compiled Review page in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Passes

Pass 1 complete (`ba3b9000bc`). Catalogue checks and `--test integration page_tests::page_build_expands_diffs` passed (no standalone page_tests target). Inspected Chrome captures `.lf/scratch/selection-{light,dark}.png` from `.lf/scratch/selection.html` built with the local debug lf. The note underline and both diff tints remain visible.

Pass 2 complete (`d56462a53d`). Machine inputs use the base under the text. iOS 26.5 WebKit blends at 20% even in dark windows, so extended sRGB above white reaches #5A5C5F over the page's #2B2D30. Verified the live composer switch, page pixels, and compiled document in Light, Dark, and Terracotta (`.lf/scratch/ios-final/`). All ten MachineThemeTests, the temporary compiled-page demo, focused Swift and multiplatform checks passed.

## Review notes

- UIKit inputs keep selected glyphs in their own ink. The caret and handles share the solved tint. Out-of-gamut native input colors clamp per channel.
- The page follows the document's appearance. iOS WebKit ignores repository ::selection overrides. The pixel test guards the current WebKit opacity.
- Navigation .searchable bars still inherit the navigation tint. The modifier is scoped to individual text inputs to leave toolbar buttons alone. Future raw fields need the modifier too.
- Desktop still paints the solid Loopflow Light selection fill on code wells and diff lines. No Desktop behavior or catalogue values changed.

## Concept review (built, `77a6bb5be5`)

Advance. The code carries the ground rule at every site the outcome names; no Review targets. Page: `.lf/scratch/concept-review.html`.

## Deferred findings

For `ship-review`. None changes what ships here.

- **Mobile inputs have no single owner** (separate outcome, about a day). Eight raw fields bypass `InputField` and restate their ground beside the line that paints it; nothing fails when a new field omits `.textSelectionTint`. Fold into `InputField` (needs a vertical axis and a bare style) or add a `DesignDisciplineTests` source rule. The two `.searchable` bars belong to the same Task.
- **Loopflow Light's `#e5e5e2` on Desktop code wells and diff lines** (separate outcome, small). Solid fill is 1.01:1 on an added diff row.
- Note: on a dark page, body text on `--lf-bg` selects at about `(86, 87, 88)` in browsers and `(90, 92, 95)` on Mobile, because the CSS opacity is solved over `surface` and the Mobile tint over `background`.
- Note: the dark page tint is out of gamut by design; `testReviewSelectionFollowsThePageAppearance` is the tripwire for an iOS opacity or clamping change.
- Challenged and kept: carets and handles take the selection hue on Mobile (questions.md 3).
