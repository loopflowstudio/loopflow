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
cargo test -p loopflow --test integration -- machine_commands::remote_pane_waits_for_take_over machine_commands::open_remote_workspace --test-threads=1
cargo test -p loopflow --lib lf::commands::ssh::tests::
./scripts/test_desktop.sh --filter 'ServerConnectionTests|ServerProtocolTests|DTOFixtureTests|WorkDesktopTests.sessionTerminalPostConnectReattach|DesignDisciplineTests|DesignRatchetTests'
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
| `ops::session::take_over_refusal(&error, session) -> Option<(summary, cost)>` | survives | One reader of the refusal's data. Answers only for the exact Session ID the pane asked for, with both sentences present; anything else stays an ordinary failure. `is_take_over_required` stays for recovery, wake, and `session_runtime`. |
| `connection::Reading.take_over_cost` / `ServerConnectionReading.takeOverCost` | survives | Required-nullable `Option<String>` on `LF_SERVER_STATUS`, named for what it holds: the cost sentence, present only while the pane process waits for consent (`state: unavailable`). |
| `connection::Action::TakeOver` / `ServerConnection.Action` (`.retry`, `.takeOver(TakeOver)`) | survives | Second action on the status socket beside `Retry` (`{"kind":"take_over"}`). Swift's `Action` replaces `canRetry`: one value says which action the current reading offers. Rust's `take_action(expected)` consumes only the action the current prompt offered. |
| `transport::open_with_confirmation(session, take_over, open)` & `connection::Status::await_take_over(summary, cost) -> bool` | survives | The one opener for both Desktop routes: reports progress, parks on a matching refusal until the action arrives (`true`) or the pane closes (`false`), repeats `open(true, …)`, and publishes `ended` for any other failure. Local `open_held_session` and remote `open/conversation.rs::present` both call it; the remote closure takes `Opening::lock` per attempt, so the sheet never holds it. |
| `transport::report_session_open_failed`, `connection::Status::session_open_failed`, `transport::desktop_take_over` | deleted (not built) | Folded into `open_with_confirmation`, which publishes `ended` itself. |
| `ServerError.takeOverRefusal(for: session)` | survives | Swift mirror of `take_over_refusal`: same Session ID match, same two strings, pinned by the shared fixture `error_take_over_required.json`. Mobile only. |
| `TakeOverConfirmation` (`swift/Loopflow/`) | survives | Shared app chrome used once by both apps: `title`, `actionLabel`, `confirmLabel`, `cancelLabel`. No sentence about the Session's state lives here. |
| `TakeOverConfirmationSheet` (`swift/LoopflowMac/`) | survives | macOS `.sheet` using `SheetSurface()` + `LoopflowButtonStyle`. Required by `swift/README.md` (macOS `.confirmationDialog` with `.destructive` paints Cancel red too) and renderable in offscreen screenshots. |
| `WorkTransport.takeOver`, `LiveWorkTransport.takeOver`, `WorkStore.takeOver`, `pendingTakeOver`, `SessionOpeningView.step`, `GhosttySurfacePool.gridSize(for:)` | deleted (not built) | Concept review: the pane process is the opener that was refused, so it takes the consent and reopens with its real size and its existing progress line. The app never opens a Session for a Desktop pane. |
| `GhosttyTerminalView.Recovery.takeOver` & `ServerConnection.TakeOver` | survives | Bar callback that hands `WorkSessionPane` the offer for its sheet. The offer is one refusal on one connection (weak reference, identity-checked in `confirm()`), so a stale sheet sends nothing. `GhosttySurfacePool.takeOver(_:)` was not built: no pool lookup is needed. |
| `TerminalLink.State.takeOverRequired(TakeOver)` & `TerminalLink.takeOver(_:)` | survives | Mobile terminal refusal state and one-shot consent; the phone has no pane process, so here the app is the opener. `TerminalLink.TakeOver` is one refusal (identity equality) and carries the dialog's `isConfirming`, so a replacement refusal retires the old dialog. |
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

1. Desktop local and remote built in `47257b21b1`. 8 Rust + 13 Swift tests passed. Both routes use `transport::open_with_confirmation` with exact Session ID, no lock during consent and no stale relay confirmation.
2. Mobile built in `01c6cc05cf`. One `TerminalLink.TakeOver` per matching refusal. Verified success, dismissal, stale offers, unknown outcome and reconnect through the Simulator and the shared Rust/Swift error fixture.
3. Session row help built in `b5ea6c98a9`. Rust action, SSH routing and Swift DTO tests passed for the shared cost and resume guidance.
4. Desktop captures in `3aa877010d`, Mobile in `01c6cc05cf`. Inspected all twelve PNGs in `.lf/scratch/screenshots/{desktop,mobile}` for Loopflow Dark, Loopflow Light and Terracotta. Desktop 900pt wide shows the full bar message, neutral Cancel and destructive confirmation. Mobile 390pt wide wraps the warning legibly. DesignDisciplineTests and DesignRatchetTests passed.

### Observations for review

- iOS 26.5 presents the native confirmation as a popover. UIKit has a Cancel action but the popover omits the visible Cancel button. Kept the planned native control and documented dismissal outside the popover. Mobile still requires **Start it** after reconnect if there is no held terminal.
- The initial Desktop screenshot waited on a socket path file before the opener was available. The fixture now pipes the refusal directly to the status socket with the existing relay script. Scoped the local screenshot run to the two new surfaces. Restored the harness's complete surface list before commit.
- ViewInspector traversal of the Mobile terminal overlay failed with `InvalidTransition`. Simulator coverage drives the link and dialog binding, inspects the presented UIAlertController, and checks the wire requests. It doesn't automate taps on the native buttons. Leave a physical tap-through and broader MobileRemoteWorkTests to review/CI.
- Focused checks this pass: 3 Rust tests, 17 headless Swift tests, 2 Simulator tests and 2 Desktop snapshot cases. The stale offer/unknown outcome test passed in the earlier Simulator run before fixing the separate capture test.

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
- **Two per-refusal offer types.** `ServerConnection.TakeOver` (Desktop) and
  `TerminalLink.TakeOver` (Mobile) both mean "this one refusal". They differ
  because the openers differ (pane process vs app); Mobile's also holds the
  dialog's `isConfirming`, where Desktop keeps that in the pane's `@State`.
  Merging them would need a shared opener; not worth it for two call sites.
- **A status stream that reconnects while the Desktop sheet is open** makes
  the pane republish its reading, which mints a new offer; confirming the old
  sheet then sends nothing and the bar still shows **Take over…**. Safe
  direction, one extra click. Speculative; no case observed.
- **`open_held_session` reads `LF_SERVER_STATUS` twice** (its own branch, then
  `Status::from_env` inside `open_with_confirmation`). Cosmetic.
- **Built concept review (pass 1):** code matches the model; no Review
  targets raised. Remote `session.open` moved from `request` to
  `request_reporting(PeerScope::Resident, …)`; equivalent for `lf open`, whose
  connection has no sender.
