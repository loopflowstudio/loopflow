# dd771e — Mobile offers Take over on first open

Indivisible change, one PR: the server answer, the CLI fallback and the Mobile
arm must move together behind one protocol revision.

## Problem (observed at 89fa15ce1c)

Opening a Session whose provider runs unshared in someone's terminal (`lf -i`)
from Loopflow Mobile takes two steps and the first one lies:

1. `TerminalLink.open()` sends `session.attach`. `attach_here`
   (`rust/loopflow/src/server/service.rs:1761`) only consults the held-terminal
   registry, finds nothing, and answers `not_found {session}`.
2. `RemoteMobileClient.ticket` maps that to `SessionNotRunning`; the phone
   shows "The Session is saved, but not running." with **Start it**.
3. Tapping it sends `session.open take_over:false`; `admit_resume` refuses with
   `conflict {reason: take_over_required, session_id, summary, cost}`, and only
   now the phone shows "This Session is running in another terminal." with
   **Take over…**.

The Session is running. "Not running" is wrong, and **Start it** names an
action that cannot happen.

## Desired experience

Open the Session on the phone: the first thing shown is "This Session is
running in another terminal." with **Take over…**. The confirmation dialog and
its cost sentence are unchanged. A saved Session with no live client still
shows "saved, but not running" / **Start it**.

## What to build

### Server: `session.attach` names the live unshared client

Only the by-Session arm with nothing held and nothing pending changes
(`(None, None, None)` in `attach_here`). Before answering `not_found`, read
the Session's summary and, when `resume_intent(&summary) == TakeOver`, answer
the same refusal `session.open` gives — `take_over_required(id)`, byte for
byte. One concept, one error: no new reason, no new DTO.

In `loopflow-execution/src/ops/session.rs`:

```rust
/// The refusal `session.open` gives without `take_over`, as a reading:
/// nothing is admitted, settled or started.
pub fn unshared_client_refusal(store: &SqliteStore, id: &str)
    -> Result<Option<crate::engine::Error>>
```

It uses `session_projection::session_summary` + `resume_intent`, the rule
`admit_resume` already applies, so the two cannot drift. An unknown Session
is `None`.

`attach_here` reaches the store the way other served reads in `service.rs` do
(`with_machine_store(reservation, open_read_only_validated, …)`), so the arm
moves off the connection's executor. Outcomes:

| Registry | Store reading | Answer |
|---|---|---|
| held / pending / `terminal_id` given | not read | unchanged |
| nothing | live or unknown-liveness client | `conflict take_over_required` |
| nothing | no client, or Session unknown | `not_found {session}` (unchanged) |
| nothing | store absent | `not_found {session}` (unchanged) |
| nothing | store present, read fails | `unavailable` — a failed read is unknown, never "not running" |

Attaching still never starts a provider and never stops one.

The attach reading and open's admission may disagree across a race; both
directions are benign. Attach says not-found but open refuses: today's two
steps. Attach says take-over but the client has since exited: the confirmed
`session.open take_over:true` simply opens.

A Session on another Machine: `Peer::attach` forwards the peer's refusal
as-is (as `session.open`'s conflict already travels). Pin it in a test.

### CLI: a take-over refusal from attach still goes to open

`routed_terminal` (`rust/loopflow/src/lf/commands/open/conversation.rs:346`)
falls through to `open()` only on `not_found {session}`. Add
`is_take_over_required(&error)` to that guard: `session.open` under the launch
lock stays the one admission, so `lf resume --take-over` and Desktop's
`LF_SERVER_STATUS` pane behave exactly as now. Without this,
`--take-over` would stop at attach and never take over.

### Mobile: `TerminalLink.open()` gains the take-over arm

`RemoteMobileClient.ticket` is untouched: the conflict passes through as
`ServerError`. In `TerminalLink`:

```swift
/// The offer a take-over refusal for this link's Session carries.
private func offer(in refusal: ServerError) -> TakeOver?
```

`open()` catches a definite `ServerError` refusal, sets
`.takeOverRequired(offer)` when it carries one, else fails as before.
`begin()` uses the same helper; its arm stays, for a client that appears
between attach and open and for a repeated refusal after confirming.
`TerminalView` already renders `.takeOverRequired`; no view changes.

Reconnect from `.disconnected` and a retried expired ticket go through the
same `open()` and reach the offer too.

### Protocol revision 83

`REVISION`/`MIN_REVISION` 82 → 83 (next free number at implementation time),
Swift mirror in `ServerProtocol.swift`, handshake fixtures, `docs/server.md`,
the `SessionAttach` doc comment in `wire.rs` ("a Session no terminal runs is
`not_found`" gains the conflict case), and
`release/unreleased/protocol-83-session-attach-take-over.md`. The bump is
needed because an older CLI against a new server would lose `--take-over`,
and an older phone would show the refusal as "Disconnected".

## Demo

On a Machine, run `lf -i` in a terminal. On the phone, open that Session.
First screen: "This Session is running in another terminal." / **Take over…**.
Confirm; the terminal on the Machine reports its client stopped and the phone
goes live. No "Start it" appears at any point.

## Visual Intent

- **Chrome budget.** None added or removed; the terminal notice overlay keeps
  its single `StateView` with one accent button.
- **Hierarchy.** Unchanged: summary sentence over one action. The change is
  which existing notice appears first.
- **Surfaces and themes.** Reuses `StateView`, `LoopflowButtonStyle(.accent)`
  and the system `confirmationDialog`; no new primitive, no color.
- **Visual verification.** `testTakeOverConfirmationAcrossThemes` keeps
  producing `terminal-take-over-*` and `terminal-confirm-take-over-*` for
  Loopflow Dark, Loopflow Light and Terracotta, now reached without a tap;
  inspect all six PNGs — they should match the current ones.

## Verify (headless)

- `cargo test -p loopflow --test transport_tests confirm_unshared_pty`: before
  the implicit `session.open`, `session_ticket(&id, None, None, None)` fails
  with the identical `conflict` data, the attachment is unchanged and the
  original PID is alive; `lf resume <id> --take-over` still takes over.
- `cargo test -p loopflow --test machine_commands remote_pane_waits_for_take_over_and_reports_a_failed_stop`:
  attach through the peer returns the same refusal (launcher admitted, no
  provider PID yet); the pane reading is unchanged.
- A Session with saved history and no client still answers `not_found
  {session}` (existing `session_ticket` tests stay green).
- `SessionTerminalTests`: the fake server gains `refuseSessionAttaches`, fed
  `error_take_over_required`. `fit` → state reaches `.takeOverRequired` with
  `sessionOpens == []`; confirming sends exactly one open with
  `take_over: true`. `testTakeOverIsConsumedEvenOnRefusalOrUnknownOutcome`
  keeps the open-refusal path.
- `rust/loopflow-execution/tests/fixtures/dto/server/error_take_over_required.json`
  already pins the shape for both languages; no new fixture.

## Delete — do not maintain

- The `try await Self.until { link.state == .notRunning }; await link.start()`
  preamble in `testTakeOverConfirmationAcrossThemes`: the offer arrives on
  open.
- Nothing else retires. `.notRunning`, `SessionNotRunning` and **Start it**
  survive for a saved Session with no client.

## Slices (riskiest first)

1. `unshared_client_refusal` + `attach_here` arm + CLI fallthrough, with the
   two Rust tests. Risk: the summary reading must refuse wherever open does
   (launcher claimed with no PID); the remote-pane test settles it.
2. `TerminalLink.open()` arm, fake-server attach refusals, test updates,
   Simulator captures inspected.
3. Revision 83, fixtures, docs, release note.

## Constraints

- Process liveness in the served read comes through `session_projection`
  (the path `session.show` uses), not a fresh probe in `service.rs`.
- No settling or attachment writes from attach; `unsettled_session_agent`
  stays open's business.
- Copy lives once in Rust (`RUNNING_ELSEWHERE`, `TAKE_OVER_COST`) and travels
  on the wire; Swift adds no strings.
