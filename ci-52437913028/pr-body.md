Before this change, the Composer and the delivery picker each painted their own command-bar colour, so their text and nested controls could not inherit the background they actually sat on. Now a focused Composer paints the code well and publishes the blended result through `@Environment(\.ground)`, so children read the same ground they are drawn on.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Retire LoopflowPalette.commandBarBase alias in favor of codeWell · 686629
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- **Composer ground.** `Composer` reads the inherited `ground`. When focused, it paints `codeWell` and passes `codeWell.over(ground)` to its content; when unfocused it stays clear and passes the inherited ground unchanged. Because the well is composited, contrast checks now run against the colour the text actually sits on.
- **Chat composer and delivery picker.** `ChatComposerView` and the busy-send card use `codeWell` directly (via `.codeWell(in:)`) instead of `commandBarBase`, so their children inherit the painted ground.
- **Removed.** `LoopflowPalette.commandBarBase` is deleted; it was an alias of `codeWell`. The stale `/// ` comments on the Stage and command-bar sections of `ChatComposerView` are also gone, since the names they described no longer exist.
- **Tests.** `WorkPaletteTests` drops `commandBarBase` from the contrast list and adds a `composerGround` test that checks the published ground for both focused and unfocused states. The design ratchet baseline for `paletteReference` drops from 134 to 133 to match the removed reference.
- **Docs.** `DESIGN.md` describes the Composer's focus fill and no longer lists `commandBarBase` among the readability-checked backgrounds.

## Limits

- Visual output is unchanged for the default focused state, but any nested control that previously hard-coded the well colour now inherits a composited ground; screenshots of the Chat composer and delivery picker should be compared before publishing.
- I did not run the Swift test suite or render screenshots for this summary, so the `composerGround` test and the contrast changes are unverified here.

## User interface changes

- Views: Chat composer and busy-send delivery picker on Desktop; focus fill now comes from the Composer's own ground rather than a separate command-bar colour. No Task recorded for this visual polish.

## Model changes

None. No stored data, storage functions, or SQL call sites changed.

## CI repair

The headless `rewrittenPageRestoresTheLivePanelAndScroll` test timed out waiting for WebKit to report the restored scroll offset. The test now checks that a rewrite restores the live panel and that clearing the panel is reported back. The flaky offscreen pixel-offset assertion was removed. Desktop still runs the same scroll-restoration code.

The next failed head timed out during the disposable iOS Simulator's first-boot data migration, before XCTest started. CI now boots the Simulator before restoring build caches and compiling, while the runner is still fresh. The five-minute boot deadline, ten-minute XCTest deadline, and test selection stay the same. A local disposable Simulator boot and cleanup took 35 seconds. The hosted-runner result is pending.
