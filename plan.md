# Preserve Session Reattach when a terminal's end went unobserved (Task 3acb5d)

One indivisible change, shipped in one PR on the `desktop` flow. ~25 production lines (Rust ~18, Swift ~3, docs ~4) plus focused Rust/Swift tests and one snapshot scene.

## Outcome & demo

A Desktop Session TUI pane keeps **Reattach** whenever the viewer cannot prove the person watched the Session finish — specifically:

1. **Remote terminal gone on reconnect.** Laptop slept or network dropped; the remote terminal was replaced, retired, or finished while disconnected (`Tag::Close` never arrived). Reconnect's `session.attach` returns `NotFound` (`terminal_id`), `Connector::Remote` returns `Ok(None)`, and `connection.rs` now publishes `ended` with `close: null` and `"Session terminal ended while disconnected; reattach to continue."`. Desktop shows the message with **Reattach** instead of a buttonless `"Session ended."`.
2. **Local terminal gone on reconnect.** Server restarted after the terminal ended. `Connector::Local` now maps `registry::connect`'s `ErrorCode::NotFound` (`Answered::Ended`) directly to `Ok(None)` instead of retrying 8 times (~13 s) into `"Session unavailable … Retry connection"` on a dead terminal. Desktop immediately shows the message with **Reattach**.
3. **Pre-attach open failure.** `open_held_session` (`transport.rs:306`) keeps publishing `ended` with `close: null` and the open error as `message`. Under Desktop's rule, `close: null` keeps **Reattach** alongside the error instead of stranding the pane with no button.

**What stays unchanged:** an observed `Tag::Close { reason: Finished }` stays buttonless (`"Session ended."`); `replaced` and `retired` keep their existing messages and **Reattach**; Shell panes keep **New shell** on any `ended` state; healthy panes show zero chrome.

**Behavior trade-off to name in the PR:** a Session that genuinely finished while the pane was disconnected now shows **Reattach**, and clicking it continues the saved provider thread (matching `lf resume`).

### Demo & headless acceptance check

**Interactive demo:**
1. Open an interactive Session in Desktop TUI mode against a Machine server.
2. Stop the server (`lf server stop`); the bar shows `"Reconnecting… Input paused; last screen may be stale."`.
3. End the Session's provider process while the server is down, then start the server (`lf server start`).
4. The bar immediately shows `"Session terminal ended while disconnected; reattach to continue."` with **Reattach**; the retained screen stays selectable. Clicking **Reattach** opens a fresh viewer on the Session.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests server_status_unobserved_local_end_stops_retrying < /dev/null
swift test --disable-sandbox --package-path swift --filter 'WorkDesktopTests/sessionTerminalPostConnectReattach|WorkShellDockTests/shellKeepsItsScreenUntilExplicitReplacement|ServerConnectionTests'
```

---

## Third-patch check (#2437 → #2442 → 3acb5d) & Noun inventory

This is the third change touching Desktop TUI recovery:
- **#2437 (`e1593b`):** unified Session/Shell recovery into `GhosttyTerminalView.Recovery(reattach:, newShell:)` and added **Reattach** for post-connect `unavailable` disconnects.
- **#2442 (`0bd99c`):** added `close: Option<CloseReason>` to `LF_SERVER_STATUS`, removed SQLite reads from `connection.rs`, and allowed **Reattach** on `(.ended, .replaced)` and `(.ended, .retired)`.
- **3acb5d (this Task):** `#2442` used an allowlist of `CloseReason`s that get **Reattach**, which collapsed `close: null` ("no close frame observed") into `.finished` ("observed normal finish").

**From-scratch workflow check:**
- People use Desktop TUI to stay in a Session across sleep, server restarts, `lf restart -a <agent>`, Task completion, and startup errors; they leave full history review and post-finish continuation to Chat or `lf resume`, and external windows to `Open in…`.
- From scratch, a terminal viewer only needs to report live/reconnecting/unavailable/ended plus an optional observed `CloseReason`. Absence of a close reason (`close: null`) is a distinct evidence state ("unobserved end"), never proof of `finished`.
- The underlying `#2442` model is sound; only the Swift predicate (allowlist → single negative case `(.ended, .finished)`) and `Connector::Local`'s missing `NotFound → Ok(None)` mapping are incomplete. No redesign or wire migration is needed.

### Noun inventory

| Noun | Disposition | Role / reason |
|---|---|---|
| `Reading` (`generation`, `state`, `native_ready`, `message`, `close`) | **survives** | Canonical `LF_SERVER_STATUS` wire record; zero schema or DTO changes. |
| `CloseReason` (`replaced`, `finished`, `retired`) | **survives** | Only observed `Tag::Close` reasons from the holder; `None` means unobserved. |
| `Connector::{Local, Remote, Shell}` | **survives** | Distinct reconnect transports; `Local` now matches `Remote`/`Shell` by returning `Ok(None)` on permanent `NotFound`. |
| `Status::connected_once` | **survives** | Already distinguishes initial connect vs reconnect; selects exact unobserved-end copy (`while disconnected` vs before attach). |
| `GhosttyMetalView.connectionAction` | **survives** | Single `(state, close)` → bar button rule; allowlist collapsed into single `(.ended, .finished): nil` exclusion. |
| `GhosttyTerminalView.Recovery` (`reattach`, `newShell`) | **survives** | Only consumer-supplied actions for Session vs Shell panes. |
| `ServerConnection` (`canRetry`, `relayExited`, `statusUnavailable`) | **survives** | Untouched; `state == .ended` remains the sole final-reading sentinel that survives EOF/exit races. |
| Brief's proposed replacement detector (`current_terminal_id` / `store.session_terminal` on reconnect) | **deleted (not built)** | Both check only for another *running* terminal, missing `lf session restart --prepare` (no running replacement yet) and retired Sessions; would re-add a Session ID and SQLite read removed in #2442 for the same button. |
| Brief's proposed `unavailable` state for `transport.rs:306` | **collapsed** into existing `ended(None, Some(error))` | `ServerConnection` treats `unavailable` as a live retryable relay and overwrites its message on EOF/child exit in both exit orderings (`statusUnavailable` / `relayExited`). `ended(None, Some(error))` already survives both orderings without flashing **Retry connection** and now offers **Reattach**. |

Migration-only pieces: **none** (wire format and DTO fixture `tests/fixtures/dto/server_connection_reading_ended_replaced.json` are unchanged).

---

## Source of truth & affected surfaces

**Canonical protocol:** `LF_SERVER_STATUS` newline-delimited JSON (`Reading` in [connection.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/3acb5d-preserve-session-reattach/rust/loopflow-execution/src/transport/connection.rs) mirrored by `ServerConnectionReading` in [ServerConnection.swift](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/3acb5d-preserve-session-reattach/swift/LoopflowMac/Services/ServerConnection.swift)).

**Absent/error semantics on `LF_SERVER_STATUS`:**
- `state == .ended, close == .finished` → observed `Tag::Close(Finished)`; Session pane hides button (`"Session ended."`).
- `state == .ended, close == .replaced | .retired` → observed `Tag::Close`; Session pane shows message + **Reattach**.
- `state == .ended, close == null` → unobserved end (gone during reconnect or failed pre-attach open); Session pane shows `message` + **Reattach**; Shell pane shows `"Shell ended"` + **New shell** after child exit.
- `state == .unavailable, canRetry == true` → live relay paused after 8 transient failures (`Waiting`, server down, socket timeout, `OtherRevision`); shows **Retry connection**.
- `state == .unavailable, canRetry == false` → relay process exited or status socket broke without an `ended` reading; shows **Reattach**.
- `recovery == nil` (e.g., cached/offline Machine where `canOpenTerminal == false`) → hides **Reattach** until the Machine returns live.

### Consumers & sibling trace (hosts, panes, harnesses, chat vs work session)

| Surface / launch path | Path | Behavior after this change |
|---|---|---|
| **Local Work Session in Desktop TUI** (`lf session resume <id>` with `LF_SERVER_STATUS`) | `ops/session.rs` → `open_held_session` (`transport.rs`) → `relay_with_preview` → `attach_with_terminal` (`Connector::Local`) | Bare chats launched with `LF_SERVER_STATUS` also take `LaunchKind::WorkSession` (`transport.rs:245`). Pre-attach open error publishes `ended(None, Some(error))` → error + **Reattach**. Disconnected/pre-attach `Answered::Ended` (`NotFound`) returns `Ok(None)` immediately → unobserved-end message + **Reattach**. |
| **Remote Work Session in Desktop TUI** (`lf open --machine <m> --session <s> --here` with `LF_SERVER_STATUS`) | `conversation.rs` → `routed_terminal` → `relay_socket` (`Connector::Remote`) | Pre-attach open error exits before status stream connects → `relayExited()` publishes `unavailable` (`canRetry: false`, `"Terminal disconnected."`) + error on screen + **Reattach**. Disconnected `NotFound` (`terminal_id`) returns `Ok(None)` → unobserved-end message + **Reattach**. |
| **Desktop Shell dock** (`lf server shell …` with `LF_SERVER_STATUS`) | `server.rs:247` → `relay_socket` (`Connector::Shell`) | `isShellPane` arm runs before Session arms: any `(.ended, _)` offers **New shell** after `childExited`; `report_shell_ended()` and `Ok(None)` continue sending `"Shell ended"`. |
| **Desktop & Mobile Chat mode** | `SessionChatModel` / `session.transcript` | Does not use Ghostty or `LF_SERVER_STATUS`; unaffected. |
| **CLI interactive work sessions & external viewers** (`lf resume`, `lf open --here`, Open in Ghostty/Herdr/Rex; no `LF_SERVER_STATUS`) | `attach_with_terminal` (`reconnect_held`) or `relay_socket` (`route = None`) | `reconnect_held` already exits immediately on `engine::Error` / `OtherRevision` and follows `Replaced` via store; unaffected. |
| **CLI bare Chat** (`lf <skill>` / `lf resume <bare>` in TTY without `LF_SERVER_STATUS`/`LF_VIEWER_STREAM`) | `session_kind` → `LaunchKind::Chat` | Runs provider directly in caller TTY, bypassing held terminal transport; unaffected. |
| **Providers / harnesses** (Claude, Codex, Pi, OpenCode) | All share `registry` + `connection` + `GhosttyMetalView` | Identical behavior across all harnesses. |

### Exact code edits

1. **[connection.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/3acb5d-preserve-session-reattach/rust/loopflow-execution/src/transport/connection.rs)**
   - In `Connector::attach`:
     ```rust
     Self::Local(terminal) => match super::registry::connect(terminal) {
         // A server answered: the terminal has ended. Retrying cannot help.
         Err(error) if error.is::<crate::engine::Error>() => Ok(None),
         result => result.map(Some),
     },
     ```
     Same predicate as `reconnect_held` (`relay.rs:896`), so "the server answered" has one definition; `registry::connect` returns an `engine::Error` only for `Answered::Ended`. (`registry::Waiting`, `registry::OtherRevision`, and unreachable server stay errors so transient outages keep retrying and revision skew keeps its installation-check copy.)
   - In `Status::connect`, `Ok(None)` arm:
     ```rust
     const UNOBSERVED_END: &str =
         "Session terminal ended while disconnected; reattach to continue.";
     const ENDED_BEFORE_ATTACH: &str =
         "Session terminal ended; reattach to continue.";
     ```
     ```rust
     Ok(None) => {
         let message = if connector.shell() {
             "Shell ended"
         } else if self.connected_once {
             UNOBSERVED_END
         } else {
             ENDED_BEFORE_ATTACH
         };
         self.ended(None, Some(message));
         return Ok(None);
     }
     ```
2. **[GhosttyTerminalView.swift](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/3acb5d-preserve-session-reattach/swift/LoopflowMac/Services/Ghostty/GhosttyTerminalView.swift)**
   - In `GhosttyMetalView.connectionAction`:
     ```swift
     switch (connectionReading.state, connectionReading.close) {
     case (.unavailable, _) where serverConnection.canRetry: ("Retry connection", serverConnection.retry)
     case (.ended, _) where isShellPane: childExited ? recovery?.newShell.map { ("New shell", $0) } : nil
     case (.ended, .finished): nil
     case (.unavailable, _), (.ended, _): recovery.map { ("Reattach", $0.reattach) }
     default: nil
     }
     ```
3. **[docs/sessions.md](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/3acb5d-preserve-session-reattach/docs/sessions.md)** *(edited in `write-docs`)*
   - Updated the reconnect intro example and message table under `## Name, bind, and Desktop reconnect` to document **Session terminal ended while disconnected; reattach to continue.** / **Session terminal ended; reattach to continue.**, open errors on the connection bar (both keeping **Reattach**), and the contrast with connected **Session ended.** while keeping **Session unavailable** (**Retry connection**).

---

## Boundaries & security

- **Latency / recovery:** eliminates ~13 s of dead retries (`MAX_ATTEMPTS = 8`, exponential backoff `100ms << attempt.min(5)`) when a local terminal is reported `Answered::Ended` (`NotFound`); recovery notification is immediate on the first attempt after the server restarts.
- **No implicit restart:** `lf` never restarts a provider on reconnect; only an explicit **Reattach** click starts a fresh viewer (`lf session resume` / `lf open --here`).
- **No message parsing in Desktop:** `connectionAction` reads only `(state, close)`, `canRetry`, `isShellPane`, `childExited`, and `recovery != nil` — never `message` text.
- **Security:** `lf security-review` is **not** needed. No auth, secrets, outbound data, network listeners, or untrusted input paths change; `ServerConnection`'s `getpeereid` UID check and private `0700` status directory stay untouched.

---

## What goes

- The dead 8-attempt retry loop on local `Answered::Ended` (`NotFound`) in `Connector::Local::attach`.
- The allowlist `(.ended, .replaced), (.ended, .retired)` in `GhosttyMetalView.connectionAction` (replaced by `(.ended, .finished): nil` + catch-all `(.ended, _)`).
- Any test expectation that a Session pane's `ended` state with `close: nil` hides **Reattach**.
- **Exclusions:** `ServerConnection.swift`, `transport.rs:306`, `service.rs:1812` (`current_terminal_id`), `tests/fixtures/dto/server_connection_reading_ended_replaced.json`, and CLI non-Desktop paths are intentionally untouched.

---

## Visual Intent

- **Chrome budget.** Zero new chrome. Reuses the existing `36 pt` `connectionBar` overlay (`GhosttyTerminalMount.layout`) and its single trailing `NSButton`, leaving `WindowHeader`, `PaneHeader` (`32 pt` Compact / `38 pt` Comfortable), and the unmounted TUI composer untouched.
- **Hierarchy.** The retained terminal screen remains dominant and selectable; the one-line bar sits above it with the explanation leading and the single **Reattach** button trailing. On narrow panes, `connectionLabel` tail-truncates (`.byTruncatingTail`, full text in `toolTip`) so **Reattach** never clips.
- **Surfaces and themes.** Reuses `theme.terminal.background` and native `NSTextField` / `NSButton` matching `.replacedTUI` and `.endedTUI`. Healthy panes show nothing.
- **Visual verification.** Add scene `.disconnectedEndTUI` (`"disconnected-end-tui"`) in [OffscreenSnapshotHarnessTests.swift](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/3acb5d-preserve-session-reattach/swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift) at both `wide` (`1440×900`) and `narrow` (`900×720`) viewports, run `uv run python scripts/loopflow-dev.py screenshots`, and inspect the rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing. Note: `connectionSnapshot` must publish `state: .ended, close: nil, message: ...` explicitly (today `if let close = exit.close` skips publishing when `close == nil`, which was only right for `.disconnectedTUI`).

---

## Passes

1. **Pass 1 — Rust `Connector::Local` dead-end & unobserved-end messages + Rust tests** *(proves the timing-sensitive server-restart & open-failure mechanics first)*:
   - Edit `connection.rs` (`Connector::Local` `NotFound → Ok(None)` and `Ok(None)` Session messages keyed on `connected_once`).
   - Add Rust tests in [transport_tests.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/3acb5d-preserve-session-reattach/rust/loopflow/tests/transport_tests.rs):
     - `server_status_unobserved_local_end_stops_retrying`: attach with `fixture.desktop_session` against `ServerProof`, stop the server (`service.stop()`), wait for `reconnecting`, kill the provider PID and wait for the PID to exit (do **not** call `held_ends` while the server is stopped — `Registry::adopt()` settles the holder's recorded exit into SQLite on restart), restart the server (`service.restart(); service.ready()`). Assert `status.wait_for("ended", 1)` arrives with `close == null` and `UNOBSERVED_END` (never `unavailable`), relay exits, then `fixture.held_ends(&terminal)`.
     - `server_status_open_failure_reports_its_error`: prepare a real Session (`service.prepare_held_session(None)`) whose provider binary is absent from `PATH`, run `lf session resume <session>` with `LF_SERVER_STATUS` set (so `ops::session::connect` reaches `open_held_session` and `open_session` fails on `SessionOpen`). Assert `ended`, `close == null`, and `message` containing the open error.
   - Run focused `cargo test -p loopflow --test transport_tests server_status_`.

2. **Pass 2 — Swift `connectionAction` rule, unit tests, snapshot scene, screenshots, and docs**:
   - Update `GhosttyMetalView.connectionAction` in `GhosttyTerminalView.swift`.
   - Update `WorkDesktopTests/sessionTerminalPostConnectReattach`: make `TerminalLoss.ended` take `ServerConnectionReading.Close?` and add `.ended(nil)` expecting **Reattach**, while keeping `.ended(.finished)` buttonless.
   - Verify `WorkShellDockTests/shellKeepsItsScreenUntilExplicitReplacement` and `ServerConnectionTests` still pass unchanged.
   - Update `OffscreenSnapshotHarnessTests.swift`: refactor `connectionSnapshot`'s `exit` tuple so `.disconnectedEndTUI` publishes `state: .ended, close: nil, message: UNOBSERVED_END` before `fixture.exitRelay()`, register `.disconnectedEndTUI` at wide and narrow viewports.
   - Keep `docs/sessions.md` message table aligned with the final bar strings (edited in `write-docs`).
   - Run focused Swift tests, `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`, and `uv run python scripts/loopflow-dev.py screenshots`, then inspect `disconnected-end-tui` in Loopflow Dark, Loopflow Light, and Terracotta (wide fits full message + button; narrow truncates label before button).

---

## Deferred findings

For `ship-review`; none blocks `implement`. Source: `.lf/scratch/concept-review.page.html`.

- **Observed finish is the one ended state without Reattach (challenge to a kept constraint).** After this Task the button tracks what the viewer saw: finished-while-asleep offers **Reattach**, finished-while-watching does not. Mobile offers **Start it again** on every ended Session (`swift/LoopflowiOS/TerminalView.swift:96`). Alternative: delete `case (.ended, .finished): nil` so every ended Session pane offers Reattach and Desktop stops reading `close` for the button. #2442 kept "finished: still no button", so the plan keeps it. Cost later: one Swift line, one test argument, one docs row.
- **Desktop drops the recorded exit code (note, separate outcome, ~15 lines).** Local `NotFound` carries `exit_code`/`provider`; the CLI prints the provider exit line for a non-zero code (`finish_local_view`). `Ok(None)` replaces today's "the agent in terminal … exited with 1" with the generic unobserved-end copy.
- **`State::Ended` means "final reading from this relay"** (it also carries an open that never produced a terminal). Name is narrower than its use; a rename is a wire migration with no behavior. Note only.
- **First-attach copy has no observed case** (`ENDED_BEFORE_ATTACH`). Kept: one branch on existing `connected_once`.
- **Dropped from Pass 1:** the remote test that stubbed the reconnect closure with `|| Ok(None)`; it reached only the arm the local test already covers through real code.
