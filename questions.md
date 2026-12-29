# Decisions & passed-over options — 9aaf72

1. **All 8 ground tokens (14 sites) vs brief's 3 sites.** `RowChrome.swift:54` needs `stageUnfocused` in the rule. `RepositoryCard.swift:45` is caught by `palette.stage` alone, but its rewrite publishes `\.surfaceMuted` through `.ground`, so leaving `surfaceMuted` out of the rule would make one token a ground in one place and not another; adding both exposes 12 of the 14 sites. Adding `surfaceElement` aligns the rule 1:1 with `PaletteDefinition.readabilityErrors` + `codeWell` (`DESIGN.md:103`) for 2 more one-line fixes (`MonogramTile.swift:14`, `Notice.swift:190`). Passed over: keeping `surfaceMuted` / `surfaceElement` out of the pattern.

2. **Identity-preserving `SurfaceGround` (`fileprivate paintedGround`) vs `if let token` branching.** Passed over the earlier `if let token { ... } else { content }` sketch because toggling `token` between `nil` and non-`nil` (e.g., `ChatComposerView.swift:73` on pane focus change, `ChatReadingControls.swift:160` on arrow-key selection) would wrap `content` in `_ConditionalContent` and tear down child `@State` / `@FocusState` / text-view first responder. Also passed over writing `\.ground = inherited` directly because that would shadow `nil` `paintedGround` if a descendant switches `\.palette`.

3. **Five `LoopflowiOS` sites on the `desktop` flow.** `DesignDisciplineTests.inputTargets` scans `LoopflowiOS`, so leaving them fails the test. All five are leaf banners or a single highlighted source line with no nested ground readers and identical paint; relying on the `ios` suite compiling/testing them rather than splitting a separate `mobile` Task. Passed over: excluding `LoopflowiOS` from the rule or splitting the PR.

4. **`ChatComposerView.swift:73` on Desktop.** Kept `.ground(stageFocused ? \.stage : nil)` (paint-identical for both Desktop and Mobile). Passed over deleting the Desktop branch without focus-transition screenshot review.

5. **`RowChrome` raised + selected ground.** Publishes `stageUnfocused` beneath translucent `selectionFill`, matching `BorderedSurface(selected:)` (`BorderedSurface.swift:15-16`). Passed over compositing `selectionFill` into `ground`.

6. Use transformEnvironment on the optional painted ground so a clear layer keeps both view identity and the palette-dependent stage fallback without reading the enclosing color on every surface. NoticePresentation.swift creates a separate NSHostingView on Desktop. NoticePill therefore supplies the presenting palette to its ground modifier explicitly.

7. Compression relies on WorkTone.fill(in:) owning the neutral clear fill. Chip keeps its opaque surface underneath. SessionChatContainerView applies the muted fill once per banner because the warning row already covers its message. NoticePill reuses one shape for paint and border, lowering the Loopflow shape count to 49.
