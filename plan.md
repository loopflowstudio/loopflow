# Surfaces publish their ground; InputField reads it

Task f34cd8 · flow: `mobile` · indivisible change, one PR.

## Problem

A surface paints its ground (`.background(theme.palette.background)`) and every
text input on it restates that ground (`on: \.background`). Nothing connects the
two. Mobile's selection tint is solved from the declared ground, so a wrong or
omitted `on:` tints 3–11 RGB off and nothing notices. A shared view cannot
declare at all: it does not know which host it is in. `stageWell` exists only so
one diff-note field can spell "a code well on the stage" as a key path.

## What to build

Painting a ground and telling descendants about it become one act.

- `.ground(\.background)` paints the token and publishes it.
- `.codeWell(in: shape)` paints the 5% ink well and publishes `well(on:)` of
  whatever ground it sits on.
- `InputField` reads the published ground. `on:` is gone from `InputField`,
  `.search`, `.code`, and `.textSelectionTint`.

A field in a shared view is then right in every host, and nesting composes
without names: diff note = well field, in a code well, on the stage.

## Data structures

```swift
// LoopflowDesign/Tokens/Ground.swift (new)
public extension EnvironmentValues {
    /// The opaque color painted behind this view. nil: nothing published; readers assume the stage.
    @Entry var ground: ThemeRGB? = nil
}
```

Resolved `ThemeRGB`, not a key path: a key path cannot say "well on X", which is
why `stageWell` had to exist. Publishers read `\.palette`, so a theme switch
republishes. Considered and passed over: an indirect `Ground` enum
(`.token(KeyPath)` / `.well(on:)`) — a second type for the same fact.

## Key functions

```swift
public extension View {
    func ground(_ token: KeyPath<PaletteDefinition, ThemeRGB>) -> some View                 // == .background(color)
    func ground<S: Shape>(_ token: KeyPath<PaletteDefinition, ThemeRGB>, in shape: S) -> some View
    func codeWell<S: Shape>(in shape: S) -> some View       // paints palette.codeWell, publishes well(on: ground)
    func textSelectionTint() -> some View                   // was textSelectionTint(on:)
}
extension PaletteDefinition {
    func ground(_ published: ThemeRGB?) -> ThemeRGB { published ?? stage }
}
```

- `ground(_:)` must paint exactly what `.background(Color)` paints today,
  including the default safe-area bleed, so conversion moves no pixels.
- `TextSelectionTint` loses `ground` and `style`: it reads `\.ground` and tints.
  `InputWell` becomes `.codeWell(in:)` plus border and sizing, so a `.well`
  field accounts for its own fill by the same rule as every other well.
- `BorderedSurface` and `SheetSurface` publish (`surface`, `background`);
  `PaletteShell`, `WindowScaffold`, `WindowHeader`, `ModeStrip`,
  `CheckpointCard`, `InlineCallout` convert in place.
- `MobileListSearch` keeps `ground:` (its inset bar is painted outside the
  list's ground, so it has nothing to inherit) and paints the bar with
  `.ground(ground)`.
- `ChatComposerInputIOS` stays the one external tint caller, now
  `.textSelectionTint()`; the composer outline (`ChatComposerView.swift:303`)
  becomes `.ground(\.stage, in: outline)`.
- Sheets, popovers and overlays inherit the presenter's environment, so each
  presented surface must paint with `.ground` (`MobileSheetContainerView`,
  the floating `surface` panels in `ChatReadingControls` and
  `HarnessModelSwitcherView`). The lint below is what guarantees it.

## Call sites

- `.background(palette.{stage,background,surface,desk})` → `.ground(\.token)`:
  45 production sites (8 in `LoopflowMac`), 8 in tests. Mechanical.
- `.background(palette.codeWell, in:)` → `.codeWell(in:)`: `ChatTurnDiffCard:59`
  (the one hosting an input), `ProofOfWorkStrip:65`, `ChatTimelineRowViews:433`.
  `Keycap`, the toggle track and `MarkdownBlocks` fills are marks, not containers; leave them.
- Drop `on:` at 14 sites (Settings sidebar, `WorkMemoryView` ×2, catalog ×3,
  `ChatReadingControls` ×2, `ChatTurnDiffCard`, `MobileNewTaskView`,
  `MachineConnectionView`, `TerminalView`, `MobileListSearch`, composer).

Desktop never tints (`#if os(iOS)`), so its conversion changes no behavior; it is
included so there is one spelling and one lint.

## Constraints

- No pixel moves on any existing capture except where a tint was wrong.
- `DesignDisciplineTests`: reject `\.background\((theme\.)?palette\.(stage|background|surface|desk)\b`
  everywhere outside `LoopflowDesign/Tokens/Ground.swift`; the composer pin becomes `.textSelectionTint()`.
- `mobileTextSelectionGrounds` becomes the closure of what is now reachable:
  `[background, surface]` and the well of each. This adds `well(on: surface)` in
  dark themes to `readabilityErrors`; run it over all 24 built-ins before relying on it.
- `.ground` is opaque tokens only. Translucent fills (`requestTint`,
  `selectionFill`) do not publish; no input sits on one today.

## Delete — do not maintain

- `InputField.init(on:)`, `.search(on:)`, `.code(on:)`, the stored `ground`
  key path, and the `\.stage` default.
- `PaletteDefinition.stageWell` (callers use `well(on: stage)`).
- `TextSelectionTint.style` and its `style == .well ? well(on:) : base` branch.
- `DESIGN.md` lines 94, 190–201 and `swift/README.md` text describing `on:`;
  replace with the ground rule.
- Must survive: `InputField.Style`, `Lines`, `well(on:)`, `textSelectionTint(on: ThemeRGB)`
  on `PaletteDefinition`, and the composer's single external tint call.

## Demo

Mobile, Terracotta Light: open a Work's Review, pick a landed PR, tap
"File follow-up", type, select all. The highlight is the theme's selection fill.
Then New Work → instructions editor, and Chat → expand a diff → note field: same
fill on `surface`, and inside a code well, with no ground named at any of the three.

## Verify

```bash
cd swift && xcodebuild test -scheme LoopflowiOS -only-testing:LoopflowiOSTests/MachineThemeTests   # confirm scheme/destination from scripts/test.py --list
swift test --filter 'DesignDisciplineTests|ThemeTests'
grep -rnE 'stageWell|InputField[^\n]*\bon: \\' swift --include='*.swift'    # expect no output
```

`testInputFieldSelectionFollowsItsGround` rewrites to host the field in
`.ground(token)` with no `on:` and adds two nested rows: field inside
`BorderedSurface`, and field inside `.codeWell` on the stage. Expected: every
captured selection equals `textSelectionFill` (Terracotta Light bare fields keep
the pinned `#D8C2BA` clip). New row: `FollowUpForm` hosted as Mobile hosts it.

## Slices (riskiest first)

1. **Measure LandedDetail.** Before any change, capture `LandedDetail`'s
   follow-up field on Terracotta Light in the real Mobile host and record the
   selection pixel. See open question 1.
2. `Ground.swift`, `InputWell` on `.codeWell`, `TextSelectionTint` reading the
   environment; `on:` still accepted. Nested pixel rows pass.
3. Convert design-system containers and every Mobile/shared paint site; remove `on:` and `stageWell`.
4. Convert `LoopflowMac`, add the lint, widen `mobileTextSelectionGrounds`, rewrite docs.
5. Simulator captures (Dark, Light, Terracotta) of Work search, repository
   picker, terminal reply, New Work, diff note, follow-up form; diff against the #2349 captures.

## Visual Intent

- **Chrome budget.** None added, folded, or removed. No header, pane, or composer metric changes.
- **Hierarchy.** Unchanged. The only visible difference is selection fill where a ground was misdeclared.
- **Surfaces and themes.** Reuses `InputField`, `BorderedSurface`, `SheetSurface`;
  adds `.ground` and `.codeWell` to `LoopflowDesign` as the way a surface is painted. All 24 themes via `readabilityErrors`.
- **Visual verification.** Simulator captures in slice 5, each PNG inspected; `screenshots --catalog` for the Desktop catalog fields that lost `on: \.desk`.

## Observations

- At HEAD the Mobile companion panel paints `stage` (`TaskWorkspaceView.swift:142`,
  unchanged since #2185) and `FollowUpForm`'s field defaults to `\.stage`. Read
  from source, those agree. The ship-review finding that seeded this Task says
  `LandedDetail` sits on Mobile's `background` and misses by ~10 RGB in 11 of 12
  light themes. Not reproduced by reading; not yet measured.
- Environment reaches `safeAreaInset` content only from modifiers applied inside it.

## Placement

Wave `flow`, under LOO-1270 (already placed).
