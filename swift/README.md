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

The primary Desktop window (`swift/LoopflowMac/Atlas/`) builds directly on the frozen wire contracts in `swift/Loopflow/Models/Contract/` behind `AtlasTransport` (`swift/Loopflow/Services/AtlasTransport.swift`). Production and `.live` launches mount `AtlasView` over `LiveAtlasTransport` (`ServerClient`), subscribing to `work.list`, `machines.state`, and `machines.ready`. User-facing Desktop behavior lives in `docs/surfaces.md`.

```bash
# Headless live-server, store, ViewInspector, protocol, contract, design, and offscreen snapshot suites
swift test --package-path swift \
  --filter 'LiveAtlasTransportTests|AtlasStoreTests|AtlasDesktopTests|ServerProtocolTests|ContractFixtureTests|DesignDisciplineTests|OffscreenSnapshotHarnessTests'
```

- **Live transport & optimistic writes:** `AtlasStore` decodes JSON and builds `AtlasTreeProjection` off `@MainActor` with a latest-wins generation guard. Open Work derives from `MachineState.works[*].open` patched by a `pendingOpen` table keyed by `request_id` (no `DesktopPreferences.openWork`). Open/Close (`⌘W` / Hand back), Checkpoint replies (`checkpoint.reply`), and Steers (`task.steer` / `session.steer` + `steer.get` + `steer.retract`) apply optimistically in memory and roll back with `NoticeCenter` on refusal; `outcome_unknown` never auto-retries.
- **Freshness & snapshot cache:** `atlas-snapshot.json` lives under `<LF_HOME>/desktop-cache/` (8 MiB cap) and stores bare `AtlasMachine` bodies without live status for zero-transport first paint (`as of HH:mm`). An `unreachable` fleet row changes reachability only and keeps the held body visible; absent Machines are pruned from memory and disk.
- **Page state and terminal deck:** Each Page retains its composer across navigation. `AtlasTerminalDeckStore` owns one shared `GhosttySurfacePool` and per-`AtlasSelection` `SessionsWorkspace` cache so Work switches reuse warm PTY surfaces without spawning subprocesses. Quit detaches the Atlas pool alongside the repository pools. `AtlasSidebarView` and `AtlasOutlinerView` stay isolated from terminal/viewer state.
- **Fixtures & legacy modes:** `LOOPFLOW_UI_TEST_MODE=atlas` and `AtlasFixtureView` are retired. `AtlasFixtureTransport` stays for headless unit, ViewInspector, and offscreen snapshot tests (`desktop-atlas` at `900×720` and `1440×900` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`). `AppTestMode.mockWaves` and `emptyWorkspaces` remain routed to legacy `RepoView` until the Step 6 legacy delete sweep.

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
