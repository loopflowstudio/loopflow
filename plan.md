# Theme text-selection colors on Review pages and Loopflow Mobile

Follow-up to dd4516 (PR #2339, Desktop). Probes completed on iOS 26.5 Simulator at `e073c31ee0`.

## Outcome & demo

Select text anywhere Loopflow draws it and the highlight uses the active theme's text-selection color with readable glyphs: Desktop fields (`TextSelectionPainter`, shipped), compiled Review pages (browsers, Desktop `TaskHTMLView`, and Mobile `MobileReviewPage`), and Loopflow Mobile inputs (Chat composer, New Work editor, Machine address, Terminal reply, Chat inline fields, and `InputField`).

**One rule decides whose color it is: a selection takes the theme of the ground the text sits on.** Mobile inputs sit on the Machine theme. A Review page is a Loopflow Light or Loopflow Dark document wherever it opens, so the same page shows the same selection in a browser, Desktop, and Mobile, whatever theme the app around it uses.

**Headless acceptance check:**
```bash
uv run python scripts/theme_catalogue.py --check \
  && uv run pytest python/tests/test_theme_catalogue.py \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test page_tests < /dev/null \
  && swift test --package-path swift --filter 'ThemeTests|DesignRatchetTests|DesignDisciplineTests' \
  && uv run python scripts/check_swift_multiplatform_boundaries.py \
  && uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests
```
Plus visual inspection of:
1. A compiled Review page (`lf page build` with prose, inline code, `<pre>`, added/removed `<lf-diff>` rows, and a noted `.lf-hl` span) with active selections in light and dark mode.
2. iOS Simulator PNG captures exported from `LoopflowiOSTests` showing selected text in the Chat composer and a compiled Review page in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Measured probe facts (iOS 26.5 Simulator & Python)

Every open platform risk was measured directly before writing this plan:

1. **UIKit highlight alpha is appearance-dependent, not one constant:**
   - Light appearance (`!isDark`): UIKit composites `tintColor` at **exact `alpha = 0.20`** for both `UITextView` and `UITextField` (`#FFFFFF` + `#FF0000` → `(255, 204, 204)`).
   - Dark appearance (`isDark`): UIKit composites `tintColor` at **exact `alpha = 0.35`** for both `UITextView` and `UITextField` (`#323437` + `#FFFFFF` → `(122, 123, 125)`).
   - Solving `tint = clamp(surface + (fill - surface) / alpha, 0, 1)` hits **0/255 pixel error** on real iOS Simulator rendering for Loopflow Light (`#7D7D6E` → `(229, 229, 226)`), Loopflow Dark (`#A4A6A9` → `(90, 92, 95)`), and Terracotta (`#C49281` → `(111, 75, 64)`), and 0/255 across all 12 bundled dark themes (caret contrast 4.71–5.50:1). The 11 generated light themes whose fills darken `surface` past 20% clamp cleanly to `#000000` (nearest reachable UIKit highlight, caret contrast 18.6–20.8:1).
2. **iOS `WKWebView` ignores CSS `::selection`:** even with `::selection { background: #00ff00; color: #00ff00; }` (both normal and `contenteditable`), iOS WebKit paints the highlight solely from `WKWebView.tintColor` at UIKit's alpha (`(204, 204, 255)` for `#0000FF` tint on `#FFFFFF`). So on Mobile the web view's tint is the only lever, and it must be solved against the page's ground (Loopflow Light/Dark `surface`), not the Machine theme's: Terracotta's tint `#C49281` over a Loopflow Dark page composites to `(101, 85, 81)`, which is neither the page's `(90, 92, 95)` nor Terracotta's `(111, 75, 64)`. Dark-appearance `WKWebView` alpha was not probed; Pass 2's pixel test settles whether it is `0.35` like the text views.
3. **SwiftUI `Text.textSelection(.enabled)` on iOS** renders inside `_UIHostingView` with no `UITextView` or range highlight (long-press copy menu only). Nothing to tint.
4. **SwiftUI `.tint(...)` on `TextField`, `TextEditor`, and `UIViewRepresentable`** cleanly overrides an ancestor `.tint(...)` (`rgba=(1, 0, 0, 1)` inside a blue-tinted parent), updates live when `@Environment(\.palette)` changes, and adds zero `palette.` references outside `LoopflowDesign` (`DesignRatchetTests` stays unchanged).
5. **View-level `.tint(theme.palette.accentInk)` on `MobileNewTaskView` and `MachineConnectionView` must stay:** both screens rely on it for navigation/toolbar controls (`Close`, `Cancel`, `NavigationLink`, `AgentButtons`). Applying `.textSelectionTint()` directly to each text control overrides only the field.
6. **Review page tint contrast (Loopflow Light & Dark):**
   - A solid `#e5e5e2` fill in Loopflow Light drops to 1.01:1 on `--lf-success-fill` (added diff rows), 1.04:1 on `--lf-surface-element`, 1.07:1 on `--lf-failure-fill`, and 1.14:1 on `--lf-surface-muted`.
   - Writing `--lf-text-selection-fill` as `rgba(ink, a)` solved by least squares over `surface` gives:
     - Loopflow Light: `rgba(23, 22, 21, 0.116)` (`#171615` ink) — 2/255 error on `surface`, ink ≥ 10.69:1 and step 1.26–1.27:1 on all 8 page grounds (and 11.24:1 / 1.26:1 over `.lf-hl`).
     - Loopflow Dark: `rgba(245, 241, 234, 0.213)` (`#f5f1ea` ink) — 2/255 error on `surface`, ink ≥ 4.70:1 and step 1.75–1.91:1 on all 8 page grounds (and ≥ 4.61:1 / ≥ 1.73:1 over `.lf-hl`).

## Noun inventory

| Noun | Status | Rationale / target |
|---|---|---|
| `text-selection-fill`, `text-selection-ink` (theme catalogue & `PaletteDefinition`) | survives | Existing canonical color roles for text selection across Desktop, Review pages, and Mobile. |
| `--lf-text-selection-fill`, `--lf-text-selection-ink` (`page/theme.css`) | survives | CSS custom properties generated from Loopflow Light and Dark for `::selection` and `.lf/theme.css` overrides. |
| `page_selection_fill(theme)` (`scripts/theme_catalogue.py`) | survives, renamed from `selection_tint` | "Tint" names only UIKit's opaque `tintColor` input; this is the value of `--lf-text-selection-fill`. Solves the translucent `rgba(ink, a)` from `surface`, `text-selection-fill`, and `text-selection-ink`, and enforces channel-error and 8-ground contrast invariants at generation time. |
| `PaletteDefinition.textSelectionTint` (`LoopflowDesign/Tokens/BrandColors.swift`) | survives | Pure sRGB palette math inverting UIKit's measured `0.20` (light) / `0.35` (dark) selection highlight alpha to an opaque `ThemeRGB`. |
| `View.textSelectionTint()` (`LoopflowDesign/Controls/Controls.swift`) | survives | Single multiplatform modifier (`#if os(iOS)` applies `.tint(palette.definition.textSelectionTint.color)`; `#else` returns `self`). It reads `@Environment(\.palette)`, so the palette in scope must be the one that paints the ground under the text. Keeps `DesignRatchetTests` clean across `Loopflow` and `LoopflowiOS`. |
| `TextSelectionPainter` (`LoopflowMac/Design/NativeTextPalette.swift`) | survives | Desktop-only AppKit field-editor observer from #2339; untouched. |
| Per-representable `Editor.tintColor` / `WKWebView.tintColor` plumbing | collapsed | Collapsed into `View.textSelectionTint()` attached directly to `ChatComposerInputIOS(...)` and `MobileReviewPage`'s `Browser(...)` (both `UIViewRepresentable` views inherit UIKit `tintColor` from SwiftUI `.tint(...)`, as `MobileDeckView`'s `.tint(theme.palette.text)` already proves). |
| Machine theme tint on `MobileReviewPage` | deleted | The page ground is Loopflow Light/Dark, so `Browser` sets `.environment(\.palette, colorScheme == .dark ? .dark : .light)` outside `.textSelectionTint()`. No second modifier or parameter. |
| UIKit global `NotificationCenter` selection observer on iOS | deleted (rejected) | Rejected: SwiftUI `.tint(...)` propagation overwrites imperative `tintColor` on re-render and misses isolated previews/snapshots. |
| README / `DESIGN.md` "Desktop-only / Mobile uses its tint" prose | deleted | Replaced with the three-surface contract (Desktop, Review pages, Mobile). |

Migration-only pieces: none (no schema, wire DTO, or personal theme file format changes).

## Source of truth & affected surfaces

**Canonical source of truth:**
- Built-in theme files (`swift/LoopflowDesign/Themes/Catalogue/Loopflow Light`, `Loopflow Dark`, and generated catalogue files) define `loopflow-text-selection-fill` and `loopflow-text-selection-ink`.
- `scripts/theme_catalogue.py` is the sole generator of `rust/loopflow-definitions/src/builtins/page/theme.css` (checked in CI via `--check` and `test_theme_catalogue.py`).
- `PaletteDefinition` in `swift/LoopflowDesign/Tokens/BrandColors.swift` is the sole runtime color source for Desktop and Mobile.

**Affected consumers:**
1. **Review pages (`rust/loopflow-definitions/src/builtins/page/theme.css` & `base.css`):**
   - `PAGE_ROLES` adds `"text-selection-ink"`.
   - `_page_root(theme)` emits `--lf-text-selection-fill: <page_selection_fill(theme)>` and `--lf-text-selection-ink: <hex>`.
   - `base.css` adds `::selection { background: var(--lf-text-selection-fill); color: var(--lf-text-selection-ink); }` right after `html, body`.
   - Consumed automatically by browsers, Desktop `TaskHTMLView` (macOS WebKit honors `::selection`), and `.lf/theme.css` repository overrides (appended after `PAGE_DEFAULT_THEME_CSS` in `lf page build`).
2. **Loopflow Mobile (`swift/LoopflowDesign/`, `swift/Loopflow/Views/Chat/`, `swift/LoopflowiOS/`):**
   - `PaletteDefinition.textSelectionTint: ThemeRGB` (and internal `textSelectionHighlightAlpha: Double { isDark ? 0.35 : 0.20 }`) in `swift/LoopflowDesign/Tokens/BrandColors.swift`.
   - `View.textSelectionTint()` in `swift/LoopflowDesign/Controls/Controls.swift` (balanced `#if os(iOS) ... #else ... #endif`).
   - Applied at all 10 iOS/shared text-input and web-reading sites:
     1. `swift/LoopflowDesign/Controls/Controls.swift` — `InputField`'s `TextField` (also covers `PaletteShell`, `LandedDetail`)
     2. `swift/Loopflow/Views/Chat/ChatComposerInputIOS.swift` — `ChatComposerInputIOS(...)` in `ChatComposerControls`
     3. `swift/LoopflowiOS/MobileReviewPage.swift` — `Browser(...).textSelectionTint().environment(\.palette, <Loopflow Light or Dark by colorScheme>)`, the page's theme rather than the Machine theme
     4. `swift/LoopflowiOS/MobileNewTaskView.swift` — `TextEditor`
     5. `swift/LoopflowiOS/MachineConnectionView.swift` — `TextField("machine.tailnet.ts.net", ...)`
     6. `swift/LoopflowiOS/TerminalView.swift` — `TextField("Reply", ...)`
     7. `swift/Loopflow/Views/Chat/HarnessModelSwitcherView.swift` — `TextField("Filter models", ...)`
     8. `swift/Loopflow/Views/Chat/ChatPageCard.swift` — `TextField(control.label, ...)`
     9. `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift` — `TextField("Note for your next message", ...)`
     10. `swift/Loopflow/Views/Chat/ChatReadingControls.swift` — both `TextField`s (`Find in transcript`, `Find a Chat command`)
3. **Documentation (written in place):**
   - `DESIGN.md` (Text selection bullet): covers Desktop, Review pages, and Mobile.
   - `swift/LoopflowDesign/Themes/README.md`: documents Desktop, Loopflow Mobile (`textSelectionTint` + UIKit limits), and Review page tokens/overrides.
   - `docs/orchestration.md`: lists `--lf-text-selection-fill` and `--lf-text-selection-ink` beside `--lf-accent` / `--lf-highlight*` with a light/dark `.lf/theme.css` example.

**Absent / error states:**
- In `scripts/theme_catalogue.py`, if `page_selection_fill` misses `text-selection-fill` over `surface` by > 3/255 on any channel, or falls below 4.5:1 ink contrast or 1.2:1 step contrast on any of the 8 page grounds (`background`, `surface`, `surface-muted`, `surface-element`, `working-fill`, `warning-fill`, `failure-fill`, `success-fill`), generation raises `ValueError` immediately with no silent fallback.
- On Mobile, if a theme's `textSelectionFill` lies outside UIKit's reachable gamut at `0.20` (light) / `0.35` (dark) over `surface` (e.g. `Contrast Light` or other generated light themes), `textSelectionTint` clamps per channel to `[0, 1]` to produce the nearest reachable highlight.
- A repository whose `.lf/theme.css` repaints page grounds or `--lf-text-selection-fill` gets its own selection in browsers and Desktop; Mobile still shows the built-in Loopflow Light/Dark tint because iOS WebKit ignores `::selection`.
- `.searchable` navigation bars (`TaskListView`, `MobileRepositoryPicker`) inherit their `NavigationStack` tint (`text` on Work list, `accentInk` on Repository picker) rather than reaching into private `UISearchBar` internals.

## Boundaries & security

- **Performance / scale:** Zero runtime overhead on Desktop (`textSelectionTint()` compiles to `self` on macOS). On Mobile, `textSelectionTint` is O(1) three-channel arithmetic per palette read. Review page CSS adds two custom properties per appearance and one `::selection` rule (~160 bytes).
- **Multiplatform & ratchet boundaries:** `LoopflowDesign` keeps zero UIKit or app imports; `View.textSelectionTint()` uses a balanced `#if os(iOS) ... #else ... #endif` (passes `scripts/check_swift_multiplatform_boundaries.py`). Zero new `\bpalette\.` references are added in `Loopflow/` or `LoopflowiOS/` (`DesignRatchetTests` baselines stay exact).
- **Security & privacy:** No auth, secrets, credential forwarding, outbound data, server endpoints, or untrusted input handling change. `lf security-review` is not needed.

## What goes

- Outdated Desktop-only text-selection prose in `DESIGN.md` and the "Loopflow Mobile uses its tint" clause in `swift/LoopflowDesign/Themes/README.md` (replaced in place).
- **Exclusions (not in this Task):**
  - Injecting the active Desktop/Mobile custom theme's `--lf-*` variables into embedded Review pages (pages continue using Loopflow Light/Dark via `prefers-color-scheme`, and Mobile `WKWebView.tintColor` follows that same page theme). When pages later take the active theme, `Browser` passes that palette instead and nothing else moves.
  - Changing handwritten `#e5e5e2` in `Loopflow Light` or adding a `surface-muted` check to Desktop's theme validator.
  - Website CSS (`website/static/theme.css`).
  - Removing `.tint(theme.palette.accentInk)` on `MobileNewTaskView` or `MachineConnectionView` (kept for their toolbar/navigation buttons).

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed.
- **Hierarchy.** Unchanged. A text selection is a quiet fill step under readable glyphs; it never outranks headings, diff semantics, or a note highlight's accent underline.
- **Surfaces and themes.** No new visual primitives or raw hex literals. Reuses `InputField` and adds one palette-derived `ThemeRGB` (`PaletteDefinition.textSelectionTint`) plus one `View.textSelectionTint()` modifier in `LoopflowDesign`. Neutral across neutral themes and faithful to hue-tinted fills where a theme defines one.
- **Visual verification.** Render and directly inspect: (1) compiled Review page screenshots in light and dark mode with selections across prose, code, an added diff row, and a noted span; (2) iOS Simulator captures from `LoopflowiOSTests` of selected text in the Chat composer and a Review page across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Passes

### Pass 1 — Review pages (`theme_catalogue.py`, `theme.css`, `base.css`, tests, docs)
1. Add `page_selection_fill(theme)` and `"text-selection-ink"` in `PAGE_ROLES` to `scripts/theme_catalogue.py`; regenerate `rust/loopflow-definitions/src/builtins/page/theme.css`.
2. Add `::selection { background: var(--lf-text-selection-fill); color: var(--lf-text-selection-ink); }` to `rust/loopflow-definitions/src/builtins/page/base.css`.
3. Extend `python/tests/test_theme_catalogue.py` to assert channel accuracy (≤ 3/255 over `surface`), ≥ 4.5:1 ink contrast, and ≥ 1.2:1 step contrast across all 8 page grounds plus `.lf-hl`, and a failure case when a bad fill violates either bound.
4. Extend `rust/loopflow/tests/page_tests.rs` to assert a compiled page includes `::selection`, `--lf-text-selection-fill`, and `--lf-text-selection-ink`, and keeps `.lf/theme.css` override order.
5. Verify `docs/orchestration.md` matches the implemented CSS property names (drafted ahead of implementation).
6. Verify: `theme_catalogue.py --check`, `pytest python/tests/test_theme_catalogue.py`, `cargo test -p loopflow --test page_tests` (`LF_*` unset).

### Pass 2 — Loopflow Mobile (`LoopflowDesign`, iOS & Chat inputs, tests, docs, visual captures)
1. Add `PaletteDefinition.textSelectionTint` (using `isDark ? 0.35 : 0.20`) in `swift/LoopflowDesign/Tokens/BrandColors.swift` and `View.textSelectionTint()` in `swift/LoopflowDesign/Controls/Controls.swift`.
2. Apply `.textSelectionTint()` at all 10 call sites; `MobileReviewPage.Browser` also takes the page palette (Loopflow Light/Dark by `colorScheme`) so its tint is solved against the page ground (`InputField`, `ChatComposerInputIOS`, `MobileReviewPage.Browser`, `MobileNewTaskView`, `MachineConnectionView`, `TerminalView`, `HarnessModelSwitcherView`, `ChatPageCard`, `ChatTurnDiffCard`, `ChatReadingControls`).
3. Add unit tests in `swift/LoopflowTests/ThemeTests.swift` verifying `textSelectionTint` composites to `textSelectionFill` within 1/255 for Loopflow Light, Loopflow Dark, Terracotta, and a hue-tinted personal theme (`#DCE7F2` on `#FFFFFF`), and clamps cleanly for `Contrast Light`.
4. Add Simulator tests & captures in `swift/LoopflowiOSTests/MachineThemeTests.swift` verifying:
   - Rendered selection pixels in `ChatComposerInputIOS` (`Editor`) match the Machine theme's `textSelectionFill` and update on theme switch.
   - Rendered selection pixels in `MobileReviewPage` (`WKWebView`) match Loopflow Light's `textSelectionFill` in light appearance and Loopflow Dark's in dark, and stay the same when the Machine theme is Terracotta. This also measures the web view's dark-appearance alpha; if it is not `0.35`, the page tint needs its own alpha and the finding goes back to `plan.md` before more code.
   - Exported PNG captures of selected text in the Chat composer and a Review page across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.
5. Verify `DESIGN.md` and `swift/LoopflowDesign/Themes/README.md` match the implemented behavior and measured dark-appearance `WKWebView` alpha (drafted ahead of implementation).
6. Verify: `swift test --package-path swift --filter 'ThemeTests|DesignRatchetTests|DesignDisciplineTests'`, `scripts/check_swift_multiplatform_boundaries.py`, `scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests`, and inspect all rendered page and Simulator PNGs directly.

## Deferred findings

For `ship-review`. None blocks the outcome.

1. **Ten call sites, no single owner (separate outcome, about a day).** Seven raw `TextField`/`TextEditor` sites bypass `InputField`, the control `DESIGN.md` names for inputs, so a new field can ship without `.textSelectionTint()` and nothing fails. Folding them into `InputField` (it needs `axis: .vertical` and a bare style) gives the tint one owner. A `DesignDisciplineTests` source rule is the cheaper stopgap.
2. **Mobile caret and handles take the solved tint (challenged constraint, `questions.md` 3).** UIKit draws caret, handles, and highlight from one `tintColor`. Carets move from `text` (deck) or `accentInk` (New Work, Machine address) to `#7D7D6E` in Loopflow Light (4.17:1 on white) and `#A4A6A9` in Loopflow Dark (5.12:1). Desktop's caret is `keyboardFocus`. The alternative, `tint = text`, is what the deck already draws today: `(209, 208, 208)` light, `(118, 118, 118)` dark.
3. **Selected glyphs keep their own ink on Mobile (note).** Desktop and `::selection` repaint glyphs in `textSelectionInk`; UIKit and iOS WebKit do not. On a Loopflow Dark page, `text-tertiary` over the highlight is 3.42:1 and `text-secondary` 3.94:1 while selected. Inputs use `text` and are unaffected.
4. **Loopflow Light's `#e5e5e2` is quiet on Desktop code wells and diff lines (separate outcome, `questions.md` 2).** Pages and Mobile now step on every ground through a translucent paint; Desktop still paints the solid fill.
