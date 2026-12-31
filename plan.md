# Soften `palette.shadow` for floating Notices

Task 6acf8c. Follow-up from 9c661d (PR #2492) ship-review f2, choice 2a. Indivisible change, one PR.

## What to build

A floating Notice casts the faint, tight shadow `DESIGN.md:88` already promises ("`0.12` light / `0.22` dark") instead of an opaque black halo. On Loopflow Light the pill reads as a layer resting just above the sheet; the header divider above it stays clean.

The change is one line in `swift/LoopflowDesign/Tokens/BrandColors.swift`:

```swift
// LoopflowPalette
public var shadow: Color { definition.shadow.color.opacity(isDark ? 0.22 : 0.12) }
```

The theme role stays a color (`loopflow-shadow`, the Theme Editor's "Shadow" swatch); the palette's `Color` projection carries the strength, the same way `stageEdge` does one line above it. `Notice.swift:159` (`.shadow(color: palette.shadow, radius: 8, y: 2)`) is untouched.

## Observations

- `PaletteDefinition.shadow` is a `ThemeRGB`; `LoopflowPalette.shadow` projects it as a fully opaque `Color`. All 24 bundled themes set `loopflow-shadow = #000000`; personal themes without the key derive it from ANSI color 0 (`GhosttyThemeMapping.swift:122`).
- `Notice.swift:159` is the only reader of `palette.shadow` and the only `.shadow(` in `swift/`.
- Measured on the 9c661d capture `notice-sheet-Loopflow-Light.png` (3×): `rgb(155)`–`rgb(232)` in the first ~9 pt outside the pill, white by 18 pt. At 0.12 the same falloff peaks near `rgb(243)` on white.
- On Loopflow Dark the opaque shadow is a visible black glow on the sheet ground; at 0.22 it nearly disappears and the pill's border and lighter ground carry the separation.
- **Desktop never shows this shadow in a window.** `NoticePresentation` (macOS) hides the inline pill once the child `NSPanel` attaches and renders a bare `NoticePill` there; what you see is AppKit's `panel.hasShadow = true` window shadow. `palette.shadow` reaches Desktop only in the frames before the panel attaches. `DesignCatalogView.swift:298` also renders the bare pill. So Desktop verification is "nothing moved", and the visible evidence is iPhone.
- `scripts/theme_catalogue.py:518-522` has its own opacities for the web catalogue's CSS tokens. Separate surface, not touched.

## Constraints

- `DESIGN.md:88`: one tight recipe for floats; wide ambient shadows forbidden. Repository memory: no wide shadows, no glassmorphism.
- No theme-file format change: `loopflow-shadow` stays an RGB role, so existing personal theme files and `ThemeFile.appRoles` are unaffected and no `release/unreleased/` note is needed.
- No palette-specific branches; all 24 themes follow from `isDark`.

## Rejected

- **`shadow` as a `ThemePaint` with a per-theme opacity** (like `selectionFill`): adds a file key, an editor slider, and 24 file edits to express a two-value rule.
- **Opacity at the call site** (`palette.shadow.opacity(…)` in `Notice.swift`): the next float would have to restate it.
- **A `floatShadow()` modifier in LoopflowDesign** owning radius, offset, and color: right once a second float exists; with one caller it is a wrapper.

## Verify

Capture the baseline from this checkout before editing (HEAD is the base commit), then after:

```sh
uv run python scripts/test_ios.py --screenshots --output .lf/scratch/screenshots/base \
  -only-testing:LoopflowiOSTests/WorkActionsTests/testSheetNoticesInsetAcrossThemes \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens
# edit, then the same command with --output .lf/scratch/screenshots/head
uv run python scripts/diff_screenshots.py .lf/scratch/screenshots/base .lf/scratch/screenshots/head --write .lf/scratch/diff
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/WorkActionsTests/testNoticeViewAnchorsToItsEdgeOnPhone
scripts/test_desktop.sh --filter 'WorkPaletteTests|ThemeTests|DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/loopflow-dev.py screenshots
```

Expected:

- `notice-{panel,sheet,ready-sheet}-*` and `mobile-review-*` differ only in the ring around the pill; pill position and interior pixels are identical.
- Measurement to report (before → after): the darkest pixel in the 9 pt above the pill's top edge on `notice-sheet-Loopflow-Light.png`, expected about `rgb(155)` → `rgb(240)` or lighter.
- `testNoticeViewAnchorsToItsEdgeOnPhone` still passes: it samples fully opaque rows, and a fainter shadow cannot reach alpha 255.
- Desktop catalog captures are byte-identical to base for the Notice specimen.

New test, in `WorkPaletteTests.swift`, over `ThemeDefinition.builtins`: `palette.shadow` resolves to alpha 0.12 for light themes and 0.22 for dark. It fails if the projection goes opaque again, which is the regression this Task fixes.

## Visual Intent

- **Chrome budget.** Removes weight, adds nothing. The Notice keeps its border and ground; the halo around it drops from about 39% black to about 6% at the edge on light themes.
- **Hierarchy.** The sheet or panel header stays the heading. The Notice reads as one quiet layer above the content, separated by its `surfaceElement` ground and hairline first, shadow second.
- **Surfaces and themes.** One rule from `isDark`, matching `DESIGN.md:88`. No per-theme values. A personal theme's shadow color still tints it.
- **Visual verification.** Open every `notice-*` and `mobile-review-*` capture for Loopflow Dark, Loopflow Light, and Terracotta from the Simulator run above. Look for: no dark band between header divider and pill on Light; the pill still clearly separate from the sheet ground on Dark and Terracotta; crisp text. Desktop: confirm the catalog Notice specimen is unchanged.

## Delete — do not maintain

Nothing to remove. `loopflow-shadow` in theme files, `ThemeFile.appRoles`, and the Theme Editor swatch all survive.

## Slices

1. Baseline Simulator captures at the base commit.
2. The one-line projection change plus the `WorkPaletteTests` case.
3. Head captures, diff, measurement, open the PNGs.

## Not in this change

- **Desktop's Notice shadow is AppKit's window shadow**, wider than the recipe and not themed. Bringing it under the recipe means `hasShadow = false` and a panel sized for the pill's own shadow. Separate Task if wanted.
- **`DESIGN.md:88` says "`blur: 8`" and "`1 pt borderStrong`"; the code has SwiftUI `radius: 8` (about a 16 pt CSS blur, matching the measured 18 pt reach) and `palette.border`.** See questions.md 2.
