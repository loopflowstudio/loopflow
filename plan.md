# Retire `commandBarBase`; the Composer becomes a real code well

Task 686629. Indivisible change, one PR, about 40 lines. Flow: `desktop`.

## What was found

`LoopflowPalette.commandBarBase` returns `codeWell` (`swift/LoopflowDesign/Tokens/BrandColors.swift:73`). Four references: `Composer.swift:17`, `ChatComposerView.swift:379`, `WorkPaletteTests.swift:89`, `DESIGN.md:103`.

The alias does more than duplicate a name. `DesignDisciplineTests.surfacesPublishTheirGround` rejects `.background(palette.codeWell…)` so every well publishes `@Environment(\.ground)`. The alias name is not in that rule, so both sites paint the 5% ink without publishing it:

- **`Composer`** paints the well behind the docked input. Since #2361 the Mobile Chat editor (`ChatComposerInputIOS`, `.textSelectionTint()`) derives its selection tint from the ground. Inside a focused `Composer` it reads the stage while sitting on well-over-stage, so the tint is computed for the wrong color.
- **Busy send mode picker** (`ChatComposerView.deliveryPicker`) paints a well inside the Composer's well. Nothing inside it reads the ground today.

A plain rename would fail the discipline test at `ChatComposerView.swift:379` and slip past it at `Composer.swift:17` (the rule's regex does not see through `focused ? … : .clear`). The fix is to route both through the `codeWell` modifier, which is what the rule asks for.

## What to build

1. **`Ground.swift`**: one new spelling for a well with no shape, and `CodeWell` takes an optional shape the way `SurfaceGround` already does.

   ```swift
   /// A well that fills its bounds and, like an unshaped ground, extends under the safe area.
   /// Unpainted, it leaves the ground as it was.
   func codeWell(edgeToEdge painted: Bool) -> some View {
       modifier(CodeWell<Rectangle>(shape: nil, painted: painted))
   }

   private struct CodeWell<S: Shape>: ViewModifier {
       let shape: S?
       var painted = true
       // ground published: painted ? well.over(ground) : ground
       // shape != nil → .background(well.color, in: shape)
       // shape == nil → .background(painted ? well.color : .clear)
   }
   ```

2. **`Composer.swift:17`** → `.codeWell(edgeToEdge: focused)`.
3. **`ChatComposerView.swift:379`** → `.codeWell(in: RoundedRectangle(cornerRadius: CornerRadius.control))`.
4. Delete `commandBarBase` from `BrandColors.swift`, from the tint list in `WorkPaletteTests.swift:89`, and from `DESIGN.md:103`. Add `.codeWell(edgeToEdge:)` to the ground paragraph at `DESIGN.md:69`.

## Constraints

- **One modifier, no `if focused`.** The Composer holds a focused text input. Branching the view tree on `focused` changes its identity and drops first responder and draft state. The Bool travels into the modifier; the `shape` branch is constant per call site.
- **Keep the safe-area bleed.** `Composer` uses the unshaped `.background(Color)`, which extends under the safe area; `.background(_:in:)` does not. `SurfaceGround` carries the same comment for the same reason. `.codeWell(in: Rectangle())` would clip the well above the home indicator on iPhone.
- **Pixels do not move.** Same paint, same shapes, same bleed. The only behavior change is the published ground.
- The ground a focused Composer publishes is the well over stage or over background. Both are already validated grounds (`mobileTextSelectionGrounds`: "stage code well", "background code well"), so no theme can newly fail.

## Demo

On an iPhone Simulator, open a Chat on a `Terracotta` Machine, type a line in the composer, select a word. The selection fill matches the theme's selection color exactly instead of the slightly darker mix it shows today. Desktop looks identical before and after.

## How to verify

- `rg commandBarBase swift DESIGN.md` → no matches.
- New headless test in `LoopflowTests` (next to the ground checks in `ThemeTests`): a probe view inside `Composer { }` on `.ground(\.stage)` reads `\.ground == codeWell.over(stage)`; inside `Composer(focused: false)` it reads `stage`. This is the test that fails if the Composer stops publishing.
- `DesignDisciplineTests` and `WorkPaletteTests` pass (the `swift` suite from `uv run python scripts/test.py`).
- `LoopflowiOSTests/MachineThemeTests` pass; extend `testComposerSelectionFollowsTheMachineTheme` or add a sibling that wraps the controls in `Composer` on `.ground(\.stage)` and runs `checkSelection(image, theme:)` without `bare: true`.

## Delete — do not maintain

- `LoopflowPalette.commandBarBase` and every mention. Nothing survives; `codeWell` is the single name.
- No deprecated shim, no typealias.

## Slices

1. `CodeWell` optional shape + `codeWell(edgeToEdge:)` + Composer + probe test (the only part with risk: identity and safe area).
2. Picker call site, alias deletion, test list, `DESIGN.md`.
3. Screenshots.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or resized. The composer keeps its `72–76 pt` resting footer.
- **Hierarchy.** Unchanged. The composer well still recedes behind the transcript; the send button stays the footer's one accent.
- **Surfaces and themes.** Reuses the `codeWell` modifier in `LoopflowDesign/Tokens/Ground.swift`; no new token or paint. One stage level per pane holds.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`; compare the Composer and Busy send mode picker against `main` in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` and expect no pixel change. One Simulator capture of a selected word in the Chat composer on `Terracotta`, with the home-indicator edge of the composer in frame.

## Placement

Wave `flow`, under LOO-1270, as filed.
