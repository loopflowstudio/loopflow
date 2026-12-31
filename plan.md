# Soften `palette.shadow` for floating Notices

Task `6acf8c`. Follow-up from `9c661d` (PR #2492) ship-review f2, choice 2a. One-line token fix, one PR.

## Outcome & demo

Floating Notices cast the faint, tight shadow `DESIGN.md:88` specifies (`0.12` light / `0.22` dark) instead of an opaque `#000000` halo. On Loopflow Light, the pill reads as a quiet layer resting above the sheet and the header divider above it stays clean; on Loopflow Dark and Terracotta, the black glow disappears while the pill's `surfaceElement` fill and `1 pt` border preserve clear separation. On Light the border is one level from the fill (`#e8e8e5` on `#e9e9e6`), so the fill against the white sheet (`233` on `255`) carries the edge.

**Mechanism** — one line in `swift/LoopflowDesign/Tokens/BrandColors.swift` (`LoopflowPalette.shadow`, line 92):

```swift
public var shadow: Color { definition.shadow.color.opacity(isDark ? 0.22 : 0.12) }
```

This mirrors `LoopflowPalette.stageEdge` (`text.opacity(isDark ? 0.16 : 0.20)`) directly above it. `PaletteDefinition.shadow` stays an opaque `ThemeRGB`, `loopflow-shadow` stays an RGB key in all 24 bundled and personal themes, and `Notice.swift:159` (`.shadow(color: palette.shadow, radius: 8, y: 2)`) stays untouched.

**Earlier PR check** — PR #2488 and PR #2492 changed iPhone Notice layout, insets, and edge anchoring; neither touched `LoopflowPalette.shadow`, which has been opaque since whole-app theming landed in PR #1560. PR #2492's light-theme captures surfaced this pre-existing projection bug. No redesign is warranted.

**Headless acceptance check:**
1. Unit check: `scripts/test_desktop.sh --filter 'WorkPaletteTests|ThemeTests|DesignDisciplineTests|DesignRatchetTests'` passes, including a new `WorkPaletteTests` test asserting `palette.shadow` resolves to alpha `Float(0.12)` on Loopflow Light, `Float(0.22)` on Loopflow Dark, and keeps the RGB of a non-black custom `definition.shadow`.
2. Visual & pixel check: iPhone Simulator captures (`testSheetNoticesInsetAcrossThemes` and `testMobileReviewScreens`) before vs. after via `scripts/diff_screenshots.py` show pixel deltas confined to the shadow ring around the Notice pill, with pill interior and position unchanged; on `notice-sheet-Loopflow-Light.png`, the darkest pixel in the 9 pt band above the pill's top edge lightens from ~`rgb(155)` to `>= rgb(240)` (predicted `243`: the `9c661d` capture shows 39% shadow coverage on a `255` sheet; below the pill, `105` → ~`237`). `testNoticeViewAnchorsToItsEdgeOnPhone` continues to pass.

## Noun inventory

| Noun | Status | Role / rationale |
|---|---|---|
| `PaletteDefinition.shadow` (`ThemeRGB`) | `survives` | Stored per-theme shadow tint (`loopflow-shadow`, defaulting to ANSI color 0 on Ghostty import). Two readers: `LoopflowPalette.shadow` and the web page root (`scripts/theme_catalogue.py:508`). Deletion tested and rejected here: it changes the theme file format and the Theme Editor. |
| `LoopflowPalette.shadow` (`Color`) | `survives` | Projected SwiftUI shadow paint; gains the `isDark ? 0.22 : 0.12` opacity rule from `DESIGN.md:88`. |
| `NoticeView` / `NoticePill` (`Notice.swift`) | `survives` | Only caller of `palette.shadow` and only `.shadow(` in `swift/`; untouched. |
| `NoticePresentation` (`NoticePresentation.swift`) | `survives` | macOS `NSPanel` host (`panel.hasShadow = true`) and iOS horizontal inset modifier; untouched. |
| Per-theme `ThemePaint` for shadow / `loopflow-shadow-opacity` | `deleted` (rejected) | Adds a file key, editor slider, and 24 theme edits to encode a two-value light/dark rule. |
| Call-site `.opacity(...)` in `Notice.swift` | `collapsed` into `LoopflowPalette.shadow` | Prevents future floats from having to repeat the opacity rule. |
| `floatShadow()` modifier in `LoopflowDesign` | `deleted` (rejected) | Premature wrapper while `Notice.swift:159` is the sole `.shadow(` callsite. |

Migration-only pieces: none (`loopflow-shadow` remains a 6-digit hex RGB key; no schema, config, or `release/unreleased/` migration).

## Source of truth & affected surfaces

- **Canonical source:** `LoopflowPalette.shadow` in `swift/LoopflowDesign/Tokens/BrandColors.swift:92`, projecting `PaletteDefinition.shadow` (`ThemeRGB`) with `isDark ? 0.22 : 0.12` per `DESIGN.md:88`.
- **Direct Swift consumers:**
  - `swift/Loopflow/Services/Notice.swift:159` — `.shadow(color: palette.shadow, radius: 8, y: 2)` on iPhone `NoticeView` (and the transient pre-attachment inline frame on Desktop).
- **Theme definition / persistence / editor (read `PaletteDefinition.shadow`, unaffected by projection):**
  - `swift/LoopflowDesign/Tokens/ThemeFile.swift:21` — `("shadow", \.shadow)` for `loopflow-shadow`.
  - `swift/LoopflowDesign/Tokens/GhosttyThemeMapping.swift:122` — derives `shadow: indexed[0]` when `loopflow-shadow` is absent from an imported Ghostty theme.
  - `swift/LoopflowDesign/Themes/Catalogue/*` — all 24 built-in themes set `loopflow-shadow = #000000`.
  - `swift/LoopflowMac/Views/ThemeEditor.swift:24` — edits `\.shadow` (`ThemeRGB` swatch).
- **Unaffected sibling surfaces:**
  - **Desktop windows (`NoticePresentation.swift:137`):** once the child `NSPanel` attaches, Desktop hides the inline `NoticeView` and renders bare `NoticePill` with AppKit's `panel.hasShadow = true`. Desktop catalog (`DesignCatalogView.swift:298`) also renders bare `NoticePill`. Desktop screenshots verify no unintended change.
  - **Web / Review page CSS (`scripts/theme_catalogue.py:518-522`):** already applies explicit `rgba` shadow opacities (`0.14`/`0.08` light, `0.44`/`0.30` dark) independently.
- **Absent / error states:** an imported theme omitting `loopflow-shadow` falls back to ANSI color 0 via `GhosttyThemeMapping.swift:122`, which still receives the `0.12` / `0.22` projection. No new error states.
- **Probe note for tests:** `Color.resolve(in:).opacity` is a `Float` (32-bit); `WorkPaletteTests` should compare `resolved.opacity` against `Float(expected)` (or within `0.001`) rather than strict `Double` equality, and check both built-in themes and a non-black custom shadow tint.

## Visual Intent

- **Chrome budget.** Removes visual weight, adds zero chrome. The Notice retains its `surfaceElement` fill and `1 pt` `palette.border`; the halo immediately outside the pill drops from ~39% black (`rgb(155)` on white) to ~6% (`>= rgb(240)` on white) on light themes.
- **Hierarchy.** The sheet or panel header remains the primary heading. The Notice reads as one quiet floating layer above content, separated first by `surfaceElement` ground (plus the `1 pt` border on dark themes; on Light it matches the fill), second by a faint tight shadow. No header or pane geometry changes.
- **Surfaces and themes.** One rule derived strictly from `isDark`, matching `DESIGN.md:88`, with zero per-theme branches across all 24 bundled themes. A personal theme's `loopflow-shadow` RGB still tints the shadow.
- **Visual verification.** Render and inspect every affected PNG directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`:
  - iPhone Simulator: `notice-panel-*`, `notice-sheet-*`, `notice-ready-sheet-*`, and `mobile-review-*` (base vs. head + diff sheets). Confirm no dark band between header divider and pill on Light, clear separation from the sheet ground on Dark and Terracotta, and crisp text.
  - Desktop & Design Catalog: capture Desktop and catalog screenshots and confirm the catalog `NoticePill` specimen and Desktop surfaces are unchanged.

## Boundaries & security

- **Performance / scale / recovery:** Pure computed `Color` property; zero allocations, zero I/O, zero migration or recovery path.
- **Security and privacy:** No auth, secrets, outbound network data, credential forwarding, install/release changes, or untrusted input. `lf security-review` is not needed.

## What goes

- **Deleted:** nothing. `loopflow-shadow`, `ThemeFile.appRoles`, `GhosttyThemeMapping`, and the Theme Editor "Shadow" swatch all survive.
- **Exclusions (not in this change):**
  - Bringing Desktop's `NSPanel` shadow (`NoticePresentation.swift:137`) under the SwiftUI float recipe (`hasShadow = false` + shadow padding) is a separate Task if wanted.
  - `Notice.swift:159` keeps `radius: 8` and `palette.border` (`DESIGN.md:88` mentions `blur: 8` and `1 pt borderStrong`). See `.lf/scratch/questions.md` #2 and Deferred findings d1.

## Passes

Single end-to-end pass (1-line token change + 1 unit test + visual proof):

1. **Capture baseline before editing** (at base commit `3fa51e45db`):
   ```sh
   uv run python scripts/test_ios.py --screenshots --output .lf/scratch/screenshots/ios-base \
     -only-testing:LoopflowiOSTests/WorkActionsTests/testSheetNoticesInsetAcrossThemes \
     -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens
   ```
2. **Apply edit & unit test:**
   - Update `swift/LoopflowDesign/Tokens/BrandColors.swift:92`:
     `public var shadow: Color { definition.shadow.color.opacity(isDark ? 0.22 : 0.12) }`
   - Add a test in `swift/LoopflowTests/WorkPaletteTests.swift` over Loopflow Light, Loopflow Dark, and a tinted custom `PaletteDefinition`, asserting `palette.shadow` preserves `definition.shadow` RGB and resolves to alpha `Float(0.22)` when dark and `Float(0.12)` when light.
3. **Verify tests, captures, pixel measurement, and inspect PNGs:**
   ```sh
   scripts/test_desktop.sh --filter 'WorkPaletteTests|ThemeTests|DesignDisciplineTests|DesignRatchetTests'
   uv run python scripts/test_ios.py --screenshots --output .lf/scratch/screenshots/ios-head \
     -only-testing:LoopflowiOSTests/WorkActionsTests/testSheetNoticesInsetAcrossThemes \
     -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens
   uv run python scripts/diff_screenshots.py .lf/scratch/screenshots/ios-base .lf/scratch/screenshots/ios-head \
     --write .lf/scratch/screenshots/ios-diff
   uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/WorkActionsTests/testNoticeViewAnchorsToItsEdgeOnPhone
   uv run python scripts/loopflow-dev.py screenshots --output .lf/scratch/screenshots/desktop
   uv run python scripts/loopflow-dev.py screenshots --catalog --skip-build --output .lf/scratch/screenshots/catalog
   ```
   - Measure the darkest pixel in the 9 pt band above the pill's top edge on `notice-sheet-Loopflow-Light.png` (base vs. head) and record the before → after RGB values.
   - Open and inspect the rendered PNGs for `Loopflow Dark`, `Loopflow Light`, and `Terracotta` across iPhone (`notice-*`, `mobile-review-*`) and Desktop/catalog.
   - Check `.lf/scratch/questions.md` #1 and #2 against the rendered captures before finalizing.

## Deferred findings

From concept-review (plan pass, `.lf/scratch/concept-review.html`). None blocks the outcome; `ship-review` decides with head captures.

- **d1 — Light pill has no visible border.** `Notice.swift:228` strokes `palette.border`; `DESIGN.md:88` says `borderStrong`. If `notice-sheet-Loopflow-Light.png` at head reads edgeless, stroke `palette.borderStrong` (`#d9d9d5`). That changes the Desktop panel and catalog specimen too, so their captures would no longer be "unchanged". The earlier `radius: 4` lever is unlikely to be needed: the shadow's tail at the header divider is 4% coverage, about half a percent at `0.12`.
- **d2 — Three float-shadow recipes.** iPhone SwiftUI `.shadow`, Desktop `panel.hasShadow`, and web `0 8px 26px` / `0 10px 30px` (`scripts/theme_catalogue.py:518-522`) against `DESIGN.md:88`'s "one tight recipe… wide ambient shadows are forbidden everywhere". Separate Task if wanted: tighten the web tokens or scope the doc to native floats.
- **d3 — `loopflow-shadow` is `#000000` in all 24 themes.** Survives as a personal-theme tint; no evidence one is set. Note only.

