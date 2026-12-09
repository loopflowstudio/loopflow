# Loopflow for macOS

User-visible Desktop behavior lives in `docs/surfaces.md`; design tokens live in `swift/Loopflow/Design/DesignSystem.swift`.

## Build & test

```bash
uv run python scripts/loopflow-dev.py build
uv run python scripts/loopflow-dev.py screenshots
./scripts/test_desktop.sh
./scripts/test_desktop.sh --no-parallel
uv run python scripts/check_desktop_launch.py
```

- `Loopflow Dev.app` builds beside the installed release app (`xcodegen` regenerates the project from `project.yml`).
- Use `lf run <work> desktop` for UI changes. The Flow checks rendered screenshots against the plan before publishing. See [the Desktop QA guide](../.lf/qa/desktop.md).
- Keep `Package.swift`, `project.yml`, and `ios.yml` target/file/GhosttyKit lists aligned.
- Use `LOOPFLOW_NATIVE_TESTS=1` for native process tests; beware `--skip-build` running stale binaries.

## Atlas primary surface

The primary window renders the cached Work tree and Machine reports from
`atlas-snapshot.json` in the Desktop cache (8 MiB limit). `LiveAtlasTransport`
then subscribes to `work.tree` and `machines.state`. The tree projection indexes
the Machines watching each Work. `AtlasStore` overlays pending Open and Close
requests until the owning Machine reports back.

Each Page keeps its draft across navigation. A visible, editable Chat pane
reserves the composer while its transcript opens; an active TUI pane keeps its
slim model dock without mounting the bottom input line, which returns when a
receipt is active or no live interactive Session pane is visible.
`AtlasTerminalDeckStore` retains pane layouts, Chat/TUI mode, review
comments, and Ghostty surfaces. Sessions open in Chat and attach a terminal
on demand. `SessionTranscriptRegistry` shares transcripts across mounts.
Executable Work pages read `work.proof` through `AtlasTransport`.
Tests use `AtlasFixtureTransport` for offline scenarios and offscreen snapshots.

```bash
swift test --package-path swift \
  --filter 'LiveAtlasTransportTests|AtlasStoreTests|AtlasDesktopTests|ServerProtocolTests|ContractFixtureTests|DesignDisciplineTests|OffscreenSnapshotHarnessTests'
```

## macOS & Swift traps

- `/usr/bin/log` is shadowed by zsh's builtin `log`; spell the full path.
- Never call blocking `Process.waitUntilExit()` inside an `async` function (install `terminationHandler` before `run()` and await).
- CI runs Xcode 16.4: never use `isolated deinit` or unguarded macOS 26 APIs (`scripts/check_repo_rules.py` enforces this).
- `test_desktop.sh` sandbox permits only `/bin/ps` for process inspection.
- Ghostty invokes `io_write_cb` on its IO thread: mark test callbacks `@Sendable` and synchronize byte collection.
- Headless keyboard tests posting AppKit events must use a nested run loop (`NSApp.postEvent` can terminate Swift Testing early).
- Models pre-run `lf desktop portfolio --json` in fixture homes before timing `LocalServerFixture` so first-open migrations finish first.
- Served subscriptions suppress identical readings: use a checkpoint on the same subscription after a write when the next edit depends on it.

## SwiftUI craft & AppKit rules

- **App writes go through `PendingChanges.make`:** flip the control in the click and revert on refusal; use `PendingChanges.request` only for writes with no visible state, never Task actions.
- **Confirmations are `.sheet`, not `.confirmationDialog`:** on macOS, `.confirmationDialog` with `.destructive` promotes Cancel to accented default, painting both red. Use a `.sheet` with `LoopflowButtonStyle` (at most one filled button, neutral Cancel, `.destructive` outline).
- **Isolate modifier sheets & borderless menus:** wrap a `ViewModifier`'s `.sheet` in `.background { Color.clear.sheet(...) }` so sibling sheets do not swallow it; style icon-only `Menu` buttons with `.menuStyle(.borderlessButton)` + `HitTarget.control`.
- **Loading stability & inputs:** hold counts still until loaded; one delayed spinner per empty pane (toolbar progress over content); give icon-only `.plain` buttons hover + tooltip + toggle state; frame borderless inputs (`SearchBox` or `palette.surface` + `palette.borderStrong`).
