# Open questions (3acb5d)

Each lists the assumption the plan takes. All are reversible.

## 1. Detect replacement, or keep Reattach for every unobserved end?

Brief: "detect replacement instead of publishing ended(None, None)".

Plan assumes: no detection. `close: null` means the viewer saw no close frame, and Desktop offers Reattach for it.

Why: both available detectors ask whether the Session has another *running* terminal (`current_terminal_id` in the `session.attach` refusal, `service.rs:1812`; `store.session_terminal`). `lf session restart --prepare` replaces a terminal without starting the next one, so a viewer that missed that close would be told "not replaced" and lose the button again. Retired Sessions have the same gap.

Cost of the plan: a Session that finished while the pane was disconnected shows Reattach; clicking continues its saved provider thread.

If detection is still wanted for sharper copy ("replaced" instead of "ended while disconnected"), it is additive: the attach closure returns the close it can prove, remote reads `current_terminal_id`, local reads the store with the Session back on `Connector::Local`. Roughly 40 more lines across `connection.rs`, `relay.rs`, `conversation.rs`, `server.rs`. The button would not change.

## 2. `unavailable` or `ended` for a failed open (`transport.rs:306`)?

Brief: "report unavailable instead of desktop.ended(None, Some(error))".

Plan assumes: keep `ended` with `close: null`. With question 1's rule it already shows the error and Reattach.

Why not `unavailable`: Desktop treats `unavailable` as "a live relay is waiting for Retry". The relay exits right after a failed open, so today's `ServerConnection` would briefly show **Retry connection** on a dead socket, then replace the error with "Connection status unavailable" or "Terminal disconnected." depending on exit order (`statusUnavailable`, `relayExited`, and the `!exited || next.state == .ended` guard in `readStatus`). Keeping the error needs three Swift lifecycle changes and still leaves the Retry flash unless the wire gains a `retry` key.

Tension held open: `ended` for a terminal that never attached is a loose name. On this socket it works as "the relay's final word".

## 3. Bar copy

Plan assumes: `Session terminal ended while disconnected; reattach to continue.` for both reconnect and first-attach dead ends. On first attach "while disconnected" is loose; a second string keyed on `connected_once` is possible if it reads wrong in the screenshot.

## 4. Staging the unobserved local end in a test

Unverified: that killing the provider while the server is stopped lets the holder record the end so the restarted server answers `Ended` rather than `Waiting`. If the holder needs a server to settle, the test should instead restart the server first and pause the relay (`SIGSTOP`) across stop → kill → start. Implement should probe this before writing the assertion.
