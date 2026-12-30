# Open questions & assumptions (3acb5d)

Headless kickoff settled each choice below; all are reversible.

## 1. Detect replacement, or keep Reattach for every unobserved end?

**Brief proposal:** detect replacement instead of publishing `ended(None, None)`.

**Decision:** no detection. `close: null` means the viewer observed no close frame, and Desktop offers **Reattach** for it.

**Why:** both available detectors (`current_terminal_id` in `service.rs:1812`, `store.session_terminal`) only answer whether the Session has another *running* terminal. `lf session restart --prepare` replaces a terminal without starting the next one (`server_close_replaced_reattaches_by_session_then_finished_stops` asserts attach fails until an explicit resume), and retired Sessions have no running terminal either. Detection would hide **Reattach** in both cases and re-introduce a Session ID + store read into `connection.rs` (just removed in #2442) without changing the button.

**Cost:** a Session that finished while disconnected now shows **Reattach**; clicking continues its saved provider thread. Additive later (~40 lines) if sharper "replaced" copy is ever wanted.

## 2. `unavailable` or `ended` for a failed open (`transport.rs:306`)?

**Brief proposal:** report `unavailable` instead of `desktop.ended(None, Some(error))`.

**Decision:** keep `desktop.ended(None, Some(&format!("{error:#}")))`.

**Why:** in `ServerConnection.swift`, `state == .ended` is the sole final-reading sentinel. Publishing `unavailable` on a dying launcher process loses the error in both exit orderings:
- Socket read before Ghostty exit: sets `canRetry = true` (briefly flashing **Retry connection** on a dead socket), then EOF runs `statusUnavailable()` which overwrites the error with `"Connection status unavailable. Input paused."`, then `relayExited()` overwrites it with `"Terminal disconnected."`.
- Ghostty exit before socket read: `relayExited()` sets `exited = true`, then `readStatus` drops the `unavailable` line because `!exited || next.state == .ended` is false.

With question 1's rule, `ended(None, Some(error))` preserves the exact open error in both orderings and immediately shows **Reattach** with zero `ServerConnection.swift` or wire changes.

## 3. Bar copy for unobserved ends (`connected_once`)

**Decision:** branch on existing `Status::connected_once` in `connection.rs`:
- Reconnect (`connected_once == true`): `"Session terminal ended while disconnected; reattach to continue."`
- First attach (`connected_once == false`): `"Session terminal ended; reattach to continue."`

Keeps copy truthful on first-attach dead ends without adding state.

## 4. Resolved probe: staging the unobserved local end in `transport_tests.rs`

**Probed in `registry.rs:adopt()` and `transport_tests.rs:held_ends()`:**
- `held_ends` polls SQLite `held_terminals.ended_at IS NOT NULL`, which is written by the server's `Registry::adopt()` on restart — **not** by the holder while the server is stopped.
- Calling `held_ends` while the server is stopped would hang until timeout.
- Correct sequence: `service.stop()` → `status.wait_for("reconnecting", 1)` → kill provider PID and wait for PID exit (`kill(pid, 0)` → `ESRCH`) → `service.restart(); service.ready();` → `Registry::adopt()` settles the holder's recorded exit before serving `held.sock` (`Answered::Ended`) → `status.wait_for("ended", 1)` with `close == null` and `UNOBSERVED_END` → relay exits → `fixture.held_ends(&terminal)`.

## 5. Resolved probe: reaching `transport.rs:306` in `server_status_open_failure_reports_its_error`

An unknown session ID fails in `ops::session::connect` (`session_not_found`) before reaching `open_held_session`. To exercise `transport.rs:306`, prepare a real Session (`service.prepare_held_session(None)`) with no `claude` binary in `PATH`, then run `lf session resume <session>` with `LF_SERVER_STATUS` set so `open_session` fails on `ServerOperation::SessionOpen`.

## 6. Open (concept review): should an observed finish also offer Reattach?

Assumed **no** (plan as written, matching #2442). Reversible. The alternative — every ended Session pane offers Reattach, as Mobile's **Start it again** does — is under `## Deferred findings` in `plan.md` and question 1 on `.lf/scratch/concept-review.page.html`.

## 7. Deterministic startup error and narrow screenshot

The server can resolve a Machine-installed Claude even when the viewer has a minimal PATH. An invalid interpreter also failed to end the relay in the fixture. The open-failure test uses the existing session_open_failure_answers_once_and_leaves_no_live_terminal setup, placing a file at context-deliveries to get a real SessionOpen failure before attach.

The narrow window shows only the focused pane. showCompanion(.brief) selected Brief and left the TUI unmounted, so the snapshot now focuses the terminal and waits for its TUI control.

## 8. Local end and restart coverage

Desktop needs only the registry answer. Keep the store lookup for callers that need exit details. Use the existing offline exit in held_session_survives_server_restart to check Desktop and CLI against one provider exit. Both viewers passed together.
