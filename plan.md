# Retire `LoopflowPalette.commandBarBase` in favor of `codeWell`

Task 686629 · Flow: `desktop` · Follow-up from PR #2361 (`6f30f1338f`, ship-review f2 choice 2a). One indivisible pass (~30 lines). Plan-reviewed by `concept-review` on 2026-12-28 (page: `.lf/scratch/concept-review.html`).

## Outcome & demo

`codeWell` is the single name for the 5% ink well, and `Composer` is the single name for the docked footer, across `LoopflowDesign`, `Loopflow`, tests, and `DESIGN.md`. Both remaining `commandBarBase` surfaces publish their painted well through `@Environment(\.ground)`, with zero visual pixel changes on Desktop or Mobile.

**Headless acceptance check:**
```bash
rg -i 'command ?bar' swift DESIGN.md # zero matches (covers commandBarBase and the leftover Command Bar name)
scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests|WorkPaletteTests|ThemeTests'
```
The new `WorkPaletteTests` headless `NSHostingView` probe renders a child inside `Composer(focused: true)` and `Composer(focused: false)` over `.ground(\.background)` and verifies:

1. Focused `Composer` publishes `palette.definition.codeWell.over(ground)` to `@Environment(\.ground)`.
2. Unfocused `Composer` leaves `@Environment(\.ground)` unchanged.

No identity assertion: `Composer` applies both modifiers with ternaries, so no `if focused` branch exists to guard.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `LoopflowPalette.commandBarBase` | **deleted** | Duplicate alias returning `codeWell`; bypassed `surfacesPublishTheirGround`. |
| `LoopflowPalette.codeWell` / `PaletteDefinition.codeWell` | **survives** | Canonical 5% ink `ThemePaint` token and SwiftUI color. |
| `View.codeWell(in:)` (`Ground.swift`) | **survives** | Shaped well modifier that paints and publishes `well.over(ground)`. Used directly by `ChatComposerView.deliveryPicker`. |
| `View.codeWell(edgeToEdge:)` (proposed in design draft) | **dropped** | Rejected before creation: `edgeToEdge: false` misreads as "rounded well" rather than "unpainted", and `Composer` is the sole conditional unshaped well in the repo. |
| `Composer` (`Composer.swift`) | **survives** | Docked pane footer surface inside `LoopflowDesign`. Publishes `focused ? well.over(ground) : ground` via `internal(set)` `EnvironmentValues.ground` (matching `Pane.swift`) and keeps its unshaped `.background(focused ? well.color : .clear)` for safe-area bleed and identity stability. |
| "Command Bar" (`ChatComposerView.commandBar`, doc comments at `:40` and `:94`) | **collapsed into `Composer`** | Same footer under its retired name. `DESIGN.md:155,188` and the type say `Composer`; rename the private property to `composer` and the two comments to "the Composer". |

No migration-only pieces.

## Source of truth & affected surfaces

- **Canonical token & ground contract:** `PaletteDefinition.codeWell` in `swift/LoopflowDesign/Tokens/BrandColors.swift` and `EnvironmentValues.ground` (`public internal(set)`) in `swift/LoopflowDesign/Tokens/Ground.swift`.
- **Consumers touched:**
  1. `swift/LoopflowDesign/Tokens/BrandColors.swift:73` — delete `public var commandBarBase: Color { codeWell }`.
  2. `swift/LoopflowDesign/Data/Composer.swift:4-22` — read `@Environment(\.ground)`, publish `focused ? well.over(ground) : ground`, and paint `.background(focused ? well.color : .clear)` (preserving unshaped safe-area extension in Mobile sheets like `MobileSheetContainerView` and avoiding an `if focused` identity branch around `content`).
     - Callers of `Composer`: `Loopflow/Views/Chat/ChatComposerView.swift:115`, `LoopflowMac/Work/WorkSessionComposerView.swift:200`, `LoopflowTests/DesignCatalog/DesignCatalogView.swift:268`.
     - Who reads the published ground: `CodeWell` (passes it on), and on iOS only `TextSelectionTint` (`Controls.swift:232`) and `MobileListSearch`. Nothing on Mac ends the chain, and in `ChatComposerView` the card republishes `stage`, so the shipped apps show no change. The probe test is the evidence that the contract holds.
     - Note from code probe: in `ChatComposerView`, `ChatComposerCard` (`ChatComposerView.swift:303`) paints `.ground(\.stage, in: outline)` inside `Composer`, so `ChatComposerInputIOS` already reads `stage` (not `Composer`'s well) and `deliveryPicker` paints a single well over `stage` (not a stacked well). Publishing `ground` from `Composer` keeps `WorkSessionComposerView`, `DesignCatalogView` (`Composer { InputField(...) }`), and any future direct child of `Composer` accurate.
  3. `swift/Loopflow/Views/Chat/ChatComposerView.swift:379` — replace `.background(palette.commandBarBase, in: RoundedRectangle(cornerRadius: CornerRadius.control))` with `.codeWell(in: RoundedRectangle(cornerRadius: CornerRadius.control))`.
  4. `swift/LoopflowTests/WorkPaletteTests.swift:89` — drop `palette.commandBarBase` from the inset tint loop (leaving `[palette.requestTint, palette.codeWell]`), and add the `Composer` ground probe test.
  5. `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json` — lower `Loopflow.paletteReference` by one, to the count `DesignRatchetTests` reports (expected `134` → `133`; `shapeConstructor` stays `50`).
  6. `DESIGN.md:103,188` — remove `, \`commandBarBase\`` from the `PaletteDefinition.readabilityErrors` list (leaving `codeWell` and `requestTint`, matching `PaletteDefinition.insetGrounds`) and document `Composer`'s focused `codeWell` ground-publishing contract (updated in `write-docs`).
  7. `swift/Loopflow/Views/Chat/ChatComposerView.swift:34,40,94,113` — rename private `commandBar` to `composer` and say "the Composer" in both doc comments.
- **Absent / error states:** `@Environment(\.ground)` defaults to `palette.definition.stage` when unset; unfocused `Composer` leaves the inherited ground untouched. Any remaining reference to `commandBarBase` is a compile error.

## Boundaries & security

- Pure SwiftUI design-token and environment propagation change; no auth, secrets, outbound data, persistence, or untrusted input. `lf security-review` is not needed.
- Zero runtime overhead beyond one `ThemeRGB.mixed` calculation on `Composer.body` evaluation.
- Both `well.over(stage)` and `well.over(background)` are already validated in `PaletteDefinition.mobileTextSelectionGrounds` across all 24 built-in themes.

## What goes

- Delete `LoopflowPalette.commandBarBase` from `swift/LoopflowDesign/Tokens/BrandColors.swift`.
- Remove `palette.commandBarBase` from `swift/LoopflowTests/WorkPaletteTests.swift` and `DESIGN.md`.
- No deprecation shim or typealias.
- **Exclusions (out of scope):** tightening `DesignDisciplineTests.surfacesPublishTheirGround` to inspect ternaries (`ChatComposerView.swift:74`, `RepositoryCard.swift:45`).

## Passes

**Pass 1 (complete, indivisible):**
1. Delete `LoopflowPalette.commandBarBase` in `BrandColors.swift`.
2. Update `Composer.swift` to publish `focused ? well.over(ground) : ground` and paint `focused ? well.color : .clear`.
3. Update `ChatComposerView.swift:379` to `.codeWell(in: RoundedRectangle(cornerRadius: CornerRadius.control))`.
4. Rename `commandBar` → `composer` in `ChatComposerView.swift` (property and two comments). Update `WorkPaletteTests.swift` (remove `commandBarBase`, add `Composer` ground probe), and update `design_ratchet_baseline.json` (`Loopflow.paletteReference`: `134` → `133`). (`DESIGN.md` updated in `write-docs`.)
5. Run `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests|WorkPaletteTests|ThemeTests'`, inspect rendered screenshots (`uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`), and run `uv run python scripts/test.py` for affected suites (`swift`, `ios`).

## Visual Intent

- **Chrome budget.** No chrome added, folded, or resized. The resting composer stays `72–76 pt` and unmounted under TUI; `WindowHeader` and `PaneHeader` budgets are untouched.
- **Hierarchy.** Unchanged. The composer well recedes behind the transcript, the send button remains the footer's single accent, and `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` remain intact.
- **Surfaces and themes.** Reuses `PaletteDefinition.codeWell`, `View.codeWell(in:)`, and `EnvironmentValues.ground` in `LoopflowDesign/Tokens/`; no new tokens, paints, or public modifiers. One stage level per pane holds across all 24 built-in themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`, and inspect the Composer and Chat composer PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` expecting zero pixel regression (same paint, same shapes, same safe-area bleed).

## Docs updated

- `DESIGN.md` — removed `commandBarBase` from `PaletteDefinition.readabilityErrors` and documented `Composer`'s focused `codeWell` ground-publishing behavior.

## Deferred findings

For `ship-review`. None blocks this pass.

- **Fourth hand-written ground publisher.** After this pass `SurfaceGround`, `CodeWell`, `Pane` and `Composer` each write `\.ground`, and `Composer` repeats `CodeWell`'s `well.over(ground)` line. Alternative: an internal `CodeWell(shape: nil, painted: focused)` in `Ground.swift` (no public modifier, same optional-shape branch `SurfaceGround` already has). Kept inline per kickoff because it is three lines against about six; revisit when a second conditional or unshaped well appears.
- **`Composer(focused:)` restates `Pane(isFocused:)`.** Callers pass the same pane-focus fact to both. A pane-focus environment value published by `Pane` would remove the parameter. Separate outcome, small; no caller is wrong today.
- **Ternary backgrounds escape `surfacesPublishTheirGround`.** Already listed as out of scope (`ChatComposerView.swift:74`, `RepositoryCard.swift:45`). `Composer`'s own `focused ? well.color : .clear` is fine because it publishes.
- **Note:** on Mac no view consumes `\.ground` except `CodeWell` passing it on; the contract only changes pixels on iOS selection tint.
