# Loopflow for macOS

User-visible Desktop behavior lives in `docs/surfaces.md`; design tokens live in `swift/Loopflow/Design/DesignSystem.swift`.

## Build & test

```bash
uv run python scripts/loopflow-dev.py build
uv run python scripts/loopflow-dev.py screenshots   # 18 2x offscreen PNGs + manifest.json in .lf/scratch/screenshots/
./scripts/test_desktop.sh
./scripts/test_desktop.sh --no-parallel
uv run python scripts/check_desktop_launch.py
```

- `Loopflow Dev.app` builds beside the installed release app (`xcodegen` regenerates the project from `project.yml`).
- `scripts/loopflow-dev.py screenshots` renders `LoopflowMac` and shared `Loopflow` views offscreen across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (override with `--themes`, `--output`, `--skip-build`) with WindowServer and external network denied, leaving `~/.lf` and `~/Applications/Loopflow Dev.app` untouched. Use `lf run <work> desktop` for Desktop UI Tasks so Visual Intent (`DESIGN.md`) and rendered screenshot QA run inside the build loop before publish.
- Keep `Package.swift`, `project.yml`, and `ios.yml` target/file/GhosttyKit lists aligned.
- Use `LOOPFLOW_NATIVE_TESTS=1` for native process tests; beware `--skip-build` running stale binaries.

## Atlas surface (fixture mode)

The next Desktop surface (`swift/LoopflowMac/Atlas/`) builds directly on the frozen wire contracts in `swift/Loopflow/Models/Contract/` behind `AtlasTransport` (`swift/Loopflow/Services/AtlasTransport.swift`). It has no menu entry in the shipped app until a live server transport replaces the fixture transport; user-facing Desktop docs in `docs/surfaces.md` stay on the current surface until that cutover.

```bash
# Visual launch against tests/fixtures/dto/contract_*.json and a 2-Machine scenario
LOOPFLOW_UI_TEST_MODE=atlas swift run --package-path swift LoopflowMac

# Headless store, ViewInspector, wire-contract, and design-discipline suites
swift test --package-path swift --filter 'AtlasStoreTests|AtlasDesktopTests|ContractFixtureTests|DesignDisciplineTests'
```

- **What opens:** the compact Pages sidebar separates Open Work from the All Work outliner. Use Search (⌘K) to focus the title, ID, or Area filter. Page visits don't change the working set. Open adds a Work, and the sidebar's hover × closes it or hands it back to its open parent. A Page shows only its available facets. Use Bind on a live unbound Workspace or Session to attach it to a Work.
- **Readiness & freshness:** `Ready` lists only Flow Checkpoints, blocked landings, and folded quota limits. When a Work is open, its Checkpoints appear on its Open row instead of in Ready. An open parent doesn't hide a closed child's Checkpoints from Ready. Session turn completions never add rows. Cached snapshots paint as `as of HH:mm` before any transport call. Unreachable Machines read `unreachable`, and missing spend reads `—`. The Outliner's `Not started` scope needs Work history. Missing Machine reports do not establish it.
- **Page and Terminal:** a Page with live Sessions can show its detail, its split terminal deck, or both. The pane strip reads terminal sizing and viewer count from the holder. `Open in…` records an attach request in fixture mode instead of launching another app.
- **Shared input:** the line below the Page targets the current Flow Checkpoint by default. `Steer instead` previews live Sessions in the selected Work's subtree and names Machines it cannot confirm. An answer draft stays on its original Checkpoint generation if another answer wins. The receipt names the winning answer or shows Session deliveries and `Take it back` while available.
- **Routing and spend:** open any Work Page and use **Settings & Routing** to choose a scope, from My Work to an individual Task. Edit a Skill to see the winning Agent and the precedence chain. A personal declaration can be set or cleared with **Inherit**. The Git-owned `.lf/config.yaml` layer is read-only. The fixture has an aggregate spend report at My Work, Studio, and Delivery. Unpriced usage shows `—`, and the average includes only priced Tasks.
- **Workspace actions:** Sync and Publish use the selected live checkout. Land names the PR head it will watch, and Move names a live destination. In the fixture, publish the Laptop's unbound **experiment** Workspace, or move the Studio Mac's unbound **experiment** Workspace to the Laptop. These actions change fixture reports only. They never touch a checkout, a real PR, or an attached Session.
- **Local persistence:** `desktop-preferences.json` (Open Work and selection) and `atlas-snapshot.json` live under `<LF_HOME>/desktop-cache/atlas-fixture/` in fixture mode. The snapshot holds contract bodies without live status, and each launch starts a fresh fixture transport. Neither file writes to `.lf/config.yaml` or `loopflow.db`.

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
