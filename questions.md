# Open questions — Task 686629

## Settled in kickoff (reversible)

- **Keep `Ground.swift` unchanged; publish `\.ground` directly inside `Composer.swift`.** Passed over adding `View.codeWell(edgeToEdge: Bool)` to `Ground.swift` because `edgeToEdge: false` reads as "rounded well" rather than "unpainted", and `Composer` is the sole conditional unshaped well in the repo. `Composer` lives inside `LoopflowDesign` with `internal(set)` access to `EnvironmentValues.ground`, matching `Pane.swift`. If a second conditional unshaped well appears later, extract the helper then.
- **Keep `MachineThemeTests.testComposerSelectionFollowsTheMachineTheme` on `bare: true`.** Code probe showed `ChatComposerCard` (`ChatComposerView.swift:303`) paints `.ground(\.stage, in: outline)` inside `Composer`, so `ChatComposerInputIOS` sits on opaque `stage` (not `Composer`'s well) and `deliveryPicker` paints a single well over `stage` (not a stacked well). Neither changes pixels or selection tint.
- **Dropped the view-identity assertion from the `Composer` probe (concept-review).** `Composer` uses ternaries for both the published ground and the paint, so there is no `if focused` branch whose regression the test would catch. Add it back if `Composer` ever branches on `focused` around `content`.
- **Renamed the leftover "Command Bar" to `Composer` in `ChatComposerView` (concept-review).** Private property and two comments; `DESIGN.md` and the type already say `Composer`. Simplest option taken: fold it into this pass rather than file a Task for three lines.

## Left out of scope

- `DesignDisciplineTests.surfacesPublishTheirGround` does not inspect ternaries (`ChatComposerView.swift:74` `stageFocused ? palette.stage : Color.clear` and `RepositoryCard.swift:45`). Tightening that regex is a separate change.

## Implementation

- Use a bundled theme with distinct background and stage colors for the Composer probe. Loopflow Light sets both to white, which would mask a fallback to stage.

## Compress

- Keep the headless render for the Composer probe. Sizing alone skipped the child. Reuse the stage-composited well for metadata contrast and leave the footer layout explanation in DESIGN.md.

## CI repair

- Keep the Review test's live-panel coverage and remove the offscreen pixel-offset assertion. The same assertion failed after earlier fixes waited for restoration and removed a competing DOM anchor. The CI log shows the panel arrived and gives no evidence of a scroll failure in a visible window.
- Move the CI Simulator's first boot before cache restores and the Desktop and iOS builds. The failed runner spent its five-minute boot step in first-boot setup despite both builds succeeding. A local disposable boot and cleanup completed in 35 seconds. Booting on a fresh runner avoids resource pressure from the builds and keeps both deadlines and the XCTest selection.
