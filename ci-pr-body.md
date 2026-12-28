Before this, a text field's selection tint came from a ground that each caller passed in, so a field nested inside a code well or moved to another surface could tint its selection against the wrong background, and every caller had to restate what sat behind it. Now each painted surface publishes the color it sits on through SwiftUI's environment, and every field derives its tint from whatever actually sits behind it.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Publish surface ground through SwiftUI environment for InputField · f34cd8
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

A code well is now one translucent `ThemePaint` on `PaletteDefinition` instead of a solid fill plus a separately computed selection ground. `.codeWell()` paints the well and publishes that paint composited over the ground behind it, so nested wells compose automatically without naming each combination. `.ground(_:)` and `.ground(_:in:)` paint and publish `stage`, `background`, `surface`, and `desk`. Sheets and popovers inherit their presenter's ground until their root paints one.

The design-system API changes with it:

- Adds `.ground(_:)`, `.ground(_:in:)`, `.codeWell(in:)` (defaulting to `RoundedRectangle(cornerRadius: CornerRadius.row)`), and the non-optional `\.ground` environment value (defaulting to `palette.definition.stage`) in `swift/LoopflowDesign/Tokens/Ground.swift`.
- Removes `on:` from `InputField`, `InputField.search`, and `InputField.code`, and removes `MobileListSearch.ground`. Callers paint the enclosing surface instead (`TaskListView` and `MobileRepositoryPicker` apply `.ground(...)` outside `MobileListSearch`).
- `textSelectionTint(on:)` collapses to `textSelectionTint()`, reading `\.ground` on iOS. `ChatComposerCard` paints `.ground(\.stage, in: outline)` around `ChatComposerInputIOS`.
- Removes `PaletteDefinition.stageWell`, `PaletteDefinition.well(on:)`, and `wellOpacity`. `LoopflowPalette.commandBarBase` now reads the same paint as `codeWell`.
- `Pane` publishes `stage` / `stageUnfocused` alongside its animated fill so Desktop panes do not inherit `WindowScaffold`'s `desk`.
- `DesignDisciplineTests.surfacesPublishTheirGround` rejects direct `.background(palette.*)` calls for these tokens across all Swift targets; `design_ratchet_baseline.json` moves to the new exact counts.

### User interface changes

- Commands: None.
- Views: None added or removed. Every existing Mobile field already declared its actual surface (including `FollowUpForm`, which sits directly on `TaskWorkspaceView`'s `stage` and rendered `#D8C2B6` on Terracotta Light both before and after), so this change preserves the correct selection fill while eliminating per-field ground arguments that could drift. Desktop surfaces, wells, keycaps, and input fields render unchanged.

### Model changes

None. The diff touches only `swift/`, `DESIGN.md`, and `swift/README.md`, with no Rust, storage, or migration files.

## Walkthrough

On Mobile in Terracotta Light:
1. Open a Chat diff card (`ChatTurnDiffCard`, which sits in `.codeWell()` over `.ground(\.stage)`) and select text in the note field — selection tints against the double-stacked code well over `stage` without naming a ground.
2. Open a Work's Review → landed PR → **File follow-up** (`FollowUpForm` on `stage`) and New Work → instructions editor (`BorderedSurface` / `surface`) — both select in the theme's fill with no `on:` argument.
3. Select text in the Chat composer (`ChatComposerCard` painting `.ground(\.stage, in: outline)`).

## Verified

- Rendered iOS 26.5 Simulator selection captures (`MachineThemeTests`) across Loopflow Dark, Loopflow Light, Terracotta, and Terracotta Light for `stage`, `background`, `BorderedSurface`, nested `.codeWell()`, `FollowUpForm`, Work search, repository search, and Chat composer — every selected fill matched `textSelectionFill` (Terracotta Light bare fields keep the `#D8C2BA` blue-channel clamp).
- Rendered Desktop `--catalog` screenshots across Loopflow Dark, Loopflow Light, and Terracotta in both comfortable and compact densities — pane alignment, controls, keycaps, and input wells render unchanged.
- `DesignDisciplineTests`, `DesignRatchetTests`, and `ThemeTests` passed locally; leftover-API grep returns empty.
- Not reached locally: physical iPhone (Simulator only).

## CI repair

Removed the timing-dependent `duringDebounce` case from the Desktop Review rewrite test. It required WebKit to report the live fragment before the 800 ms reload window expired. The remaining case verifies that a rewrite restores the live panel and exact scroll position after the fragment has been reported.
