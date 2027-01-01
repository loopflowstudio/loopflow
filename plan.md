# Plan: Confirm a Session take-over from Desktop and Mobile

Task `dad2c0`. Follow-up to `ae6928` (PR #2531, `208ef58e84`), which made
take-over opt-in on the wire (`session.open.take_over`, protocol 76) and left
Desktop and Mobile without a way to consent.

## Outcome & demo

Opening a Session from Loopflow Desktop or Loopflow Mobile stays non-destructive
(`take_over: false`). When an unshared client is running in another terminal
(an `lf -i` chat, or one bound to a Task), both apps show plain-language
status instead of CLI flags and a looping Reattach/Reconnect button:

- **Desktop (local and remote Machines):** the TUI pane's existing one-line
  connection bar reads `This Session is running in another terminal.` with a
  trailing **Take over…** button. Clicking it opens a themed confirmation
  sheet (`Take over this Session?` / `Taking over stops the client there.
  Unsent text there will be lost.` / neutral **Cancel**, destructive **Take
  over**). Confirming writes one `take_over` action on the pane's status
  socket; the waiting pane process repeats its own `session.open` with
  `take_over: true` and relays the held terminal in place.
- **Mobile:** `TerminalView` shows `StateView("This Session is running in
  another terminal.")` (the Rust sentence, from the refusal's `data.summary`)
  with **Take over…**; tapping it opens a `.confirmationDialog` with the same
  title, cost message, destructive **Take over**, and **Cancel**. Confirming
  sends one `session.open(take_over: true)` request and attaches.
- **Row action copy:** `SessionAction` for `TakeOver` keeps label `Take over`
  and uses the same cost sentence in `help`: `Taking over stops the client
  there. Unsent text there will be lost. From a terminal, run lf resume with
  --take-over.`

### Headless acceptance checks

Run with `LF_*` unset and `< /dev/null`:

```bash
cargo test -p loopflow-execution --lib transport::connection::
cargo test -p loopflow-execution --lib ops::session::
cargo test -p loopflow --test transport_tests unshared_pty_requires_take_over
cargo test -p loopflow --lib lf::commands::ssh::tests::
./scripts/test_desktop.sh --filter 'ServerConnectionTests|ServerProtocolTests|DTOFixtureTests|WorkDesktopTerminalTests|DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionTerminalTests
```

### Demo

Start `lf -i` in a terminal. Select that Session in Loopflow Desktop and switch
to **TUI**: the bar shows `This Session is running in another terminal.` and
**Take over…**. Click **Take over…**, then **Cancel**: the terminal client
keeps running. Click **Take over…**, then **Take over**: the original client
exits and the Desktop pane attaches to the now-held conversation. Repeat on a
second `lf -i` Session from Loopflow Mobile (and on a remote Machine Session
from Desktop).

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
|---|---|---|
| `ServerOperation::SessionOpen.take_over` | survives | Existing protocol-76 wire consent flag; Desktop & Mobile now pass `true` only after confirmation. |
| `ops::session::TAKE_OVER_COST` & `RUNNING_ELSEWHERE` | survives | Canonical Rust sentences, one wording each. Both ride the `conflict` error (`data.summary`, `data.cost`) and the Desktop status reading (`message`, `take_over_cost`); `TAKE_OVER_COST` also leads `SessionAction.help`. |
| `ops::session::take_over_cost(&anyhow::Error)` | survives | Extracts `data.cost` from a `Conflict` error with `reason: "take_over_required"`. `is_take_over_required` stays for recovery, wake, and `session_runtime`. |
| `connection::Reading.take_over_cost` / `ServerConnectionReading.takeOverCost` | survives | Required-nullable `Option<String>` on `LF_SERVER_STATUS`, named for what it holds: the cost sentence, present only while the pane process waits for consent (`state: unavailable`). |
| `connection::Action::TakeOver` / `ServerConnection.takeOver()` | survives | Second action on the status socket beside `Retry` (`{"kind":"take_over"}`). Accepted only while the reading carries `take_over_cost`; `Retry` only while it does not. |
| `connection::Status::awaits_take_over(cost) -> bool` & `transport::desktop_take_over(&error) -> bool` | survives | Publish the refusal and park until the action arrives (`true`) or the pane closes (`false`), polling `refresh()` and `closed()` like the `Unavailable`/Retry wait. Shared by local (`open_held_session`) and remote (`open/conversation.rs`) panes, which then repeat their own `session.open` with `take_over: true`. |
| `transport::report_session_open_failed` / `connection::Status::session_open_failed` | survives | Publishes `ended(None, Some(err))` for every other open failure, so remote panes stop dropping open errors into `"Terminal disconnected."`. |
| `ServerError.takeOverRefusal` | survives | Typed Swift accessor on `ServerError` (`code == .conflict`, `reason == "take_over_required"`, string `data["summary"]` and `data["cost"]`), mirroring `openChildren` and `draftAlreadySent`. Mobile only. |
| `TakeOverConfirmation` (`swift/Loopflow/`) | survives | Shared app chrome used once by both apps: `title`, `actionLabel`, `confirmLabel`, `cancelLabel`. No sentence about the Session's state lives here. |
| `TakeOverConfirmationSheet` (`swift/LoopflowMac/`) | survives | macOS `.sheet` using `SheetSurface()` + `LoopflowButtonStyle`. Required by `swift/README.md` (macOS `.confirmationDialog` with `.destructive` paints Cancel red too) and renderable in offscreen screenshots. |
| `WorkTransport.takeOver`, `LiveWorkTransport.takeOver`, `WorkStore.takeOver`, `pendingTakeOver`, `SessionOpeningView.step`, `GhosttySurfacePool.gridSize(for:)` | deleted (not built) | Concept review: the pane process is the opener that was refused, so it takes the consent and reopens with its real size and its existing progress line. The app never opens a Session for a Desktop pane. |
| `GhosttyTerminalView.Recovery.takeOver` & `GhosttySurfacePool.takeOver(_:)` | survives | Bar callback that asks `WorkSessionPane` to present the sheet, and the pool method the sheet's confirm calls to reach that surface's `ServerConnection.takeOver()`. |
| `TerminalLink.State.takeOverRequired(summary:cost:)` & `TerminalLink.takeOver()` | survives | Mobile terminal refusal state and one-shot consent method; the phone has no pane process, so here the app is the opener. `TerminalView` presents `.confirmationDialog`. |
| `SessionAction` (`label`, `help`) | survives | Existing row action DTO; `help` adopts `TAKE_OVER_COST` without embedding `lf resume <id>` so `ssh::localize_remote_session` never rewrites it into invalid `lf open ... --take-over`. |
| Generic refusal loop for `take_over_required` in Desktop bar & Mobile `TerminalView` | deleted | Replaced by typed `takeOver` reading on Desktop and `.takeOverRequired(cost)` on Mobile. |
| Desktop `.confirmationDialog` | deleted (not built) | Rejected by `swift/README.md` macOS destructive-Cancel rule; replaced by `TakeOverConfirmationSheet`. |
| `--take-over` on `lf open` / pane command | deleted (not built) | Rejected: consent must never enter cached `WorkSessionDeckStore.attachments` or expand `lf open`'s CLI surface. The status-socket action keeps it out of argv. |
| `TakeOverConfirmation.runningElsewhereTitle` | deleted (not built) | A second wording of `RUNNING_ELSEWHERE`; Mobile shows the Rust sentence. |

Migration-only pieces: none (no SQLite migration, no protocol revision).

## Source of truth & affected surfaces

### Canonical source of truth

- **Take-over eligibility & refusal:** Rust `ops::session::admit_resume` under
  the Session launch lock (`resume_intent(&summary) == TakeOver` with
  `!take_over`). Returns `engine::Error` (`ErrorCode::Conflict`) with CLI
  sentence unchanged and `data: {"reason": "take_over_required", "session_id":
  id, "summary": RUNNING_ELSEWHERE, "cost": TAKE_OVER_COST}`.
- **Copy ownership:**
  - Rust owns `RUNNING_ELSEWHERE` (`"This Session is running in another
    terminal."`) and `TAKE_OVER_COST` (`"Taking over stops the client there.
    Unsent text there will be lost."`).
  - Swift `TakeOverConfirmation` owns the shared dialog title (`"Take over this
    Session?"`), trigger label (`"Take over…"`), destructive confirm button
    (`"Take over"`), and cancel button (`"Cancel"`).
- **Consent ownership:** consent belongs to the invocation that was refused
  (as `ssh.rs` already holds for the remote CLI). On Desktop that is the pane
  process; on Mobile it is the app.

### Affected consumers & paths

1. **Desktop local TUI pane (`lf session resume <id>` with `LF_SERVER_STATUS`):**
   - `ops::session::open` → `machine_opens_session` (always `true` when
     `LF_SERVER_STATUS` is set, for both bare chats and Task work sessions) →
     `transport::open_held_session` → `open_session(..., take_over: false)`.
   - On `Err(error)` with `take_over_cost(&error) == Some(cost)`,
     `desktop.awaits_take_over(cost)` publishes `Reading { state: unavailable,
     message: RUNNING_ELSEWHERE, close: null, take_over_cost: Some(cost) }`
     and parks. On `true` it clears `take_over_cost`, and the same function
     calls `open_session(..., take_over: true)` with the same progress closure
     (`desktop.preparing(step)`), then relays as usual. On `false` (pane
     closed) the process exits.
   - Any other error: `desktop.session_open_failed(&error)` →
     `ended(None, Some(&format!("{error:#}")))`, as today.
2. **Desktop remote TUI pane (`lf open --machine <m> --session <id> --here` with `LF_SERVER_STATUS`):**
   - `open.rs::machine_session` sets `execution_machine = Some(m)` →
     `open/conversation.rs::present` enters `routed && mode == Mode::Here` →
     `routed_terminal(target)` → `session.attach` (`not_found`) →
     `session.open(take_over: false)` proxied by `service.rs::place_server_operation`
     to Machine `m`, which returns `conflict {reason, session_id, summary, cost}`.
   - Probe fact: `routed_terminal` currently never writes `LF_SERVER_STATUS` on
     failure, so remote Desktop panes drop into `"Terminal disconnected."`.
   - `routed_terminal` takes `take_over: bool` for its `open` closure. When it
     fails and `transport::desktop_take_over(&error)` returns `true`, `present`
     calls it once more with `take_over: true`; any other failure goes through
     `transport::report_session_open_failed(&error)`.
3. **Desktop consent flow:**
   - `ServerConnection` reads `takeOverCost`; `canRetry` is true only for
     `unavailable` without it. `takeOver()` sends `{"kind":"take_over"}\n`
     with the same guard-and-send shape as `retry()`.
   - `GhosttyMetalView.connectionAction` checks
     `.unavailable where connectionReading.takeOverCost != nil` first and
     yields `(TakeOverConfirmation.actionLabel, { recovery?.takeOver(cost) })`.
   - `WorkSessionPane` opens `TakeOverConfirmationSheet` via
     `.background { Color.clear.sheet(item: ...) }` (isolated from sibling
     sheets per `swift/README.md`). Confirm calls
     `deck.surfaces.takeOver(address.terminal)`; nothing is stored, and the
     pane is neither released nor remounted. **Cancel** sends nothing.
   - If the pane process exits while waiting, `relayExited()` already replaces
     the reading with `"Terminal disconnected."` and the bar returns to
     **Reattach**.
4. **Mobile (`LoopflowMobile` + `LoopflowiOS`):**
   - `RemoteMobileClient.start(_:work:size:takeOver:progress:)` forwards
     `takeOver` into `.sessionOpen(..., takeOver: takeOver)` (default `false`).
   - `TerminalLink.State` gains `.takeOverRequired(summary:cost:)`.
     `begin(takeOver:)` catches `ServerError` where
     `let refusal = error.takeOverRefusal` ahead of the generic
     `!refusal.mayHaveHappened` arm and sets the state from it.
   - `TerminalLink.takeOver() async` guards `if case .takeOverRequired = state`
     and calls `await begin(takeOver: true)`.
   - `TerminalView.notice` renders
     `state(summary, action: TakeOverConfirmation.actionLabel)
     { confirmingTakeOver = cost }` and
     attaches `.confirmationDialog(TakeOverConfirmation.title, ...)` calling
     `Task { await link.takeOver() }` on destructive confirm.
5. **CLI & external viewers:**
   - `lf resume <id>`, `lf resume <id> --take-over`, `lf resume <id> --fork`,
     and `Open in…` (Ghostty, Herdr, Rex) keep the CLI refusal sentence with
     both commands.
   - `lf session ls` / `--explain` read `SessionAction { label: "Take over",
     help: "{TAKE_OVER_COST} From a terminal, run lf resume with --take-over." }`.
   - `ssh::localize_remote_session` leaves that `help` intact because it does
     not contain `lf resume <id>`.
6. **Sibling harnesses & chat vs work session launches:**
   - Take-over enforcement (`admit_resume` + `take_over_client` →
     `agent_process::stop_session_agent`) is harness-agnostic across all
     harnesses (`HarnessKind::ALL`: Claude, Codex, OpenCode, Pi, Antigravity).
   - Bare chats (`lf -i`, `LaunchKind::Chat`) and bound Task/Wave sessions
     started in an unshared terminal both produce `resume_intent == TakeOver`.
     Once taken over via `session.open(take_over: true)`, the Machine server
     hosts the Session in a held terminal (`LaunchKind::WorkSession`), so every
     subsequent open from Desktop, Mobile, or CLI is a plain shared view.
   - Background recovery (`server/recovery.rs`), wake (`server/wake.rs`), and
     `session_runtime.rs` continue to pass `take_over: false` and match
     `is_take_over_required` without recording a start failure.

### Absent & error states

- `ServerConnectionReading.take_over_cost`: required-nullable (`null` on all non-
  take-over readings; absent key fails JSON decoding in both Rust and Swift).
- Missing `data.cost` or `data.summary` (e.g. defensive guard against an
  older/synthetic error): the accessors return `None`/`nil`, falling back to the generic refusal message
  without synthesizing consent copy on the client.
- Client exits between refusal and confirm: `session.open(take_over: true)` on
  a dead client performs a normal resume.
- Another viewer takes over first: `session.open(take_over: true)` finds the
  held terminal and returns its `terminal_id`; the app attaches as a viewer.
- Link lost / `outcome_unknown` mid-request: Desktop's pane process reports
  it like any open failure (`ended` with the error, **Reattach** on the bar,
  which starts a new process with `take_over: false`). Mobile cleared consent
  before awaiting and shows `"Starting was not confirmed. Reconnect to check
  before trying again."` with **Reconnect** (`take_over: false`). Either
  joins the now-held terminal or returns cleanly to the take-over prompt.
- The other client exits while a Desktop pane waits: the bar still offers
  **Take over…**; confirming performs a normal resume. No polling.
- A `take_over` action arriving when the reading has no `take_over_cost` is
  ignored, like `Retry` outside `unavailable`.
- Selecting a Session or switching to TUI never pre-empts with a dialog; only
  the server's refusal under the launch lock triggers the control.

## Boundaries & security

- **Latency & deadlines:** `session.open(take_over: true)` can stop a remote
  client and start a held provider over SSH. Desktop's pane process already
  waits on `session.open` without a short deadline and streams steps to the
  bar; Mobile (`connection().request(operation, progress:)`, `deadline: nil`)
  does the same.
- **Consent scoping:** `takeOver: true` appears at exactly one Swift call site
  (`RemoteMobileClient.start(..., takeOver:)`), reachable only from the
  dialog's confirm action. Desktop Swift never builds it: its confirm writes
  one action line on a `0600` socket it owns, to a peer it checked with
  `getpeereid`, and the pane process acts on it only while waiting. Consent is
  never persisted in `WorkSessionDeckStore.attachments`, pane argv, or server
  state.
- **Security and privacy:**
  - **Mobile and Tailscale server auth:** `session.open(take_over: true)` uses
    the existing Tailscale-authenticated WebSocket control connection
    (`MachineMobileConfiguration` owner identity) and local Unix socket (`0600`
    + `getpeereid` UID check on `LF_SERVER_STATUS`). No new endpoints, auth
    checks, credential forwarding (Modal/Daytona), outbound telemetry, or
    install/release scripts change.
  - **Protocol compatibility:** `data.cost` is an additive key in free-form
    error data, as is `data.summary` (no protocol revision).
    `Reading.take_over_cost` (a required key) and `Action::TakeOver` extend
    the Desktop-local status socket; Desktop and the `lf` binary it launches
    already lockstep under protocol 76 (`release/unreleased/protocol-76-session-open-take-over.md`
    updated to document the status key and app dialogs).
  - `lf security-review`: not required (no auth, secret, outbound-data, or
    untrusted-input boundary changes; the opt-in take-over invariant from #2531
    is strictly preserved and tested).

## Visual Intent

- **Chrome budget.** Adds zero persistent chrome. Desktop reuses the TUI pane's
  existing one-line AppKit `connectionBar` (swapping its single trailing button
  from `Reattach` to `Take over…`) and removes the multi-command CLI sentence
  from the bar. Mobile reuses the terminal `StateView` inside `TerminalView`.
  No `WindowHeader`, `PaneHeader`, sidebar, or composer chrome changes.
- **Hierarchy.** In a one-second squint, the refused Desktop TUI pane reads as
  one calm neutral sentence plus one trailing button; the refused Mobile
  terminal reads as one `StateView` title plus one accent button. The
  confirmation (`TakeOverConfirmationSheet` on macOS, `.confirmationDialog` on
  iOS) appears only after an explicit click/tap and dominates its scope with
  `Typography.lede` heading > `MetaText` consequence > right-aligned neutral
  **Cancel** + destructive **Take over** buttons (matching `EndWorkSheet`).
- **Surfaces and themes.** Reuses strictly existing `LoopflowDesign`
  primitives:
  - Desktop bar: existing AppKit `connectionBar` on `theme.terminal.background`
    with neutral ink (zero badges, dots, or accent bars).
  - Desktop confirmation: `SheetSurface()` (`SheetSurface.formWidth = 480`),
    `Typography.lede`, `MetaText`, `LoopflowButtonStyle()` (Cancel,
    `.cancelAction`), and `LoopflowButtonStyle(.destructive)` (Take over).
  - Mobile refusal & confirmation: `StateView` on `.ground(.background)` with
    `LoopflowButtonStyle(.accent)` (**Take over…**) and native iOS
    `.confirmationDialog` with `.destructive` **Take over** and `.cancel`
    **Cancel**.
- **Visual verification.** Render and directly inspect PNGs across
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing:
  - Desktop offscreen harness (`uv run python scripts/loopflow-dev.py
    screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"`): add
    scenes for both the Desktop TUI `Take over…` connection bar (alongside
    `replacedTUI` / `disconnectedTUI`) and `TakeOverConfirmationSheet`
    (alongside `endWorkAbandon`).
  - Mobile Simulator (`uv run python scripts/test_ios.py --screenshots`):
    capture both the Mobile `TerminalView` `.takeOverRequired` `StateView` and
    its presented `.confirmationDialog` in `SessionTerminalTests` across
    `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## What goes

- **Replaced/removed in the same change:**
  - Desktop's generic-refusal bar text (CLI commands + looping `Reattach`) for
    `take_over_required`, and remote `routed_terminal` silently dropping open
    errors without publishing `LF_SERVER_STATUS`.
  - Mobile's generic `Disconnected` / `Reconnect` handling for
    `take_over_required`.
  - `ended` as the only outcome of a failed Desktop pane open: a refused pane
    now waits in `unavailable` for its one action.
  - The old `SessionAction.help` sentence (`"Use --take-over with lf resume to
    stop the other client and continue here. Unsent text there will be lost."`)
    in `ops/session.rs` and its 8 occurrences across 5 DTO fixtures
    (`tests/fixtures/dto/{session_actions,sessions,session_page,session_memberships,task_concepts}.json`).
  - Outdated "Desktop and Mobile display the refusal with those commands" /
    "always use `false`" prose in `release/unreleased/protocol-76-session-open-take-over.md`,
    `docs/sessions.md`, `docs/server.md`, and `docs/surfaces.md`.
- **Must survive:** `is_take_over_required`, the CLI refusal sentence with both
  `--take-over` and `--fork`, external viewers (`Open in…`) keeping CLI flags,
  and `take_over: false` on every non-confirmed call site.
- **Explicit exclusions (separate follow-up Tasks):**
  - Mobile's initial `notRunning` → **Start it** step before reaching
    `.takeOverRequired` (requires `session.attach` to distinguish a live
    unshared client).
  - Forking an unshared Session from Desktop or Mobile.

## Passes

1. **Rust status/refusal + Desktop end-to-end (local & remote).**
   - `rust/loopflow-execution/src/ops/session.rs`: add `RUNNING_ELSEWHERE`,
     `TAKE_OVER_COST`, include `"summary"` and `"cost"` in `take_over_required`,
     add `pub fn take_over_cost(&anyhow::Error) -> Option<&str>`.
   - `rust/loopflow-execution/src/transport/connection.rs` & `transport.rs`: add
     required-nullable `take_over_cost: Option<String>` on `Reading`,
     `Action::TakeOver`, `Status::awaits_take_over(&mut self, cost: &str) -> bool`,
     `Status::session_open_failed(&mut self, error: &anyhow::Error)`,
     `pub fn desktop_take_over(error: &anyhow::Error) -> bool`, and
     `pub fn report_session_open_failed(error: &anyhow::Error)`. Wire
     `transport::open_held_session` and `open/conversation.rs`
     (`routed_terminal(target, take_over)`), each repeating its own open once.
   - Update `tests/fixtures/dto/server_connection_reading_ended_replaced.json`
     (`"take_over_cost": null`) and add
     `tests/fixtures/dto/server_connection_reading_take_over.json`.
   - Rust tests in `transport::connection::`: a `take_over` line while waiting
     returns `true` and clears the cost; a `retry` line while waiting is
     ignored; a `take_over` line outside waiting is ignored; a removed status
     directory returns `false`.
   - Swift Desktop: `TakeOverConfirmation` constants,
     `ServerConnectionReading.takeOverCost`, `ServerConnection.takeOver()`,
     `GhosttySurfacePool.takeOver(_:)`, `GhosttyTerminalView.Recovery.takeOver`,
     `TakeOverConfirmationSheet`, and `WorkSessionPane` sheet wiring.
   - Verify with Rust `transport::connection::`, `ops::session::`,
     `transport_tests::unshared_pty_requires_take_over`, and Swift
     `ServerConnectionTests`, `WorkDesktopTerminalTests`.
2. **Mobile end-to-end.**
   - `ServerError.takeOverRefusal`,
     `RemoteMobileClient.start(_:work:size:takeOver:progress:)`,
     `TerminalLink.State.takeOverRequired(summary:cost:)` + `takeOver()`, and
     `TerminalView` state + `.confirmationDialog`.
   - Add `TerminalLink` tests (refusal → `.takeOverRequired`, zero
     `take_over: true` before `takeOver()`, one after, second refusal returns
     to `.takeOverRequired`, cancel sends nothing) and run `SessionTerminalTests`
     + `MobileRemoteWorkTests` + `ServerProtocolTests`.
3. **Session row action copy, DTO fixtures & docs.**
   - Update `ops::session::opening` for `TakeOver` to use `TAKE_OVER_COST`,
     regenerate/update the 5 DTO fixtures (`session_actions.json`,
     `sessions.json`, `session_page.json`, `session_memberships.json`,
     `task_concepts.json`), add a `localize_remote_session` test confirming the
     `TakeOver` help is preserved verbatim, and verify the pre-written docs
     still match the implementation.
4. **Screenshots & design gates.**
   - Add offscreen Desktop scenes (refused TUI bar + `TakeOverConfirmationSheet`)
     in `OffscreenSnapshotHarnessTests.swift` and Simulator captures (Mobile
     `TerminalView` `.takeOverRequired` state + `.confirmationDialog`) in
     `SessionTerminalTests.swift`.
   - Capture and inspect PNGs across `Loopflow Dark`, `Loopflow Light`, and
     `Terracotta`, and run `DesignDisciplineTests` & `DesignRatchetTests`.

## Docs updated

Written before implementation in `write-docs`:

- `docs/sessions.md`
- `docs/surfaces.md`
- `docs/server.md`
- `release/unreleased/protocol-76-session-open-take-over.md`

## Deferred findings

For `ship-review`. None of these block the outcome.

- **Mobile says "The Session is saved, but not running." about a live
  `lf -i` Session** until **Start it** draws the refusal. Already excluded
  above; the fix is `session.attach` answering a live unshared client
  differently from a stopped one (`session.open(take_over: false)` cannot
  probe, since it starts a stopped Session). Separate Task, small.
- **`SessionAction.help` names the flag but not the full command** so
  `ssh::localize_remote_session` cannot rewrite it into a nonexistent
  `lf open … --take-over`. Correct for local and remote rows; no app renders
  it. Left as planned.
- **A waiting Desktop pane does not notice the other client leaving.**
  Confirming then is an ordinary resume. Speculative; no polling added.
- **Challenged and replaced at concept review:** Desktop consent as an
  app-side `session.open(take_over: true)` followed by a pane remount. It made
  a second opener that had to guess the grid and route remote Machines in
  Swift. Alternative kept: the status-socket action.
