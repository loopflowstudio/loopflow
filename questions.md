# Open questions — f34cd8

1. **Is `LandedDetail` actually wrong on Mobile today?** Source inspection shows
   `TaskWorkspaceView.swift:142` paints `.stage` around `companion`,
   `MobileReviewView` and `LandedDetail` paint no intermediate background, and
   `FollowUpForm`'s `InputField` defaults to `\.stage`. Pass 1 captures a real
   Mobile Simulator screenshot of `FollowUpForm` on Terracotta Light before any
   edit to verify. If the pixel is already right, the PR states "correct by
   construction" and does not claim a `LandedDetail` bug fix.

2. **Resolved — `\.ground` is never optional.** The environment value is
   computed: `paintedGround ?? palette.definition.stage`. Readers and
   `.codeWell` see a `ThemeRGB`; `PaletteDefinition.ground(_:)` is not added.
   Assumed SwiftUI re-reads a computed environment value when `\.palette`
   changes; Pass 3's unpublished-field theme-switch capture checks it. If it
   fails, fall back to the optional plus one private unwrap in `Ground.swift`.

3. **Convert `LoopflowMac` and `Pane` too.** Assumed yes: Desktop never tints
   (`#if os(iOS)`), but converting the 8 `LoopflowMac` sites and publishing
   ground in `Pane` gives one spelling, keeps `\.ground` honest inside Desktop
   panes (instead of inheriting `WindowScaffold`'s `desk`), and enables a single
   `DesignDisciplineTests` lint across all targets.

4. **Resolved — do NOT widen `mobileTextSelectionGrounds` to `well(on: surface)`
   in dark themes.** Probed all 24 built-ins: 5 dark themes (`Contrast` 1.179,
   `Fjord` 1.204, `Moss` 1.158, `Signal` 1.204, `Tannin` 1.159) fall below
   `1.25:1` on `well(on: surface)`, `scripts/theme_catalogue.py` checks
   `[bg, surface, stage_well, well(bg)]`, and no Mobile `.well` field sits on
   `surface`. Replacing `stageWell` with `well(on: stage)` keeps exact parity.

5. **Method name `.codeWell(in:)`.** Assumed: matches the existing
   `palette.codeWell` token name; reversible before merge.

6. **`MobileListSearch.ground` deleted.** Assumed: the bar reads `\.ground` and
   each screen's `.ground(...)` moves outside the modifier. Reversible; costs a
   reorder in `TaskListView` and `MobileRepositoryPicker`.

7. **`Keycap` paints through `.codeWell(in:)`.** Assumed: one lint rule for
   every code well background beats a container-versus-mark exception.
