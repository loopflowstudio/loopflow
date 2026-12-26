# LOO-796 · Keep reading, copying, drafts and focus usable through Desktop reconnect

Buildable plan at `b2a9dbae8c`. One PR covering Desktop Swift and the shared Rust relay reconnect path; follow-ups stay out of scope.

## Outcome & demo

One rule across every Desktop pane: **what is on screen is decided by what the person chose and what has been read; staleness only changes what can be started or sent.** A server blip, slow server restart, or ended process never unmounts, swaps, blanks, or steals focus from a pane. Each pane reports its own state in one line above retained content; healthy is silent.

### Headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  LOOPFLOW_NATIVE_TESTS=1 \
  swift test --package-path swift \
  --filter "SessionConnectionProofTests|WorkDesktopTests/(mountedTerminalKeeps|switchingPagesDetaches)|ServerClientTests/disconnectedWatch|WorkShellDockTests|WorkCompanionTests|SessionChatViewTests|SessionTranscriptStoreTests|LiveWorkTransportTests|GhosttyTerminalInputTests/(commandBlockClickAndCopy|typingAfterKeyboardRestore|pausedReadingBindings)" \
  < /dev/null
```

And the Rust relay check:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test transport_tests --test integration -- shell_reconnect a_resumed_relay_keeps_focus open_remote_workspace < /dev/null
```

### Interactive demo (Dev build + fixture server)

One Task with: (a) a Session in TUI mode scrolled up mid-scrollback with an active text selection, (b) a second Session in Chat with an unsent draft carrying a quote and an `@file`, (c) the Shell dock open with command output, and (d) Changes showing a diff.

1. `lf server stop`. Nothing moves or blanks. TUI and Shell show the reconnecting bar; Chat shows `"As of …"` + Retry; Changes keeps the diff under an `InlineCallout`. `⇧PageUp`/`⌘Home` scrolls the TUI, `⌘C` copies the selection, the diff selection copies, typing continues in the Chat composer, and typed keys in TUI/Shell are discarded.
2. Replace and start the server (`lf install server` on a rental or fixture server — never the live Machine). Bars and banners clear automatically with zero manual Retry clicks. Same viewport row, selection, first responder, draft, attachments, and TUI mode.
3. Open the Session from a second viewer (`lf session resume <id>`) and type/focus there. Desktop stays `connected`, keeps reading, and shows `"Sized by … · 2 views"` in the pane options menu; focusing Desktop's terminal retakes size ownership via Ghostty focus reports.
4. End the Session or Shell process. The final screen remains scrollable, selectable, and copyable under `"Session ended."` (TUI) or `"Shell ended"` + `"New shell"` (Shell).

## Probe findings (verified at `b2a9dbae8c`)

Every unknown from the design draft was probed against source and runtime:

1. **Ghostty `toggle_readonly` is an authoritative PTY-write gate.** Runtime probe against `GhosttyKit-a60e9e2-lf8` confirmed that with `toggle_readonly` active, `super+home` (`scroll_to_top`) scrolls and `super+a` (`select_all`) selects, while `alt+arrow_left` (`esc:b`), `super+arrow_left` (`text:\x01`), `super+backspace` (`text:\x15`), and plain `"z"` write **0 bytes** to the PTY.
2. **Exited Ghostty surfaces stay readable when not freed.** Runtime probe confirmed that after `ghostty_surface_process_exited(surface)` becomes `true`, if `close_surface_cb` does not call `destroySurface()`, the surface retains its final screen, scrolls scrollback (`scroll_to_top`), and supports selection + copy. Today `GhosttyMetalView.handleSurfaceClose()` and `GhosttySurfacePool.hasSurface(_:)` destroy and discard the surface immediately on child exit.
3. **Desktop shells (`lf server shell`) and remote Sessions (`RoutedTerminal::relay`) do not reconnect today.** Both call `transport::relay_socket` (`id: None`), so `can_reconnect` is `false`: on `lf server stop`, the relay exits immediately instead of entering `connection::Status::connect`. Meanwhile `Registry::adopt` already adopts running desktop shells from `terminal_holder` on server restart.
4. **Shells never emit `Event::Return` (`native_ready`).** Only Sessions write a `NATIVE_CLIENT` receipt in `hosted.rs`; shells have `self.client == None` and never call `status.native_ready()`. Moving `ServerConnection` into `GhosttyMetalView` for `.shell` without marking shells ready on `Reply::Attached` would leave shells permanently frozen in read-only mode.
5. **Multi-viewer control transfer keeps Desktop `connected`.** Verified in `rust/loopflow-execution/src/transport/hosted.rs` and `transport_tests.rs:3428`: every attached viewer stays `connected` and may type; only `size_owner` moves (`sizing.touch(viewer)` on focus or keystrokes). Desktop's `LF_SERVER_STATUS` never reports `unavailable` for a second viewer; `Session.viewers` updates `"Sized by … · N views"` in `WorkSessionHeader`.
6. **Optional native checks already pass on HEAD.** `LOOPFLOW_NATIVE_TESTS=1` ran both `commandBlockClickAndCopy` and `typingAfterKeyboardRestore` (Kitty flags 5 and 7) at `b2a9dbae8c` — both passed in 0.415s.
7. **`ServerWatchRetry.afterBaseline` is still needed by Mobile.** `RemoteMobileClient.observe(_:connecting:)` uses default `.afterBaseline` with its own 60s `readDeadline` in `SessionTranscriptStream`. Desktop watches (`LiveWorkTransport`, `ServerClient.subscribe`, `RegistryQueryLocal`) move to `.persistent()` while `.afterBaseline` stays for Mobile.
8. **Companion panes beyond Changes/Source also blank on reload/cache.** `WorkFilesView.directory` renders a `StateView` under retained entries on refresh failure; `WorkFilesView.search` clears `results` to `.loading`; `CompanionPages.PageReader` wipes `page` via `.id(attempt)` and `.loading.failed`; `WorkStore.rebuildProjection` deletes `runReads` when a Machine goes cached, blanking `WorkWorkflowView` to `StateView("Workflow unavailable")`.

## Noun inventory

No new SQLite tables, migrations, wire DTOs, or domain types.

| Noun | Location | Disposition | Role / reason |
|---|---|---|---|
| `WorkSessionPresentation` | `WorkSessionDeckView.swift` | **survives** (reshaped) | Splits `canOpenTerminal` (entry gate: live, wakeable, interactive) from `showsTerminal = mode == .tui && (canOpenTerminal || holdsTerminal)`. Header mode switch uses `canOpenTerminal \|\| holdsTerminal`. |
| `WorkSessionDeckStore` | `WorkSessionDeckView.swift` | **survives** (reshaped) | `retain(_:)` releases surfaces only on deliberate leave or absence from projection (never clears `terminalModes` on staleness). `pruneStatuses(keeping:)` keeps cached sessions because `projection.retainedSessions` includes cached Machine reports. |
| `WorkPage.readings` / `read(_:)` | `WorkSessionDeckView.swift` | **survives** (reshaped) | Retains last good `Session` on watch error; removes `.task(id: live)` tear-down so `observeSession` stays subscribed across server restarts. |
| `LiveWorkTransport.readings` non-persistent branch | `LiveWorkTransport.swift` | **deleted** | All 5 Desktop watches (`observeWorkTree`, `observeFleet`, `observeFiles`, `observeSession`, `observeSteer`) use `ServerClient.watchReadings(..., retry: .persistent())`. |
| `ServerLink.disconnected` filter in `observeSession` / `observeSteer` | `LiveWorkTransport.swift` | **deleted** | Replaced by persistent watch; `Reading.unavailable` is ignored for value updates without terminating the stream. |
| `ServerWatchRetry` | `ServerLink.swift` | **survives** | `.persistent()` powers all Desktop watches; `.afterBaseline` stays for Mobile `RemoteMobileClient.observe` / `RegistryQuery.served` default. |
| `ServerLink.lines` | `ServerLink.swift` | **survives** (reshaped) | Takes `retry: ServerWatchRetry = .afterBaseline`. Under `.persistent` the outage has one signal: an in-band `unavailable` line (the subscription's own `.unavailable` update, already once per distinct reason), so cold-start-offline and mid-stream loss read the same; `onReconnect` is never called on a persistent stream. |
| `LineSubscription.onReconnect` | `LineSubscription.swift` | **survives** (Mobile only) | Fires only on the `.afterBaseline` path (`RegistryQuery.served`, `SessionLiveTailController` on Mobile). No Desktop consumer after this PR; deleting it with `.afterBaseline` is a deferred finding. |
| `ServerClient.subscribe` | `ServerClient.swift` | **survives** (reshaped) | Passes `retry: .persistent()` to `ServerLink.lines` for Desktop `RegistryQueryLocal` consumers (`SessionTranscriptStore`, `SessionContinuityController`, `SessionLiveTailController`, `SteerDeliverySubscriptions`, `ScopedSettingsModel`, `WorkMemoryView`). |
| `SessionTranscriptStore.reconnecting` + reconnect use of `awaitingCheckpoint` | `SessionTranscriptStore.swift` | **deleted** | On a persistent stream the in-band `unavailable` line already runs `failed(reason)`, readings from a dead link are dropped (`self.link === link`), and re-registration sends checkpoint 0, so the first reading after `unavailable` is fresh by construction. Continuity recovers on its own persistent watch instead of `stop()`/`start()`. Fallback if the Pass 1 ordering test fails: keep the handler with the `awaitingCheckpoint == nil` guard. |
| Dock-owned `ServerConnection` & `LF_SERVER_STATUS` env | `WorkShellDock.swift` | **deleted** | Collapsed into `GhosttyMetalView.serverConnection` and `deck.surfaces.connectionReading(for:)`. |
| `StateView("Shell unavailable")` / `"Shell ended"` over a surface | `WorkShellDock.swift` | **deleted** | Shown only when `!deck.surfaces.hasSurface(terminal)` (empty pane); a surface keeps its screen under `GhosttyMetalView.connectionBar`. |
| `.ghosttySurfaceClosed`, its `output` screen excerpt, `GhosttySurfacePool.discard` | `GhosttyManager.swift`, `GhosttyTerminalView.swift`, `WorkShellDock.swift` | **deleted** | They exist only because child exit frees the surface. With the screen retained, the dock reads `connectionReading(for:)` and nothing copies terminal text into Swift. |
| `GhosttyMetalView` (`serverConnection`, `connectionBar`, `handleSurfaceClose`, keyboard gates) | `GhosttyTerminalView.swift` | **survives** (reshaped) | Opens `ServerConnection` for both `.session` and `.shell`. **One lifetime rule: a surface lives until deliberate release** (leave the page, switch to Chat, Close shell, New shell, reopen, `detaching`). Every child exit, reported `ended` or not, keeps the screen; the existing `connectionBar` shows the relay's `ended` message or `"Terminal disconnected."` with one trailing action supplied by the pane. Permits Ghostty bindings when `!connectionAcceptsInput` under `toggle_readonly` without triggering interaction side effects or dismissing exited surfaces. |
| `GhosttySurfacePool.hasSurface` | `GhosttyTerminalView.swift` | **survives** (reshaped) | Pure getter: a surface exists. No reaping side effect, no ended-vs-crashed branch. `hasRunningRelays` stays the liveness question for Quit. |
| Companion `Reading` presenter | `Loopflow/Views/` (new, one small view) | **added** | The six companion panes each re-derive "callout above retained value; empty state only when `value == nil`". One view over `Reading<T>` owns that rule so a pane cannot blank on a failed reload by accident. |
| `relay::view` & `connection::Status::connect` | `rust/.../transport/{relay,connection}.rs` | **survives** (reshaped) | Generalized with `connection::Connector` so local Session, remote Session (`conversation.rs`), and Desktop Shell (`server.rs`) share one reconnect loop. |
| `transport::TicketView` | `rust/.../transport/relay.rs` | **added** (survives, built review `148ee169f`) | Public caller-facing kind for `relay_socket`: `Shell` or `Session(returns)`. Maps onto `Connector::{Shell, Remote}`; replaced the `requires_native_ready` flag. |
| `GhosttyTerminalView.recoveryAction` | `GhosttyTerminalView.swift` | **added** (survives) | The pane's one action for the bar's trailing slot when the viewer is gone (Shell: Reattach / New shell; Session: none). |
| `ServerConnection.relayExited`, stored `canRetry` | `ServerConnection.swift` | **added** (survives) | Single place that orders Ghostty's child exit against the status socket's last reading. |
| `WorkTreeProjection.reportedRunPositions` | `WorkTreeProjection.swift` | **renamed** from `liveRunPositions` | Cached reports count; liveness moved to the call sites that start a read. |
| `server::missing_resource` | `rust/loopflow/src/lf/commands/server.rs` | **added** (survives) | Only an owner-specific NotFound means ended; replaced three hand-written matches. |
| `WorkChangesView`, `WorkSourceView`, `WorkFilesView`, `CompanionPages`, `WorkWorkflowView`, `WorkStore.runReads` | `Work*.swift`, `CompanionPages.swift`, `WorkflowHistory.swift` | **survives** (reshaped) | Preserve `Reading.value` across failed reloads (never reset to `.loading` once loaded, use `reading.failed(...)`, keep `runReads` while cached) and show `InlineCallout` above retained content. |
| `SessionChatModel`, `SessionChatView`, `SessionContinuityController`, `WorkSessionHeader.viewers` | `Loopflow/`, `WorkSessionDeckView.swift` | **survives** | Existing chat stale banner, continuity draft notice, and `"Sized by … · N views"` stay as the canonical UI; verified across reconnect. |

## Source of truth & affected surfaces

| Surface | Canonical source of truth | Absent / error meaning |
|---|---|---|
| Local Session TUI (`lf session resume`) | Held terminal in `terminal_holder` via `Registry`; `LF_SERVER_STATUS` reports connection + `native_ready`. | Server loss → `reconnecting` (8 backoffs) → `unavailable` + Retry; `Tag::Close` → `ended`; a relay that exits without reporting → `"Terminal disconnected."`. Either way the screen is kept until Chat switch / leave. Never starts a replacement provider. |
| Remote Session TUI (`lf open --machine … --session … --here`) | Remote `terminal_holder` via local server's `session_ticket` + `redeem_terminal`; waits for native readiness. | Local server or peer loss → `reconnecting` via `session_ticket` (never `session_open`) → `unavailable` + Retry; `NotFound` → `ended`. |
| Desktop Shell (`lf server shell`) | Held shell terminal in `terminal_holder` via `WorkspaceShellAttach` + `redeem_terminal`; ready on `Reply::Attached`. | Initial launch passes `--bootstrap` once (`WorkspaceShellStart`). Reconnect runs `WorkspaceShellAttach` only (never `WorkspaceShellStart`). `NotFound` → `ended` ("Shell ended" + "New shell", final screen kept). A relay that dies without reporting keeps its screen under `"Terminal disconnected."` + "Reattach". |
| Chat vs Work Session launches | `transport::session_kind` keeps `LaunchKind::WorkSession` whenever `LF_SERVER_STATUS` or `LF_VIEWER_STREAM` is set; CLI chat launches (`LF_SERVER_STATUS` unset) keep their direct terminal behavior untouched. | No change to CLI chat vs work session routing. |
| Session Chat & Continuity | `SessionTranscriptStore` & `SessionContinuityController` over persistent `ServerClient.subscribe` (`SubscriptionFrame<T>`). | `Reading.failed` keeps `value`, shows `"As of …"` + Retry; clears automatically on reconnect. Draft stays in `SessionChatModel` (in memory). |
| Session inventory & viewers | `WorkStore.projection` (`observeFleet`, `observeWorkTree`) + `WorkPage.readings` (`observeSession`, persistent). | Cached fleet marks `status.cachedAt != nil`, which disables starting new TUI/actions without dropping open surfaces or `readings[address]`. |
| Companion panes (Changes, Diff, Source, Files, Pages, Workflow) | `RegistryQuery` served reads + `observeFiles` (persistent) + `WorkStore.runReads`. | Failed refresh keeps `Reading.value` and displays one `InlineCallout` + Retry above retained content; `StateView` only when `value == nil`. |
| Mobile (`LoopflowMobile`, `LoopflowiOS`) | Shared `Loopflow` types (`Reading`, `ServerWatchRetry`, `SessionChatModel`, `CompanionPages`, `WorkflowHistory`). | `ServerLink.lines` defaults to `.afterBaseline`; `RemoteMobileClient.observe` and Mobile's renderer keep their exact existing behavior. |

## Boundaries & security

- **Reconnect limits:** `connection::Status` retains its bounded 8-attempt exponential backoff (100ms → 3.2s) before parking in `unavailable` with manual `"Retry connection"`; `ServerSubscription.persistent` retains its 100ms → 4s backoff and 15s baseline deadline.
- **Exact-owner & input boundary:** LOO-776's input acceptance boundary (`RelayInput::discard` during reconnect, `Replay::Fenced` after continuation) and #1866's attachment changes are untouched. Reconnect never runs `session_open` or `WorkspaceShellStart`, never claims another seat's draft, and never resends uncertain steers.
- **Read-only PTY isolation:** While `!connectionAcceptsInput` (connecting, reconnecting, unavailable, ended), `GhosttyMetalView` keeps Ghostty `toggle_readonly` enabled (verified to emit 0 PTY bytes for `text:`/`esc:`/`csi:` bindings and plain keys), refuses `insertText`/`setMarkedText`/`pasteFromClipboard`/`clearAction`/plain keys, and forwards only `event.hasGhosttyBinding(in: surface)` plus host reading shortcuts (`⌘C`, `⌘F`, `⌘E`).
- **Status socket permissions:** `ServerConnection` keeps its per-surface `0700` temp directory, `0600` Unix socket, and `getpeereid` same-UID check.
- **Security review:** Not required — no changes to auth, secrets, Modal/Daytona credential forwarding, telemetry/outbound data, Tailscale/mobile server auth, or release publishing.

## What goes

Deleted in the same PR:
- `WorkShellDockView`'s private `@State private var status = ServerConnection()`, its `env: ["LF_SERVER_STATUS": status.path]` plumbing, and its `.onReceive(.ghosttySurfaceClosed)` handler.
- `Notification.Name.ghosttySurfaceClosed`, the 16 KB `readText(region: .screen)` excerpt in `handleSurfaceClose()`, `GhosttySurfacePool.discard(_:)`, and `hasSurface`'s `handleSurfaceClose()` side effect.
- `SessionTranscriptStore.reconnecting(generation:)`, its `onReconnect` wiring, and the reconnect use of `awaitingCheckpoint`.
- `WorkShellDockView`'s `StateView("Shell unavailable")` / `StateView("Shell ended")` branches whenever `deck.surfaces.hasSurface(terminal)` is `true`.
- `WorkPage.read(_:)`'s `readings.removeValue(forKey: address)` on stream close/error and `.task(id: live)` cancellation wrapper.
- `LiveWorkTransport.readings`'s non-persistent `ServerClient.subscribe` branch and the `failure != ServerLink.disconnected` special-casing in `observeSession` / `observeSteer`.
- `WorkSessionDeckStore.retain(_:)`'s `terminalModes.remove(address)` when dropping surfaces on a staleness update.
- `GhosttyMetalView.keyDown`'s `|| exited` bypass that let arbitrary keypresses dismiss a retained ended surface.
- `WorkStore.rebuildProjection`'s eviction of `runReads` when a Machine transitions from live to cached (evict only when the `RunPosition` disappears from the Machine's reported `primaryRun`, not merely because `cachedAt != nil`).

Explicitly excluded (follow-up / unowned):
- **Device-local draft persistence across Desktop quit/relaunch on Mac** (follow-up Task; needs confirmed draft revision + flush-on-submit to prevent duplicate sends when another seat claimed the draft).
- **Native restoration matrix** previously owned by abandoned LOO-779 / LOO-719.
- **Take-back-control button** (not needed: focusing Desktop's terminal already retakes size ownership via Ghostty focus reports, and every attached viewer can type).

## Passes

Pass 1 complete at `a698a27e7` — mounted Workspace TUI retains surface and focus, Desktop watches recover Session and Chat with a draft across private server replacement, and Mobile reconnect tests pass. Persistent streams deliver one outage per distinct reason before the fresh reading. The terminal tests in `WorkDesktopTerminalTests.swift` extend `WorkDesktopTests`.

Pass 2 complete at `37c3034c9` and `9307c8ad6` — Shell and remote Session tickets reconnect to the same owner, and Ghostty retains exited screens. Four Rust tests and focused native Swift checks passed, including both Kitty modes and block copy. The exited key bypass is gone. Session exit stays actionless as documented. Shell offers Reattach on relay or status loss and New shell on confirmed end. Use `ServerConnectionTests.Relay(path:)` for controlled readings. Ghostty copy feedback requires a visible surface even in offscreen tests.

Pass 3 complete at `311fc4967`, `c562c1d78`, `dcd04d589`, `5ebe1e5f1` — paused and exited keyboard reading, focused Chat edits, retained Companion panes and cached Runs passed focused Swift tests. Shift–Page Up/Down extends an active selection, so use ⌘Home for scrolling without extending it. Both Kitty modes and block copy passed on this checkout. See `WorkCompanionTests.cachedChangesKeepOneNoticeAndRefreshOnRecovery` for a stale Changes scene.

Pass 4 complete at `923ab907d` and `ea05b32c5` — native server replacement, two viewers, sizing handoff, selection, clipboard, focus, discarded input, one provider launch and copy after exit passed, as did block copy and Kitty flags 5 and 7. Inspected all 12 reconnect PNGs in `.lf/scratch/screenshots/` across Loopflow Dark, Loopflow Light and Terracotta. Both screenshot commands passed. AppKit misses Ghostty’s Metal output, and its first IOSurface may be blank even with a populated viewport. Wait for ink and composite below the status bar.

## Visual Intent

- **Chrome budget.** Zero new chrome. Reuse the single `WindowHeader` and `PaneHeader` (`32 pt` Compact / `38 pt` Comfortable, ≤ 3 trailing controls), keep the `72–76 pt` resting composer unmounted under TUI, and place each pane's one-line state notice in its existing slot (`GhosttyMetalView.connectionBar` overlaying the terminal top edge without PTY resize, Chat banner, `InlineCallout` in Companion panes). Fold the Shell dock's separate `StateView("Shell unavailable")` / `"Shell ended"` body replacements into `GhosttyMetalView.connectionBar` whenever a surface exists, placing `"New shell"` in the bar's existing trailing action slot when `.ended`.
- **Hierarchy.** Retained content (terminal scrollback, Chat transcript, diff/source lines) dominates on a one-second squint. The state line is quiet `Typography.meta` / `InlineCallout` metadata above it and never outranks `PaneHeader` (`Heading > Content > Control/Metadata`, preserving `sidebarFirstControl.minY == topRowStage.minY`). Healthy panes render zero status chrome.
- **Surfaces and themes.** Reuse `LoopflowDesign` primitives only (`InlineCallout`, `StateView`, `LoopflowButtonStyle`, existing `GhosttyMetalView.connectionBar` on `theme.terminal.background`). Zero leading-edge stripes, zero `Capsule()` pills, zero new color tokens; stale/reconnecting notices use existing neutral/warning ink (never green), keeping ≥ 4.5:1 contrast across all 24 bundled themes.
- **Visual verification.** Add stale-TUI, stale-Shell, ended-Shell, and stale-Changes scenes to `OffscreenSnapshotHarnessTests`, run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`, and inspect every affected PNG directly in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Deferred findings

For `ship-review`; none blocks this PR.

- **`ServerWatchRetry.afterBaseline` has only Mobile callers after this PR** (`RemoteMobileClient.observe`, `RegistryQuery.served`). Collapsing to one persistent policy deletes the enum, `LineSubscription.onReconnect`, and `SessionLiveTailController`'s reconnect hook. Separate outcome: touches Mobile's renderer path, which the brief keeps unchanged.
- **"Control held elsewhere" is a menu line** (`"Sized by … · N views"` in the pane options menu). Correct for a holder where every viewer types; whether it should be visible without opening a menu is a product call.
- **`WorkPage.readings` holds bare `Session`, not `Reading<Session>`**; Session-pane staleness comes from the fleet report's `cachedAt`. Rename only.
- **Session watch has no restart after a terminal failure** (built review `148ee169f`). `WorkPage`'s `Color.clear.task { await read(address) }` runs once per mounted address. A persistent watch ends for good on an older-protocol server, an unclassified connect error, or a fell-behind consumer; fleet Retry (`retryFleet`) brings everything else back while `"Session … unavailable · Session feed closed."` stays and viewers stop updating until the Work is left and reopened. Fix: key that task on the generation `retryFleet` bumps (`observationGeneration`, private today). A few lines; ordinary restarts never reach it.
- **An outage is encoded twice in Swift.** `ServerLink.watchReadings` builds `SubscriptionFrame(unavailable:)`; `ServerLink.lines` hand-builds the same frame as JSON for `LineSubscription` consumers. A new required `SubscriptionFrame` key would break Desktop line watches only at outage time. Collapse with the `.afterBaseline` item by moving Desktop line consumers to `watchReadings`.
- **A Session whose relay dies unreported has no bar action** (`"Terminal disconnected."`, exit via Chat; questions.md 7). If the Chat switch gets missed in use, add a Reattach that only resumes the same terminal.
- **Stale Changes shows `InlineCallout` in failure ink** over a readable diff; Visual Intent asked for neutral/warning ink. Shared primitive, so a change touches every caller.
- **The combined Swift acceptance filter is unreliable on a loaded host** (3–44 shifting failures at load 15–28; every suite passes alone at HEAD). Unverified on an idle host; if CI reproduces it, treat as a real flake to root-cause.
- **Interactive demo not run** (headless; no server replacement on the live Machine). `SessionConnectionProofTests` is the proof; a person on a Dev build is the remaining check.
- Note: `TicketView` and `Connector` both carry the Shell/Session split; `Connector::Remote` and `::Shell` differ only in `shell()`. Kept.
- Note (speculative): `ServerSubscription` ends even a persistent stream when its 8-slot buffer drops an update during an outage.

## Docs

Edited in place before implementation:

- `docs/surfaces.md`
- `docs/sessions.md`
- `docs/server.md`
- `docs/troubleshooting.md`
