# Keep Reattach when a Session terminal's end went unobserved (Task 3acb5d)

Indivisible change, one PR on the `desktop` flow. About 25 production lines (Rust ~15, Swift ~3, docs ~4) plus tests and one snapshot scene.

## Problem

A Desktop Session pane hides **Reattach** in three cases where the Session can still be joined:

1. **Remote terminal gone on reconnect.** The laptop slept; the Session's terminal was replaced, retired, or ended meanwhile. `Tag::Close` never arrived. The reconnect ticket for the old terminal is refused, the attach closure returns `Ok(None)`, and `connection.rs:322` publishes `ended`, `close: null`, no message. The pane reads "Session ended." with no button.
2. **Local terminal gone on reconnect.** `registry::connect` gets the entrance's `Ended` answer as an error, so `Connector::Local` retries eight times (~13 s) and lands on "Session unavailable … Retry connection". Retry asks the same dead terminal again.
3. **Open failed before attach.** `open_held_session` (`transport.rs:306`) publishes `ended`, `close: null`, with the error as the message. Error shown, no button.

## Product model

The pane knows one of two things about a terminal that is gone:

- **The terminal said why.** A close frame arrived: `replaced`, `retired`, or `finished`. Only `finished` earns the quiet, buttonless bar.
- **Nobody said why.** `close` is `null`. The viewer did not see the end, so it cannot claim the Session finished. Reattach stays.

Reattach is `lf session resume <session>` locally and `lf open --machine <m> --session <s> --here` remotely. It joins a running replacement, starts a prepared one, resumes a retired Session, or continues a finished one's saved thread. It is the right action for every unobserved end, so the pane does not need to work out which one happened.

On the wire `close: null` already means "no close frame observed". The change is that Desktop stops reading null as finished.

### Why not detect replacement

The brief proposes detecting replacement on reconnect. Two detectors exist and both have a hole:

- The server's `session.attach` refusal already carries `current_terminal_id` (`service.rs:1812`), and the store has `session_terminal(session)`. Both answer "does the Session have another *running* terminal".
- `lf session restart --prepare` replaces the terminal without starting the next one (`server_close_replaced_reattaches_by_session_then_finished_stops` asserts attach fails until an explicit resume). A viewer that missed that close would detect "not replaced" and hide Reattach again.

Detection would also put the Session back on `Connector::Local` and a store read back in the reconnect path, both removed in #2442. It would buy sharper bar copy for some replacements and the same button. Left out; see questions.

## What to build

### Rust (`rust/loopflow-execution/src/transport/`)

`connection.rs`

- `Connector::Local::attach`: turn the entrance's ended refusal into the existing "owner is gone" answer.

  ```rust
  Self::Local(terminal) => match super::registry::connect(terminal) {
      // The server answered: no live or pending holder. Retrying cannot help.
      Err(error) if error.downcast_ref::<crate::engine::Error>()
          .is_some_and(|e| e.code == crate::engine::ErrorCode::NotFound) => Ok(None),
      result => result.map(Some),
  },
  ```

  `registry::Waiting`, `OtherRevision`, and a missing server stay errors and keep the retry loop. This matches `reconnect_held`, which already treats an `engine::Error` as final for CLI views.
- `connect()`, `Ok(None)` arm (line 322): publish a message for Sessions.

  ```rust
  Ok(None) => {
      self.ended(None, Some(if connector.shell() { "Shell ended" } else { UNOBSERVED_END }));
      return Ok(None);
  }
  ```

  `const UNOBSERVED_END: &str = "Session terminal ended while disconnected; reattach to continue.";`

`transport.rs:306` keeps `desktop.ended(None, Some(&format!("{error:#}")))`. Under the new Desktop rule it shows the error and **Reattach**. The brief asks for `unavailable` here; see questions for why this draft does not.

No wire change: `Reading`, `State`, `CloseReason`, and the DTO fixture stay as they are.

### Swift (`swift/LoopflowMac/Services/Ghostty/GhosttyTerminalView.swift`)

`GhosttyMetalView.connectionAction` becomes "Reattach unless the terminal said finished":

```swift
switch (connectionReading.state, connectionReading.close) {
case (.unavailable, _) where serverConnection.canRetry: ("Retry connection", serverConnection.retry)
case (.ended, _) where isShellPane: childExited ? recovery?.newShell.map { ("New shell", $0) } : nil
case (.ended, .finished): nil
case (.unavailable, _), (.ended, _): recovery.map { ("Reattach", $0.reattach) }
default: nil
}
```

Shell panes are matched first and never see Reattach. `recovery` is still `nil` when the Session cannot open a terminal, so no button appears there. `ServerConnection.swift` is untouched.

### Docs (`docs/sessions.md`, message table near line 657)

- Add: **Session terminal ended while disconnected; reattach to continue.** → Click **Reattach** to rejoin or resume the Session.
- Add: an error opening the Session (the bar shows the error) → Click **Reattach** to try again.
- **Session unavailable** row stays: it now means the server or holder could not be reached, not that the terminal is gone.

## What a person sees

| Situation | Before | After |
|---|---|---|
| Laptop wakes; remote Session terminal was replaced, retired, or ended | "Session ended." no button | "Session terminal ended while disconnected; reattach to continue." **Reattach** |
| Local server restarts; Session terminal is gone | ~13 s of "Reconnecting…", then "Session unavailable …" **Retry connection** | Same message as above, immediately, **Reattach** |
| `lf session resume` fails to open in a pane | Error text, no button | Error text, **Reattach** |
| Close frame `finished` | "Session ended." no button | unchanged |
| Close frame `replaced` / `retired` | message + **Reattach** | unchanged |
| Shell pane, any end | "Shell ended" + **New shell** | unchanged |

Behavior change to name in the PR: a Session that really finished while the pane was disconnected now offers Reattach, and clicking it continues the saved provider thread, as `lf resume` does anywhere.

## Demo

1. Open a Session in Desktop TUI mode against a Machine server.
2. Stop the server (`lf server stop`); the bar shows "Reconnecting…".
3. End the Session's terminal while the pane is cut off (kill the provider PID), then start the server.
4. The bar shows the new message with **Reattach**; the last screen stays selectable. Clicking it opens a fresh viewer on the Session.

## Verify

Rust, in `rust/loopflow/tests/transport_tests.rs`, modeled on `desktop_shell_reconnect_keeps_the_same_process_and_reports_exit` (`ServerProof::stop` / `restart`, `status.wait_for`):

- `server_status_unobserved_local_end_stops_retrying`: attach with `fixture.desktop_session`, stop the server, wait for `reconnecting`, kill the provider and wait for `held_ends`, restart the server. Expect `status.wait_for("ended", …)` with `close == null` and the `UNOBSERVED_END` message, never `unavailable`, and the relay exits.
- `server_status_open_failure_reports_its_error`: run `lf session resume <unknown-or-unopenable session>` with `LF_SERVER_STATUS` set. Expect `ended`, `close == null`, message containing the open error.
- The remote arm shares `connect()`'s `Ok(None)` path; `routed_titles_follow_renames_and_keep_the_return_command` already passes `|| Ok(None)` and can assert the message if it reaches a reconnect, otherwise the local test covers the arm.

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests server_status_ < /dev/null
```

Swift:

- `WorkDesktopTests/sessionTerminalPostConnectReattach`: add `.ended(nil)` to the losses expecting **Reattach**; keep `.ended(.finished)` buttonless. If a case there currently expects no button for `nil`, flip it.
- `WorkShellDockTests/shellKeepsItsScreenUntilExplicitReplacement`: unchanged, must still pass (Shell with `close: nil` → **New shell**).
- `OffscreenSnapshotHarnessTests`: add scene `.disconnectedEndTUI` (`"disconnected-end-tui"`) through `connectionSnapshot` with `close: nil`, the new message, and "Reattach".

```bash
swift test --disable-sandbox --package-path swift --filter 'WorkDesktopTests/sessionTerminalPostConnectReattach|WorkShellDockTests/shellKeepsItsScreenUntilExplicitReplacement|ServerConnectionTests'
uv run python scripts/loopflow-dev.py screenshots
```

Inspect `disconnected-end-tui` in Loopflow Dark, Loopflow Light, and Terracotta: the 64-character message and **Reattach** both fit at the wide size, and the label truncates before the button at the narrow one.

## Visual Intent

- **Chrome budget.** Zero new chrome. The existing 36 pt connection bar and its one trailing button, retitled by the existing rule.
- **Hierarchy.** The retained terminal screen stays dominant. The bar says what happened in one line; the single action sits beside it.
- **Surfaces and themes.** Same `theme.terminal.background` bar and native label and button as the replaced and retired bars. Healthy panes show nothing.
- **Visual verification.** One new snapshot scene, inspected in three themes for clipping of the longer message.

## Constraints

- `lf` never restarts a provider on reconnect; only the Reattach click does.
- Desktop never reads `message` text to decide an action. The action comes from `(state, close)` and pane kind only.
- No store read and no Session identity on the reconnect path.

## Delete — do not maintain

- The eight-attempt retry on a terminal the server reported ended (falls out of the `Connector::Local` change; no code to keep).
- Any test expectation that `ended` with `close: null` on a Session pane hides the button.
- Nothing else is retired. `current_terminal_id` in the `session.attach` refusal stays unread, as it is today.

## Slices (one PR, riskiest first)

1. Rust `Connector::Local` dead end plus the local server-restart test. This is the timing-sensitive part.
2. Swift `connectionAction` rule, `WorkDesktopTests` case, snapshot scene, screenshots.
3. `connect()` message, open-failure test, docs rows.

## Placement

Wave `flow`, under LOO-1270, as filed. No follow-up Tasks are needed unless a question below is answered the other way.
