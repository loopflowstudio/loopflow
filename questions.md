# Open questions — f34cd8

1. **Resolved — the Mobile follow-up was already correct.** On iOS 26.5 the
   actual FollowUpForm on the same stage as TaskWorkspaceView selected
   #D8C2B6 in Terracotta Light both before and after the change. See
   .lf/scratch/before and .lf/scratch/after. The form is module-internal for
   @testable hosting. The only baseline production edit was its visibility.

2. **Resolved — `\.ground` is never optional.** The environment value is
   computed: `paintedGround ?? palette.definition.stage`. Readers and
   `.codeWell` see a `ThemeRGB`; `PaletteDefinition.ground(_:)` is not added.
   Switching Loopflow Dark to Terracotta changed the UIKit tint to #A07C71
   immediately. The old selection was still visible until the next display
   update, when the fill reached #5D3F36. The test waits for UIUpdateLink
   afterUpdateComplete before capturing the active selection.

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

8. **Theme scope.** The Desktop appearance modifier must put the background
   inside its palette injection. Each ThemeCard supplies its preview palette
   to the ground so cards keep their own theme.

9. **Terracotta Light composer.** The selected pixels are #D8C2BA, just as on
   the bare stage, so the same clipping expectation applies here.

10. **Compression.** Use the existing ThemePaint for the well's display color
    and its composite over the parent ground. This replaces the internal
    well(on:) math while preserving the same 5% ink. Default .codeWell() to
    the shared row shape used by all three content containers. Input controls
    and keycaps still supply their own shape.

    Compression checks: 5 focused Swift tests and 4 Simulator tests passed.
    Compared 25 selected-field captures in .lf/scratch/compressed to verified.
    17 identical PNGs. The diff note now uses the production rounded row in
    the test (64–80 changed corner pixels). Other differences were field
    position during keyboard presentation and a partially clipped editor
    selection handle. The selected fills passed in every capture.

11. **CI repair.** Remove the timed during-debounce case in
    WorkReviewTests. It requires two WebKit round trips to complete before
    an 800 ms production debounce expires. Keep the live fragment and
    scroll restoration scenario with the fragment observed before rewriting.
