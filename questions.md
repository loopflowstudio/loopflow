# Questions and assumptions (headless kickoff, dad2c0)

## Resolved by kickoff probes

1. **Desktop confirmation presentation (resolved).** `swift/README.md` specifies
   that macOS confirmations use `.sheet` with `SheetSurface()` and
   `LoopflowButtonStyle` (never `.confirmationDialog`, because macOS paints
   Cancel red alongside a `.destructive` button). This matches `EndWorkSheet`
   on Desktop vs `.confirmationDialog` on Mobile (`MobileDeckView`), and lets
   the offscreen screenshot harness render `TakeOverConfirmationSheet` directly
   across Loopflow Dark, Loopflow Light, and Terracotta.

2. **Remote Desktop panes (resolved).** Remote Desktop TUI panes run
   `lf open --machine <m> --session <id> --here` through
   `open/conversation.rs::routed_terminal`, not `transport::open_held_session`.
   Both paths now report through `transport::report_session_open_failed` /
   `connection::Status::session_open_failed`.

3. **Remote Session row action localization (resolved).**
   `ssh::localize_remote_session` replaces `lf resume <id>` inside `/action/help`
   with `lf open --machine <m> --session <id>`. Keeping `SessionAction.help`
   phrased as `"{TAKE_OVER_COST} From a terminal, run lf resume with
   --take-over."` shares `TAKE_OVER_COST` without being rewritten into an
   invalid `lf open ... --take-over` command.

## Assumptions taken (reversible)

4. **"Align Session row action copy" stays on existing surfaces.** No Swift
   view renders `SessionAction`; only `lf session ls` and `--explain` print it.
   The label stays `"Take over"` (matching the confirmation button in both
   apps) and `help` leads with the exact `TAKE_OVER_COST` sentence shown in the
   dialogs.

5. **Desktop consent travels as a `take_over` action on the pane's status
   socket; Mobile's as `session.open(take_over: true)` from the app.**
   Revised at concept review. Kickoff weighed only an app-side
   `session.open` against `--take-over` in pane argv. The pane process is the
   opener that was refused and the socket already carries `Retry` back to it,
   so it takes the consent and reopens itself. Consent still never enters
   cached `WorkSessionDeckStore.attachments` or `lf open`'s flags.

6. **The server refusal is the only trigger.** Row state can be stale in both
   directions and never pre-empts selecting a Session with a modal.

7. **Mobile keeps its initial `notRunning` → **Start it** step** for unshared
   live Sessions (follow-up Task: `session.attach` would need to distinguish a
   live unshared client).

8. **Status reading gains required-nullable `take_over_cost` and the socket
   gains `Action::TakeOver` without a protocol revision.** Protocol 76 already
   requires Desktop and its `lf` binary to update together; documented in
   `release/unreleased/protocol-76-session-open-take-over.md`.

9. **Mobile shows Rust's `RUNNING_ELSEWHERE` sentence** from the refusal's
   `data.summary` rather than a Swift-owned shorter title.

10. **One opener handles confirmation for both Desktop routes.** Both use
    `transport::open_with_confirmation`. Remote `Opening::lock` covers each
    attempt separately, so the sheet cannot hold the lock. A refusal can
    prompt only for the exact Session ID selected by the pane, with both
    summary and cost. The remote status stream now hands off from opener
    to relay just like a local pane.

11. **An open sheet remembers the refusal itself.** `ServerConnection.TakeOver`
    weakly references its connection. Confirming a stale sheet after the
    relay or surface was replaced sends nothing, even if the new connection
    offers the same action for the same address. No surface pool lookup.

12. **A Mobile confirmation belongs to one refusal.** The dialog binds to the
    offer inside `TerminalLink.State.takeOverRequired`. A replacement refusal
    invalidates the previous button even if it has the same copy. Check the
    Session ID as on Desktop and keep malformed refusals on the ordinary
    failure path.

13. **Reconnect checks for a terminal before any new start.** A dropped
    take-over can leave the Session unshared, in which case the existing
    **Start it** step recurs. Updated the Mobile instructions to name that
    step. A new start sends `take_over: false`.

14. **Consent starts with a complete action during the prompt.** The status
    stream discards any partial line read before the pane offered an action.
    Desktop sends each action as one line. A line split across reads during
    the same prompt still works.
