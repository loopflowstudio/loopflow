# Structured close reason on `LF_SERVER_STATUS` (Task 0bd99c)

Single PR on the `desktop` flow (~90 production lines plus wire fixture, tests, and snapshot scenes).

## Outcome & demo

When a hosted Session terminal closes with `CloseReason::Replaced` (provider transition, `lf session restart --prepare`, or handoff) or `CloseReason::Retired` (Task cleanup/unassign), Desktop's Session TUI pane keeps its last screen and shows the close message with a **Reattach** button in the existing connection bar. Clicking **Reattach** opens a fresh Session viewer (`lf session resume <session>` locally, `lf open --machine <m> --session <s> --here` on a remote Machine). A Session that ends normally (`CloseReason::Finished` or no close frame) shows `"Session ended."` with no button and keeps the final screen selectable and copyable. A Shell pane closed by `CloseReason::Retired` (`Shell::close`, Task completion, or Task unassign) or `CloseReason::Finished` shows `"Shell ended"` (never Session retirement prose) and offers **New shell** after child exit, never **Reattach**.

**Headless acceptance check:**
- Rust: `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib transport::connection:: && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests server_status_close_reason < /dev/null`
- Swift: `swift test --disable-sandbox --package-path swift --filter 'ServerConnectionTests|WorkDesktopTests/sessionTerminalPostConnectReattach|WorkShellDockTests/shellKeepsItsScreenUntilExplicitReplacement'`
- Rendered screenshots: `uv run python scripts/loopflow-dev.py screenshots` (inspect `replaced-tui` and `ended-tui` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`).

## Noun inventory

| Noun | Status | Rationale |
|---|---|---|
| `wire::CloseReason` (`replaced`, `finished`, `retired`) | **survives** | Canonical close-reason enum on the transport wire (`rust/loopflow-execution/src/transport/wire.rs:105`); reused directly on `connection::Reading` instead of adding a second Rust enum. |
| `connection::State` (`connecting`, `connected`, `reconnecting`, `unavailable`, `ended`) | **survives** | Replaces stringly-typed `&'static str` on `connection::Reading`, mirroring `ServerConnectionReading.State` 1-to-1 and enabling real Rust round-trip deserialization against the DTO fixture. |
| `connection::Reading.close` (`Option<CloseReason>`) | **survives** | Required-nullable JSON key (`"close": "replaced" \| "finished" \| "retired" \| null`) on `LF_SERVER_STATUS`; the sole structured signal distinguishing reattachable Session closes from normal exits. |
| `ServerConnectionReading.Close` + `close: Close?` | **survives** | Swift wire mirror of `CloseReason`, decoded with `decode(Close?.self, forKey: .close)` so absent keys fail parsing. |
| `GhosttyTerminalView.Recovery` (`reattach`, `newShell`) | **survives** | Existing recovery actions from PR #2437; no new closure or button type needed. |
| `GhosttyMetalView.connectionAction` | **survives** | Single action-derivation rule for the connection bar, switching on `(connectionReading.state, connectionReading.close)` with `isShellPane` deciding Shell vs Session ended actions. |
| `tests/fixtures/dto/server_connection_reading_ended_replaced.json` | **survives** | Cross-language wire fixture pinning exact 1:1 `Reading` / `ServerConnectionReading` serialization and required-nullable decoding. |
| `ServerConnectionReading.reopensBySession` | **collapsed** (deleted from plan) | Misleading on a type shared with Shell panes (returns `true` for a retired Shell). Switching on `(connectionReading.state, connectionReading.close)` inside `GhosttyMetalView.connectionAction` is direct and removes the order-dependent guard. |
| `connection::Reading.transition` + `current_transition()` | **deleted** | Unused by Desktop since commit `7487986a30` (404 commits ago; Desktop runs its matched bundled `lf`). Dropping it removes an unnecessary SQLite open + two queries on every local terminal connect and avoids pinning a dead `"transition": null` key in the new wire fixture. |
| Prose matching on `Reading.message` | **deleted** (never introduced) | Desktop never inspects `message` text to infer `replaced` or `retired`. |
| Separate `connection::CloseReason` enum | **collapsed** into `wire::CloseReason` | `wire::CloseReason` already derives `Serialize`/`Deserialize` with `snake_case`. |

Migration-only pieces: none (ephemeral per-surface Unix socket protocol; no SQLite tables or migrations).

## Source of truth & affected surfaces

- **Canonical producer:** `hosted.rs` sets `close_reason: CloseReason` (`Finished` default, `Replaced` on attachment departure/move at `:634`/`:699`, `Retired` on `Request::CloseNotice` at `:767`) and emits `Tag::Close { reason }`.
- **Relay bridge (`rust/loopflow-execution/src/transport/relay.rs` + `connection.rs` + `transport.rs`):**
  - `connection::Reading` uses typed `State` enum (`connecting` | `connected` | `reconnecting` | `unavailable` | `ended`), adds `close: Option<CloseReason>` (always serialized, `null` when absent; `#[serde(deserialize_with = "Option::deserialize")]` on `message` and `close`), and drops dead `transition: Option<ProviderTransition>` along with `current_transition()`.
  - `Status::publish(&mut self, state: State, close: Option<CloseReason>, message: Option<&str>)` writes `self.reading.close = close` on every transition (only `Status::ended` passes non-`None` `close`) so a later generation or non-ended state can never retain a stale close reason.
  - `Status::ended(&mut self, close: Option<CloseReason>, message: Option<&str>)` passes `close` through. All four Rust call sites are updated:
    1. `relay.rs:586` (`Tag::Close` arm) passes `Some(close.reason)`.
    2. `connection.rs:327` (`connect()` `Ok(None)` arm — no owner left on attach) passes `None`.
    3. `transport.rs:306` (`open_held_session` error arm) passes `None` (preserves pre-existing startup-error behavior; see Deferred findings).
    4. `transport.rs:1296` (`report_shell_ended`) passes `None`.
  - **`relay.rs` `Tag::Close` Shell vs Session handling:** pass `target: Option<TicketView<'_>>` into `view()` (replacing `returns: Option<&ReturnCommand>` with zero extra parameters). When `matches!(target, Some(TicketView::Shell))`, `Tag::Close` publishes `ended(Some(close.reason), Some("Shell ended"))` and does NOT write `"Session terminal retired; resume when needed."` to the Shell's terminal (`hosted.rs:768-772` already delivered the specific notice text `"Shell closed"` / `"Task completed"` / `"Task unassigned"` into the stream). Session terminals keep their existing `CloseReason` messages (`None`, `"Session terminal replaced; reattach by Session."`, `"Session terminal retired; resume when needed."`).
- **Sibling connectors & hosts (all flow through `relay::view`):**
  - **Local Session (`Connector::Local`, `relay.rs:58`):** skips CLI auto-reattach when `LF_SERVER_STATUS` is set and publishes `state: "ended", close: "replaced" | "retired" | "finished"`. Reattach runs `lf session resume <session>` (`LiveWorkTransport.swift:262`), which attaches to a replacement terminal or deliberately resumes a retired Session.
  - **Remote Session (`Connector::Remote`, `conversation.rs:259`):** also skips CLI auto-reattach when `LF_SERVER_STATUS` is set and passes through `relay_socket` → `relay::view`, publishing the exact same `Reading.close`. Reattach runs `lf open --machine <machine> --session <session> --here` (`LiveWorkTransport.swift:264`), which calls `ServerOperation::SessionOpen` to attach to the replacement or start a continuation.
  - **Desktop Shell (`Connector::Shell`, `relay_socket`):** `desktop/shells.rs:144` (`Shell::close`), `retirement.rs:237`, and `unassign.rs:157` send `close_notice`, which emits `CloseReason::Retired`. `relay.rs` publishes `state: "ended", close: "retired", message: "Shell ended"` (no Session prose), and `GhosttyMetalView.connectionAction` routes `case (.ended, _) where isShellPane` to **New shell** after `childExited`, never **Reattach**.
  - **Chat vs TUI / Work Session launches:** Chat mode does not spawn an `LF_SERVER_STATUS` relay; only TUI mode (and Shell dock) opens the status socket. When `canOpenTerminal` is false (cached/offline Machine or non-wakeable Session), `WorkSessionPane` passes `recovery: nil`, so no **Reattach** button appears on `.ended`.
- **Swift consumer (`swift/LoopflowMac/Services/ServerConnection.swift` + `GhosttyTerminalView.swift`):**
  - `ServerConnectionReading` keeps pure connection facts (`generation`, `state`, `nativeReady`, `message`, `close`), implements explicit `init(generation:state:nativeReady:message:close:)` (no defaults) and custom `init(from:)` using `decode(String?.self, forKey: .message)` and `decode(Close?.self, forKey: .close)`.
  - Absent `close` or `message` fails decoding, which `ServerConnection.readStatus` already converts to `statusUnavailable()` (pauses input, offers Reattach, never silently guesses `nil`).
  - Synthetic readings (`ServerConnection.init`, `relayExited`, `statusUnavailable`) pass `close: nil`.
  - Race ordering: `ServerConnection.relayExited()` preserves an already-received `.ended` reading (with its `close`), and `readStatus()` accepts a late `.ended` reading even after `exited == true`, so both Ghostty-exit-first and socket-first orderings land on the same final state.
  - `GhosttyMetalView.connectionAction`:
    ```swift
    switch (connectionReading.state, connectionReading.close) {
    case (.unavailable, _) where serverConnection.canRetry: ("Retry connection", serverConnection.retry)
    case (.unavailable, _): recovery.map { ("Reattach", $0.reattach) }
    case (.ended, _) where isShellPane: childExited ? recovery?.newShell.map { ("New shell", $0) } : nil
    case (.ended, .replaced), (.ended, .retired): recovery.map { ("Reattach", $0.reattach) }
    default: nil
    }
    ```
    Session **Reattach** shows immediately on `.ended` without waiting for `childExited`, and stays visible after `childExited`.
- **Docs (`docs/sessions.md`):** edited in place (`docs/sessions.md` — `## Name, bind, and Desktop reconnect`) with the `lf restart -a codex` example, replaced/retired Session bar messages with **Reattach**, and Shell retirement behavior (**Shell ended** + **New shell**).

## Boundaries & security

- **Wire compatibility:** `LF_SERVER_STATUS` is a local Unix socket between Desktop and its matched bundled `lf` binary; it is not part of `server_schema.json`, so no server protocol `REVISION` bump is needed. Existing `tests/fixtures/dto/` directory is already mapped in `docs/dev/reference.md` for `scripts/check_architecture.py`.
- **Security and privacy:** Socket stays in a `0o700` per-surface directory with `0o600` mode and `getpeereid(fd) == getuid()` peer check. No auth, secret, network, or untrusted-input boundaries change; `lf security-review` is not required.
- **Latency & recovery:** Bar updates synchronously on the single newline-delimited JSON reading (`< 1 ms`); `Reattach` starts a fresh viewer without replaying buffered input or restarting a live provider. Removing dead `current_transition()` also removes an unnecessary SQLite read from every local terminal connect.

## What goes

- Drop dead `connection::Reading.transition`, `current_transition()`, and unused `ProviderTransition`/`TransitionKind` imports in `connection.rs` (plus the legacy `"transition"` payload in `ServerConnectionTests.swift:200`).
- No fallback prose parser in Swift; no optional `decodeIfPresent` for `close` or `message`; no `ServerConnectionReading.reopensBySession`.
- Update `rust/loopflow-execution/src/transport/relay.rs:56-57` comment to note Desktop keys off `close` on `LF_SERVER_STATUS`.
- Update hand-written test readings in `swift/LoopflowTests/GhosttyTerminalInputTests.swift:31,35` and `swift/LoopflowTests/DesktopTerminalFixtures.swift:33` to include `"close":null`.
- Out of scope: altering Session `CloseReason` prose messages, adding a `CloseReason` variant, or changing reconnect-time replacement detection / startup error states (see Deferred findings).

## Visual Intent

- **Chrome budget.** Reuses the existing `36 pt` `connectionBar` overlay inside `GhosttyTerminalMount` and its existing trailing `retryConnection` `NSButton` retitled `"Reattach"`. Zero new chrome, controls, headers, or heights; no pane resize on show/hide.
- **Hierarchy.** The retained terminal screen remains the dominant surface in a one-second squint. Inside the bar, the status label (`connectionLabel`, truncating tail) states why the terminal ended, with one trailing **Reattach** button when actionable; finished Sessions collapse the button completely.
- **Surfaces and themes.** Keeps `theme.terminal.background` on `connectionBar` (reused from `GhosttyMetalView.applyTheme`) with native AppKit `NSTextField`/`NSButton` controls matching `LoopflowDark`/`LoopflowLight`/all 24 themes. Healthy panes show no bar; finished Sessions show neutral label only.
- **Visual verification.** Add `.replacedTUI` (`"replaced-tui"`) and `.endedTUI` (`"ended-tui"`) scenes to `OffscreenSnapshotHarnessTests.swift` via `connectionSnapshot`, run `uv run python scripts/loopflow-dev.py screenshots`, and inspect both rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (confirming `"Session terminal replaced; reattach by Session."` + `"Reattach"` without clipping, and `"Session ended."` with no button).

## Passes

1. **Rust wire contract & transport proof (riskiest: cross-connector close emission).**
   - In `connection.rs`, introduce `State` enum, add `close: Option<CloseReason>` to `Reading` with `#[serde(deserialize_with = "Option::deserialize")]` on `message` and `close`, remove dead `transition` + `current_transition()`, and thread `close` through `Status::publish` / `Status::ended`.
   - Update all four `Status::ended` callers: `relay.rs:586` (`Some(close.reason)`), `connection.rs:327` (`None`), `transport.rs:306` (`None`), and `transport.rs:1296` (`None`).
   - In `relay.rs`, pass `target: Option<TicketView<'_>>` into `view()` so `Tag::Close` on `TicketView::Shell` publishes `ended(Some(close.reason), Some("Shell ended"))` without writing Session retirement prose to the Shell terminal.
   - Pin `tests/fixtures/dto/server_connection_reading_ended_replaced.json` and add unit tests in `connection.rs` verifying exact serialization, round-trip deserialization, and missing-key rejection for `close` and `message`.
   - Add/extend `rust/loopflow/tests/transport_tests.rs` to assert `reading["close"]` for connected (`null`), Session `Finished` (`"finished"`), `Replaced` (`"replaced"`), `Retired` (`"retired"`), and a retired Shell (`close: "retired"`, `message: "Shell ended"`).
2. **Swift strict decoding & fixture round-trip.**
   - Update `ServerConnectionReading` (`Close` enum, required-nullable `message` and `close`, explicit memberwise init, no `reopensBySession`) and the 3 `ServerConnection` call sites.
   - Update `ServerConnectionTests.swift` (`Relay.reading` + `publish` with `close: String? = nil` and without dead `"transition"`, fixture decode test for `server_connection_reading_ended_replaced.json`, missing-`close` and missing-`message` decode failure tests, and expanded `orderlyClose` assertions), plus `"close":null` in `GhosttyTerminalInputTests.swift` and `DesktopTerminalFixtures.swift`.
3. **Desktop connection action, behavioral tests, docs & screenshots.**
   - Update `GhosttyMetalView.connectionAction` (`(.ended, _) where isShellPane` → **New shell** on `childExited`; `(.ended, .replaced)` / `(.ended, .retired)` → **Reattach** immediately).
   - Extend `WorkDesktopTests.sessionTerminalPostConnectReattach` (verify `close: "replaced"` offers **Reattach** immediately and after relay exit and opens a fresh viewer; `close: "retired"` offers **Reattach**; `close: "finished"` stays buttonless and copyable) and `WorkShellDockTests` (verify a retired Shell with `close: "retired"` still offers **New shell**, not **Reattach**).
   - Verify `docs/sessions.md` (edited in place during `write-docs`) matches the shipped connection-bar messages.
   - Add `.replacedTUI` and `.endedTUI` snapshot scenes in `OffscreenSnapshotHarnessTests.swift`, run `uv run python scripts/loopflow-dev.py screenshots`, and inspect the rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Deferred findings

For `ship-review` (separate outcomes outside 0bd99c's scope):

- **Session replaced while viewer is disconnected loses `CloseReason::Replaced` (separate outcome, medium cost — ~50 lines + tests):** On a laptop + always-on Machine setup, if the remote Machine replaces a Session terminal while the laptop is asleep or disconnected, `Tag::Close` is never received. On reconnect, `conversation.rs:252` asks for a ticket for the old `terminal_id`, receives `NotFound`, returns `Ok(None)`, and `connection.rs:327` calls `self.ended(None, None)` — showing `"Session ended."` with no **Reattach** button even though a replacement terminal is running. Symmetrically, `Connector::Local` (`connection.rs:31`) does not turn `registry::connect`'s `Answered::Ended` into `Ok(None)`, so a local terminal that ended/moved during a server restart loops 8 backoff attempts into `"Session unavailable"` (`Retry connection`) instead of recognizing `ended` / `replaced`. Fixing both requires checking whether the Session now owns a newer terminal on reconnect.
- **`open_held_session` overloads `state: "ended"` for pre-attach startup failures (separate outcome, low cost — ~15 lines + test):** `rust/loopflow-execution/src/transport.rs:306` calls `desktop.ended(None, Some(&format!("{error:#}")))` when `open_session` fails (e.g. server refused, missing binary, checkout unavailable). Because `.ended` with `close: nil` suppresses `relayExited` and hides **Reattach**, a transient open failure leaves the pane stuck with an error bar and no Reattach button. Conceptually, a startup failure is `unavailable` (retryable via Reattach), not `ended`.
