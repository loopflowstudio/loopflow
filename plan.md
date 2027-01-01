# Plan: Confirm a Session take-over from Desktop and Mobile

Task dad2c0. Follow-up to ae6928 (PR #2531), which made take-over opt-in on
the wire (`session.open.take_over`, protocol 76) and gave only the CLI a way
to consent.

## Quoted direction

> Add an explicit confirmation dialog in Loopflow Desktop and Loopflow Mobile
> (sending takeOver: true only after confirmation) and align Session row action
> copy, verified on desktop/mobile flow with rendered screenshots across
> Loopflow Dark, Loopflow Light, and Terracotta.

## Observations (HEAD 208ef58e84)

- Both apps always send `take_over: false`. A Session whose client runs in a
  person's own terminal (an `lf -i` chat, or one bound to a Task) cannot be
  opened from either app.
- **Desktop** shows an empty terminal pane with a one-line bar: "Session X is
  running in another terminal. Run lf resume X --take-over …, or lf resume X
  --fork …" and a **Reattach** button that earns the same refusal. The
  sentence is the CLI's; the relay publishes it as
  `Reading { state: ended, message }` on the pane's status socket
  (`transport.rs::open_held_session` → `connection::Status::ended`). Nothing
  typed says *why* it ended.
- **Mobile** first shows "The Session is saved, but not running." **Start
  it** (attach found no held terminal, which is false comfort here), then
  "Disconnected" with the same CLI sentence and **Reconnect**, which loops.
  `TerminalLink.begin` catches it as a generic definite refusal.
- The refusal is `conflict` with `data: {reason: "take_over_required",
  session_id}`. Swift already reads `data.reason` for other refusals
  (`ServerError.openChildren`, `.draftAlreadySent`).
- `SessionAction {label, help}` ("Take over" / "Use --take-over with lf
  resume…") travels on every Session row but **no Swift view renders it**;
  only `lf session ls` and `--explain` print it. Eight fixture copies pin
  the sentence.
- Desktop opens a pane by running `lf session resume <id>` (local) or
  `lf open --machine <m> --session <id> --here` (remote) inside Ghostty; the
  command is cached per address in `WorkSessionDeck.attachments`. `lf open`
  hardcodes `take_over: false`.
- Once the server opens a Session it lives in a held terminal, so every later
  open is a plain view. Take-over is a one-time conversion, never a mode.

## What to build

One experience on both apps: opening stays safe, the refused pane says what
is true, and one control leads to one confirmation.

**Desktop** (TUI pane of a Session running elsewhere):

```
┌ Session · TUI ────────────────────────────────┐
│ This Session is running in another terminal.  [Take over…] │
│                                               │
└───────────────────────────────────────────────┘
        ↓ click
  Take over this Session?
  Taking over stops the client there. Unsent text there will be lost.
            [Cancel]  [Take over]
```

Confirm → the pane shows the ordinary opening state with the server's startup
steps → the conversation, now held and shared. Cancel → nothing sent, bar
unchanged.

**Mobile** (terminal of the same Session): the `StateView` reads "Running in
another terminal" with **Take over…**; the same question appears as a
`confirmationDialog` with a destructive **Take over** and **Cancel**.

Selecting a Session never asks anything: looking is free, and only the
explicit control raises the dialog. The refusal, checked under the launch
lock, is the only trigger; row state can be stale in both directions and is
never used to pre-empt.

This is an **indivisible change**, one PR: the typed refusal is useless
without a control, and the two apps share the copy and the operation.

## Mechanism

**Consent is one operation, the same for both apps.** After confirmation the
app sends the existing `session.open` with `take_over: true`, then opens its
view the way it always does. Desktop does *not* append `--take-over` to the
pane command: consent never enters the cached attachment, `lf open` gains no
flag, and local and remote Machines take the same path (the server already
proxies `session.open` to a peer).

**The refusal says what it costs.** Rust owns both sentences and they travel:

```rust
// ops/session.rs
const RUNNING_ELSEWHERE: &str = "This Session is running in another terminal.";
const TAKE_OVER_COST: &str =
    "Taking over stops the client there. Unsent text there will be lost.";

fn take_over_required(id) -> engine::Error   // sentence unchanged (CLI commands)
    .with(json!({"reason": "take_over_required", "session_id": id, "cost": TAKE_OVER_COST}))

pub fn take_over_cost(error: &anyhow::Error) -> Option<&str>  // replaces nothing; is_take_over_required stays
```

`data.cost` is an added key in free-form error data: no protocol revision.

**Desktop's status reading names the refusal.**

```rust
// transport/connection.rs
struct Reading {
    generation, state, native_ready, message, close,
    /// The cost of taking over, when consent is all that opening lacks.
    #[serde(deserialize_with = "Option::deserialize")]
    take_over: Option<String>,
}
impl Status { pub fn take_over_required(&mut self, cost: &str) }  // Ended, message = RUNNING_ELSEWHERE
```

`open_held_session` calls it when `take_over_cost(&error)` is some, and
`ended(None, Some(error))` otherwise. Swift mirrors it as
`ServerConnectionReading.takeOver: String?`, decoded required-nullable.

**Swift.**

```swift
// Loopflow/Services/ServerProtocol.swift
extension ServerError { public var takeOverCost: String? }   // conflict + reason, reads data.cost

// Loopflow/Views/TakeOverConfirmation.swift — title and button copy exist once
extension View {
    public func takeOverConfirmation(cost: Binding<String?>, confirm: @escaping () -> Void) -> some View
}   // .confirmationDialog("Take over this Session?", titleVisibility: .visible)
    //   Button("Take over", role: .destructive) / Button("Cancel", role: .cancel); message: Text(cost)
```

Desktop:
- `GhosttyTerminalView.Recovery` gains `takeOver: ((String) -> Void)?`;
  `connectionAction` adds, ahead of the Reattach arm,
  `.ended where connectionReading.takeOver != nil` → `("Take over…", …)`.
- `WorkSessionDeckView`: `@State confirming: String?` feeds
  `.takeOverConfirmation`; confirm sets `@State consented = true` and calls
  `reattach()`. `attach()` consumes it once:
  `if consented { consented = false; try await window.store.takeOver(address, size:) }`
  before asking for the attachment. A failure lands in the existing
  "Terminal unavailable" `StateView`.
- `WorkTransport.takeOver(session:on:rows:cols:)` → `LiveWorkTransport` sends
  `.sessionOpen(…, task: nil, machine: remote ? machine : nil, takeOver: true)`
  without the read deadline (it can spawn a holder over SSH, as Mobile's
  `start` notes). Grid comes from `ghostty_surface_size` read before the
  surface is released.

Mobile:
- `RemoteMobileClient.start(_:work:size:takeOver:progress:)`.
- `TerminalLink.State` gains `.takeOverRequired(String)`; `begin(takeOver:)`
  maps `refusal.takeOverCost` to it ahead of the generic refusal arm;
  `public func takeOver() async` runs `begin(takeOver: true)` only from that
  state.
- `TerminalView.notice`: `state("Running in another terminal", action: "Take
  over…")` sets the dialog binding; the dialog calls `link.takeOver()`.

**Row action copy.** Label stays "Take over". Help becomes the same facts in
the shape its siblings use:
`"{TAKE_OVER_COST} From a terminal: lf resume {id} --take-over"`. The CLI
refusal sentence, `--fork`, and docs are unchanged.

### Failure and recovery

- Cancel or dismiss: nothing is sent.
- Client ended between refusal and confirm: `take_over: true` on a dead
  attachment is an ordinary resume. Fine.
- Someone else took it over first: the Session is held; the request returns
  its terminal and the app views it.
- Outcome unknown (link lost mid-request): Desktop reattaches with the
  unchanged command, which views it if the take-over happened and shows the
  bar again if not. Mobile keeps its "Starting was not confirmed. Reconnect
  to check" path; Reconnect attaches or returns to the take-over state.
- Consent is spent on one request. A second refusal asks again.

## Constraints

- `takeOver: true` appears at exactly two Swift call sites, each reachable
  only from the dialog's confirm action.
- No protocol revision, no migration, no new CLI flag.
- The status reading gains a required key, so Desktop and the `lf` it
  launches must update together. Protocol 76 already requires this; add one
  line to `release/unreleased/protocol-76-session-open-take-over.md` and
  change its "Desktop and Mobile display the refusal with those commands".
- "Open in…" external viewers keep the CLI sentence: a terminal is where its
  flags are at hand.

## Visual Intent

- **Chrome budget.** Adds none. Desktop reuses the pane's existing one-line
  connection bar and swaps its single trailing button; Mobile reuses the
  terminal `StateView`. The CLI-command sentence leaves both apps.
- **Hierarchy.** In a one-second squint the refused pane is one sentence and
  one button; the pane header and sidebar are unchanged. The dialog is the
  only raised thing and exists only after a click.
- **Surfaces and themes.** `StateView`, `LoopflowButtonStyle(.accent)` (the
  Mobile state's one action), the AppKit connection bar on
  `theme.terminal.background`, and the system `confirmationDialog` with a
  destructive role. No new primitive, token, dot, badge or color; the bar
  stays neutral ink.
- **Visual verification.** Offscreen fixtures for the Desktop bar and the
  Mobile state, inspected in Loopflow Dark, Loopflow Light and Terracotta
  (`uv run python scripts/loopflow-dev.py screenshots --themes …`), plus a
  Simulator capture of the Mobile dialog. See the open question on the
  Desktop dialog.

## How to verify

Headless, with `LF_*` unset and `< /dev/null`:

```bash
cargo test -p loopflow-execution --lib transport::connection::   # both reading fixtures round-trip
cargo test -p loopflow-execution --lib ops::session::            # refusal data carries cost; action help
cargo test -p loopflow --test integration unshared_pty_requires_take_over   # data assertion gains cost
uv run python scripts/test.py --swift  # ServerConnection, ServerProtocol, DTOFixture, deck tests
uv run python scripts/test.py --ios    # TerminalLink tests
```

Expected new assertions:
- Swift decodes `server_connection_reading_take_over.json`; a reading missing
  `take_over` fails to parse.
- `TerminalLink`: a `take_over_required` refusal yields
  `.takeOverRequired(cost)`; no `take_over: true` request exists before
  `takeOver()`; exactly one after; a second refusal returns to the state.
- Desktop deck: `takeOver` is called once per confirm and not on Reattach.

**Demo.** Run `lf -i` in iTerm. In Desktop select that Session, switch to
TUI: bar + **Take over…**. Cancel: iTerm client still running. Confirm:
iTerm's client exits, the pane shows the conversation. Repeat from the phone
against a second chat.

## Delete — do not maintain

- The generic-refusal handling of this case in both apps: the Desktop bar
  showing CLI commands with a Reattach that loops, and Mobile's
  "Disconnected / Reconnect" for it.
- The old `help` sentence in `ops/session.rs` and its eight fixture copies
  (`tests/fixtures/dto/{sessions,session_actions,session_page,session_memberships,task_concepts}.json`
  and friends); regenerate, do not hand-patch around them.
- Must survive: `is_take_over_required` (recovery, wake, session runtime),
  the CLI sentence with both commands, `--fork`, and `take_over: false` at
  every existing call site.

## Slices (riskiest first)

1. **Desktop consent path.** Rust reading field + `take_over_required`
   publish + fixtures; Swift mirror; bar action; dialog; `takeOver`
   operation without deadline; reattach. Proves the request-then-view order
   and the grid read against a real `lf -i` client.
2. **Mobile.** `ServerError.takeOverCost`, `TerminalLink` state and
   `takeOver()`, `TerminalView` state and dialog, tests.
3. **Copy.** Action help, fixtures, release note line, `docs/sessions.md`
   and `docs/surfaces.md` sentence that the apps ask before taking over.
4. **Screenshots** in three themes; Simulator capture.

## Follow-ups (not in this Task)

- Mobile's first screen for such a Session still says "saved, but not
  running" with **Start it**, so the phone takes two taps to reach the
  question. `session.attach` would need to say the client is live elsewhere.
- Fork from the apps ("leave it running, start a new Session").
