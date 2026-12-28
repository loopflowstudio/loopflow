# Publish surface ground through SwiftUI environment for InputField

Task `f34cd8` · flow: `mobile` · single PR.

## Outcome & demo

Painting an opaque surface token (`stage`, `background`, `surface`, `desk`) or a
container code well publishes the resolved `ThemeRGB` ground into SwiftUI's
environment, and `InputField` (plus the single Mobile Chat composer tint) reads
that ground directly instead of re-declaring `on:`. Every field—including shared
views hosted across surfaces and fields nested inside code wells—gets the
selection tint for the exact surface behind it, and a lint test blocks new
un-published surface `.background(palette.*)` calls.

Source tracing at HEAD finds every Mobile field already declaring the right
ground (`FollowUpForm` sits directly on `TaskWorkspaceView`'s `stage`), so the
expected visible change is none. What ships is that a wrong ground can no
longer be written: no call site names one.

**Demo (interactive):** On Mobile in Terracotta Light, open a Work's Review →
pick a landed PR → tap **File follow-up** → type and select all; then New Work →
instructions editor (`BorderedSurface` / `surface`); then Chat → expand a diff →
note field (`.codeWell` on `stage`). All three highlight in the theme's
selection fill with no `on:` argument at any call site, and no search bar
takes a `ground:` argument.

**Headless acceptance check:**
```bash
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests
LOOPFLOW_TEST_LF=$(which lf) swift test --package-path swift --filter 'DesignDisciplineTests|DesignRatchetTests|ThemeTests'
! rg -n 'stageWell|InputField[^\n]*\bon:\s*\\|textSelectionTint\(on:|MobileListSearch\([^\n]*ground:' swift/
```
`MachineThemeTests.testInputFieldSelectionFollowsItsGround` hosts fields inside
`.ground(\.token)`, `BorderedSurface`, and `.codeWell` on `.ground(\.stage)`
with no `on:`, plus a Mobile-hosted `FollowUpForm` row, and asserts every
captured selection matches `textSelectionFill` (Terracotta Light bare fields
keep the pinned `#D8C2BA` channel clip).

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `EnvironmentValues.ground` (`ThemeRGB`, never optional) | **survives** (new) | Single environment carrier for the opaque color painted behind a subtree. A computed value: `paintedGround ?? palette.definition.stage`, where `paintedGround` is a file-private `@Entry var paintedGround: ThemeRGB?` that only `Ground.swift` writes. Readers never see "unpublished". Resolved `ThemeRGB` (not a key path or enum) composes arbitrarily nested `.codeWell` layers without naming each combination. |
| `View.ground(_:)` and `View.ground(_:in:)` | **survives** (new) | Paints `palette.definition[keyPath: token]` (matching `.background(color)` safe-area bleed and `.background(color, in: shape)` fill) and publishes the resolved `ThemeRGB` in one call. |
| `View.codeWell(in:)` | **survives** (new) | Paints `palette.codeWell` in `shape` and publishes `well(on: ground)`. The only way to paint a code well as a background; `Keycap` converts too, so the lint needs no container-versus-mark judgment. |
| `PaletteDefinition.ground(_:)` | **passed over** | Existed only to unwrap the optional. The fallback lives once, in the `\.ground` getter. |
| `InputField.init(on:)`, `.search(on:)`, `.code(on:)`, stored `ground` key path | **deleted** | Replaced by `\.ground` read in `TextSelectionTint`. |
| `PaletteDefinition.stageWell` | **deleted** | Existed only to spell `well(on: stage)` as a key path for `ChatTurnDiffCard`. |
| `TextSelectionTint.ground` and `.style` (and `style == .well` branch) | **deleted** | `InputWell` applies `.codeWell(in: shape)` around the field, so `TextSelectionTint` always reads `\.ground` directly. |
| `View.textSelectionTint(on:)` | **collapsed** → `View.textSelectionTint()` | Reads `\.ground`; `ChatComposerCard` paints `.ground(\.stage, in: outline)` around `ChatComposerInputIOS`. |
| `InputWell` | **survives** | Owns padding, `HitTarget.control` sizing, focus border, and hit shape; delegates its fill and ground publication to `.codeWell(in: shape)`. |
| `MobileListSearch.ground` | **deleted** | It was `on:` under another name: the caller restating what the screen paints. The bar reads `@Environment(\.ground)` and paints `.background(ground.color)` (list rows scroll under a safe-area inset, so it stays opaque). `TaskListView` and `MobileRepositoryPicker` apply their `.ground(...)` after `.modifier(MobileListSearch(...))` so the inset sits inside it. |
| `BorderedSurface`, `SheetSurface`, `Pane` | **survives** | Existing surface containers; convert to `.ground` (`BorderedSurface`, `SheetSurface`) or publish `isFocused ? stage : stageUnfocused` (`Pane`, preventing `WindowScaffold`'s `desk` from leaking into Desktop panes). |
| `InputField.Style`, `InputField.Lines`, `PaletteDefinition.well(on:)`, `PaletteDefinition.textSelectionTint(on:)` | **survives** | Distinct layout/behavior and color-math primitives. |
| `Ground` enum (`.token(KeyPath)` / `.well(on:)`) | **passed over** | Second type for the same fact as `ThemeRGB`; cannot simplify composition. |

## Source of truth & affected surfaces

- **Canonical source of truth:** `swift/LoopflowDesign/Tokens/Ground.swift`
  defines the file-private `@Entry var paintedGround: ThemeRGB?`, the public
  computed `EnvironmentValues.ground: ThemeRGB` (`paintedGround ??
  palette.definition.stage`; its setter writes `paintedGround`),
  `View.ground(_:)`, `View.ground(_:in:)`, and `View.codeWell(in:)`. Every
  publisher reads `@Environment(\.palette)` (and `@Environment(\.ground)` for
  `.codeWell`), so live theme switches recompute and republish automatically.
- **Consumers:**
  - `TextSelectionTint` (`swift/LoopflowDesign/Controls/Controls.swift`): reads
    `\.palette` and `\.ground`, and on `#if os(iOS)` applies
    `.tint(colors.textSelectionTint(on: ground).color)`.
  - `MobileListSearch` (`swift/LoopflowiOS/MobileListHeading.swift`): reads
    `\.ground` to paint its opaque bar.
  - `InputField` (all modes: `.one`, `.growing`, `.editor`, `.search`, `.code`;
    `.bare` and `.well` via `InputWell` → `.codeWell(in:)`).
  - `ChatComposerInputIOS` (`swift/Loopflow/Views/Chat/ChatComposerInputIOS.swift`):
    the single external `.textSelectionTint()` caller, inheriting `\.stage` from
    `ChatComposerCard`'s `.ground(\.stage, in: outline)`.
- **Publishers (47 production/catalog sites + `Pane` + 4 container code wells):**
  - `LoopflowDesign` (9 + `Pane`): `BorderedSurface`, `SheetSurface`,
    `WindowHeader`, `WindowScaffold`, `ModeStrip`, `GhostHintMac`,
    `PaletteShell`, `CheckpointCard`, `InlineCallout`, plus `Pane` publishing
    `isFocused ? stage : stageUnfocused` alongside its animated fill.
  - `Loopflow` (10): `HarnessModelSwitcherView` (×2), `ChatReadingControls`
    (×2), `ChatSelectionCiteMac`, `SessionChatView` (×2), `ChatComposerInputMac`,
    `ChatComposerView` (×2).
  - `LoopflowiOS` (19): `TerminalView` (×2), `MobileReadyView` (×2),
    `MobileRepositoryPicker`, `MachineConnectionView` (×2),
    `MobileSheetContainerView`, `MobileNewTaskView` (×2), `MobileDeckView`,
    `TaskListView`, `TaskWorkspaceView` (×5), `TaskFilesTreeView`,
    `MobileListHeading`.
  - `LoopflowMac` (8): `LoopflowApp` (×2), `ThemeChooser`, `WorkMemoryView`,
    `SettingsWindow`, `WorkTopBarView` (×2), `WorkSidebarView`.
  - `DesignCatalogView` (1): root `.ground(\.desk)`.
  - Code well backgrounds (5): `InputWell` (`Controls.swift:402`),
    `ChatTurnDiffCard:59`, `ChatTimelineRowViews:433`, `ProofOfWorkStrip:65`,
    `Keycap` (`Controls.swift:18`). Only the first two hold a field today; the
    rest convert so one lint rule covers every `.background(palette.codeWell`.
  - `Pane` is Desktop-only and nothing on Desktop reads `\.ground`. It still
    publishes, because `WindowScaffold` now publishes `desk` and the value
    would otherwise be wrong inside every pane.
  - Presented surfaces (sheets/popovers/overlays) inherit the presenter's
    environment in SwiftUI; each paints its own surface with `.ground(...)`,
    enforced by `DesignDisciplineTests`.
- **Absent / error states:**
  - No ancestor painted with `.ground`: `\.ground` reads
    `palette.definition.stage`, matching the previous `on: \.stage` default,
    and follows a live theme switch because the getter reads `\.palette`.
  - Live theme switch while a selection is active: `SurfaceGround`,
    `CodeWellModifier`, and `TextSelectionTint` all observe `\.palette`, so the
    resolved `ThemeRGB` and UIKit tint update in the same SwiftUI render pass
    (verified by `testComposerSelectionFollowsTheMachineTheme`).
  - Channel clipping on high-chroma light themes (e.g. Terracotta Light bare
    fields): unchanged (`textSelectionTint(on:)` clamps channels to `0...1`).
- **Sibling platforms & contrast checks:**
  - Desktop (`#if !os(iOS)`): `TextSelectionTint` is a no-op (AppKit uses
    `TextSelectionPainter`). Converting `LoopflowMac` and `Pane` keeps one
    surface spelling and one discipline lint across Desktop and Mobile.
  - `mobileTextSelectionGrounds` in `BrandColors.swift` replaces `stageWell`
    with `well(on: stage)` and does **not** add `well(on: surface)` for dark
    themes. Probe across all 24 built-ins showed 5 dark themes (`Contrast`
    1.179, `Fjord` 1.204, `Moss` 1.158, `Signal` 1.204, `Tannin` 1.159) fall
    below `1.25:1` on `well(on: surface)`, `scripts/theme_catalogue.py` uses
    `[bg, surface, stage_well, well(bg)]`, and no Mobile `.well` field sits on
    `surface` (`MobileNewTaskView`, `ChatFindBar`, and `ChatCommandList` are
    `.bare`).

## Boundaries & security

- **Rendering & safe area:** Zero `.background(palette.*)` sites pass
  `ignoresSafeAreaEdges:` today. `SurfaceGround` calls `.background(rgb.color)`
  (preserving SwiftUI's default `.all` safe-area bleed) and
  `.background(rgb.color, in: shape)` (default `FillStyle()`), so conversion
  moves zero pixels.
- **Ratchet & discipline tests:** Converting `.background((theme.)?palette.*)`
  to `.ground(\.*)` lowers `paletteReference` counts in `Loopflow`,
  `LoopflowMac`, and `LoopflowiOS`; `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`
  must be updated to the new exact counts in the same PR.
- **Project files:** `Package.swift`, `project.yml`, and `ios.yml` all pick up
  `LoopflowDesign/` by folder glob; adding `LoopflowDesign/Tokens/Ground.swift`
  requires no target-list edits (`xcodegen` regenerates the Xcode projects
  automatically in `scripts/test_ios.py` and `scripts/loopflow-dev.py`).
- **Security & privacy:** Pure SwiftUI styling/environment refactor; no auth,
  secrets, outbound data, storage, or untrusted input changes. `lf security-review`
  not required.

## What goes

- **Deleted APIs:** `InputField.init(on:)`, `InputField.search(on:)`,
  `InputField.code(on:)`, `InputField.ground`, `MobileListSearch.ground`,
  `PaletteDefinition.stageWell`,
  `TextSelectionTint.ground`, `TextSelectionTint.style`, and
  `View.textSelectionTint(on:)`.
- **Deleted/rewritten docs:** `on:` and `stageWell` guidance in `DESIGN.md`
  (lines 94, 190–201) and `swift/README.md` (line 64 if mentioning `on:`),
  replaced with the `.ground` / `.codeWell` rule.
- **Deleted call-site arguments:** All 14 production/catalog `on:` arguments
  (`SettingsWindow`, `WorkMemoryView` ×2, `DesignCatalogView` ×3,
  `ChatReadingControls` ×2, `ChatTurnDiffCard`, `MobileNewTaskView`,
  `MachineConnectionView`, `TerminalView`, `MobileListHeading`,
  `ChatComposerInputIOS`) plus `MachineThemeTests`.
- **Exclusions (do not convert):**
  - Translucent fills (`requestTint`, `selectionFill`, `hoverFill`,
    `commandBarBase`) and conditional row/card highlights (`RepositoryCard`,
    `Chip`, `RowChrome`, `ChatComposerView:74`, `ChatComposerInputMac:171`,
    `ChatReadingControls:160`).
  - `codeWell` marks that are not a `.background(palette.codeWell`
    (`SettingRow` toggle track, `DiffSurface` hunk row, `MarkdownBlocks`
    inline/fenced code).
  - `surfaceMuted` / `surfaceElement` banners, bars, and highlighted lines
    (audited: zero `InputField` descendants sit on them).

## Docs

Updated in place before implementation:

- `DESIGN.md` — documents `.ground(_:)`, `.ground(_:in:)`, `.codeWell(in:)`, `@Environment(\.ground)`, `DesignDisciplineTests.surfacesPublishTheirGround`, `Pane`/`BorderedSurface`/`SheetSurface` ground publication, and `InputField` / `.textSelectionTint()` / `MobileListSearch` without `on:` or `ground:`.
- `swift/README.md` — adds the surface `.ground` / `.codeWell(in:)` rule beside `InputField`.

No changes needed in `swift/LoopflowDesign/Themes/README.md` (its Mobile selection contrast row still matches `mobileTextSelectionGrounds`).

## Passes

1. **Measure `LandedDetail` at HEAD & add `Ground.swift` + pixel tests.**
   - Before editing production views, run a Simulator pixel capture of
     `FollowUpForm` hosted as Mobile hosts `MobileReviewView` (`.stage` in
     Terracotta Light) to settle whether `LandedDetail` actually mistints at
     HEAD (source inspection says `TaskWorkspaceView:142` paints `.stage` and
     `FollowUpForm` defaults to `\.stage`; the capture gives ground truth so the
     PR claims only observed fixes).
   - Add `swift/LoopflowDesign/Tokens/Ground.swift` with the non-optional
     computed `\.ground`.
   - Switch `InputWell` to `.codeWell(in: shape)` and `TextSelectionTint` to
     read `\.ground`, removing `on:` from `InputField` / `.search` / `.code` /
     `.textSelectionTint` and removing `PaletteDefinition.stageWell` (replacing
     its uses in `BrandColors.swift` and `ThemeTests.swift` with `well(on: stage)`).
2. **Convert all surface paint sites, drop `on:`, and enforce discipline.**
   - Convert all 9 `LoopflowDesign` containers (plus publish ground in `Pane`),
     all 10 `Loopflow` sites, all 19 `LoopflowiOS` sites, all 8 `LoopflowMac`
     sites, `DesignCatalogView`, and the 3 remaining container `.codeWell(in:)`
     sites (`ChatTurnDiffCard`, `ChatTimelineRowViews`, `ProofOfWorkStrip`).
   - Drop all 14 `on:` call-site arguments. Delete `MobileListSearch.ground`:
     the bar paints `@Environment(\.ground)`, and `TaskListView` and
     `MobileRepositoryPicker` move their `.ground(...)` after the modifier.
   - Convert `Keycap` to `.codeWell(in: shape)`.
   - Add `surfacesPublishTheirGround` in `DesignDisciplineTests.swift` rejecting
     `\.background\s*\(\s*(?:theme\.)?palette\.(?:stage|background|surface|desk)\b`
     and `\.background\s*\(\s*(?:theme\.)?palette\.codeWell\b` outside
     `LoopflowDesign/Tokens/Ground.swift`, and update the composer pin to
     `.textSelectionTint()`.
   - Update `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json` to the
     new lower `paletteReference` counts.
   - Update `DESIGN.md` and `swift/LoopflowDesign/Themes/README.md` if needed.
3. **Verify tests & inspect rendered captures.**
   - Rewrite `MachineThemeTests.testInputFieldSelectionFollowsItsGround` to host
     fields via `.ground(\.token)`, `BorderedSurface`, and `.codeWell(in:)` on
     `.ground(\.stage)` with no `on:`, plus a Mobile-hosted `FollowUpForm` row,
     a bare field with no `.ground` ancestor that survives a live theme switch
     (proves the computed `\.ground` tracks `\.palette`), and a
     `MobileListSearch` under `.ground(\.background)` in Terracotta Light whose
     bar pixel equals `background`;
     update test `.background(theme.palette.*)` hosts in `MachineThemeTests`
     (`testDiffNoteSelectionIncludesTheCodeWell`, `testComposerSelectionFollowsTheMachineTheme`).
   - Run `uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests`,
     `LOOPFLOW_TEST_LF=$(which lf) swift test --package-path swift --filter 'DesignDisciplineTests|DesignRatchetTests|ThemeTests'`,
     and Desktop catalog screenshots (`uv run python scripts/loopflow-dev.py screenshots --catalog`).
   - Inspect Mobile Simulator PNGs across Dark, Light, Terracotta, and
     Terracotta Light (Work search, diff note, composer, nested wells,
     `FollowUpForm`) plus Desktop catalog PNGs for visual parity.

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. No `WindowHeader`,
  `PaneHeader`, or `Composer` metric changes.
- **Hierarchy.** Unchanged. Every existing view keeps identical layout,
  typography, and background geometry; the only visible change is accurate
  selection fill anywhere a ground was previously misdeclared.
- **Surfaces and themes.** Reuses `InputField`, `BorderedSurface`,
  `SheetSurface`, and `Pane`; adds `.ground(_:)`, `.ground(_:in:)`, and
  `.codeWell(in:)` to `LoopflowDesign/Tokens/Ground.swift` as the single way
  opaque surfaces and container wells paint and publish their ground. All 24
  built-in themes stay verified through `PaletteDefinition.readabilityErrors`
  and `ThemeTests`.
- **Visual verification.** Inspect rendered Simulator captures across
  `Loopflow Dark`, `Loopflow Light`, `Terracotta`, and `Terracotta Light`
  (fields on `stage`, `background`, `BorderedSurface`, `.codeWell`, composer,
  Work search, and `FollowUpForm`) and Desktop `--catalog` screenshots for the
  catalog fields that dropped `on: \.desk` before publishing.

## Deferred findings

For `ship-review`; none blocks the outcome.

- **`listRowBackground(palette.*)` paints without publishing.** 23 Mobile sites;
  `MobileRepositoryPicker:27` paints `surface` rows inside a `background` list.
  No row holds a field today. A field added to such a row would read the list's
  ground. Note only; a row publisher is new behavior.
- **`surfaceMuted` / `surfaceElement` backgrounds (7 sites) do not publish.**
  Audited to hold no field. Same shape as above.
- **Presented surfaces inherit the presenter's ground until they paint.** A
  sheet opened from inside a code well starts with the well's ground. Every
  sheet root paints today (`MobileSheetContainerView`, `SheetSurface`).
- **`Pane` publishes for no reader.** Challenge: drop it and accept a wrong
  Desktop value. Kept because a wrong value is a trap for the first Desktop
  reader and the cost is one line.
- **Two code wells publish for no field** (`ChatTimelineRowViews:433`,
  `ProofOfWorkStrip:65`). Kept so the lint is one rule with no judgment.
- **The brief names a `LandedDetail` fix.** Source says the field is already on
  the right ground; Pass 1's capture settles the PR wording.
