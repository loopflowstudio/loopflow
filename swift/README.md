# Loopflow for macOS

See [Desktop behavior](../docs/surfaces.md), [design rules](../DESIGN.md), and [view architecture](../docs/view-ontology.md).
Browse [controls](LoopflowDesign/), [shared domain adapters](Loopflow/Design/), and [phone-only adapters](LoopflowMobile/Design/).

## Build & test

```bash
uv run python scripts/loopflow-dev.py build
uv run python scripts/loopflow-dev.py screenshots
uv run python scripts/loopflow-dev.py screenshots --catalog
./scripts/test_desktop.sh
./scripts/test_desktop.sh --no-parallel
uv run python scripts/check_desktop_launch.py
```

- `Loopflow Dev.app` builds beside the installed release app (`xcodegen` regenerates the project from `project.yml`).
- Use `lf run <work> desktop` for UI changes. The Flow checks rendered screenshots against the plan before publishing. See [the Desktop QA guide](../.lf/qa/desktop.md).
- Keep `Package.swift`, `project.yml`, and `ios.yml` target/file/GhosttyKit lists aligned.
- Use `LOOPFLOW_NATIVE_TESTS=1` for native process tests; beware `--skip-build` running stale binaries.

## Desktop Work surface

One `WorkStore` loads the Work tree and Machine reports from
`desktop-snapshot.json` in the Desktop cache (8 MiB limit), then observes
`work.ls` and `machines.state` through `LiveWorkTransport`. It overlays pending
attendance changes until the owning Machine reports back. Each `WorkWindow`
keeps its own scope, visits, sidebar, and terminal deck. Shell tab IDs are
shared across windows, while each viewer keeps its own selection.

Each Page keeps its draft across navigation. A visible, editable Chat pane
reserves the composer while its transcript opens; an active TUI pane keeps its
slim model dock without mounting the bottom input line, which returns when a
receipt is active or no live interactive Session pane is visible.
`WorkSessionDeckStore` retains pane layouts, Chat/TUI mode, and Ghostty
surfaces. Sessions open in Chat and attach a terminal on demand.
`SessionTranscriptRegistry` shares transcripts and per-Work Review queues
across windows. Executable Work pages read `work.proof` through
`WorkTransport`.
Tests use `WorkFixtureTransport` for offline scenarios and offscreen snapshots.

```bash
swift test --package-path swift \
  --filter 'LiveWorkTransportTests|WorkStoreTests|WorkDesktopTests|ServerProtocolTests|ContractFixtureTests|DesignDisciplineTests|DesignRatchetTests|OffscreenSnapshotHarnessTests'
```

## macOS & Swift traps

- `/usr/bin/log` is shadowed by zsh's builtin `log`; spell the full path.
- Never call blocking `Process.waitUntilExit()` inside an `async` function (install `terminationHandler` before `run()` and await).
- CI runs Xcode 16.4: never use `isolated deinit` or unguarded macOS 26 APIs (`scripts/check_repo_rules.py` enforces this).
- `test_desktop.sh` sandbox permits only `/bin/ps` for process inspection.
- Ghostty invokes `io_write_cb` on its IO thread: mark test callbacks `@Sendable` and synchronize byte collection.
- Headless keyboard tests posting AppKit events must use a nested run loop (`NSApp.postEvent` can terminate Swift Testing early).
- Models pre-run `lf work ls --all --json` in fixture homes before timing `LocalServerFixture` so first-open migrations finish first.
- Served subscriptions suppress identical readings: use a checkpoint on the same subscription after a write when the next edit depends on it.

## SwiftUI craft & AppKit rules

- Use `PendingChanges.make` for optimistic edits. Derive the preview from the same `ServedWrite` sent to the Machine.
- **Confirmations are `.sheet`, not `.confirmationDialog`:** on macOS, `.confirmationDialog` with `.destructive` promotes Cancel to accented default, painting both red. Use a `.sheet` with `LoopflowButtonStyle` (at most one filled button, neutral Cancel, `.destructive` outline).
- **Isolate modifier sheets & borderless menus:** wrap a `ViewModifier`'s `.sheet` in `.background { Color.clear.sheet(...) }` so sibling sheets do not swallow it; style icon-only `Menu` buttons with `.menuStyle(.borderlessButton)` + `HitTarget.control`.
- Keep counts stable while loading. Show one delayed spinner per empty pane or toolbar progress over content.
- Give icon-only `.plain` buttons a hover state, tooltip and toggle state.
- Use [`InputField`](../DESIGN.md) for SwiftUI text input, search (`InputField.search`), and mono editors (`InputField.code`). Paint enclosing [surfaces](../DESIGN.md#surfaces-borders-radii--lift) with `.ground(_:)`, `.codeWell()`, or `.listRowGround(_:)` so selection follows the background.
- Pass `FailureText(error)` via `failure:` to `StateView` or [`InlineCallout`](../DESIGN.md#signals-swiftloopflowdesignsignals). Use `.machine(text)` for raw wire or file diagnostics. `DesignDisciplineTests` checks for direct `tone: .failure` calls and errors flattened into `.machine(error.localizedDescription)`.
- Post failure Notices with `Notice("File couldn’t be shown", failure: FailureText(error))` so the lead and recovery sentence stay on line 1 above a copyable monospace diagnostic; use `Notice.write(subject, verb, unconfirmed: error.leavesWriteUnconfirmed, failure: ...)` for refused or unconfirmed writes, and pass `FailureText?` to `NoticeCenter.read`. Reserve `Notice(text, machine:)` for plain events and standing conditions, and `failure.line` for tooltips and single-line labels (`StructuredError.localizedDescription` uses the same line). `DesignDisciplineTests` rejects `Notice(...)` calls that flatten `.localizedDescription` or `.line`.
- Throw `UnconfirmedWrite("Loopflow stopped retrying after a day.")` when a local resend loop stops waiting for a write’s answer, and branch on `error.leavesWriteUnconfirmed`. Reserve `ServerError(code: "outcome_unknown", ...)` for Machine wire responses (`DesignDisciplineTests` rejects local construction).
- Throw `RegistryQueryError("Check the connection.")` for guidance. Pass server, OS, or subprocess output via `machine:`, with or without guidance.
- If the link drops before a reply, throw `RegistryQueryError(lost: .disconnected)`. Use `.unanswered` or `.handshakeExpired` for timeouts. Retry and watch recovery rely on the typed cause, which survives `machine:` diagnostics. Rebuilding the error from text loses that cause.
