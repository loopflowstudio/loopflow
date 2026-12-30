# Structured close reason on LF_SERVER_STATUS (Task 0bd99c)

Indivisible change, one PR, small (~80 lines plus tests). Desktop flow.

## Problem (observed)

- `rust/loopflow-execution/src/transport/relay.rs:574-600`: a `Tag::Close` frame
  carrying `CloseReason::{Finished, Replaced, Retired}` calls
  `route.status.ended(message)`. All three publish `state: "ended"`, and only
  the prose `message` tells them apart ("Session terminal replaced; reattach by
  Session." / "Session terminal retired; resume when needed." / null).
- `relay.rs:56-60` skips the CLI's auto-reattach when `LF_SERVER_STATUS` is set
  and says "Desktop reopens by Session through its own connection UI". That UI
  doesn't exist yet. `GhosttyTerminalView.connectionAction`
  (`swift/LoopflowMac/Services/Ghostty/GhosttyTerminalView.swift:560`) offers
  nothing on `.ended` except New shell after a shell exits. So a replaced
  Session pane is left with a dead screen and no way forward except Chat or
  Open in….
- PR #2437 (e1593b) added the `Recovery { reattach, newShell }` value and
  Reattach on `.unavailable`. It merged as base `d917867e56`.

## What to build

The reading gets one more key: `close`, the `CloseReason` that ended the
terminal, or `null` whenever the terminal hasn't ended through a Close frame.

```jsonc
{"generation":2,"state":"ended","native_ready":false,
 "message":"Session terminal replaced; reattach by Session.",
 "close":"replaced"}
```

### Rust: `rust/loopflow-execution/src/transport/connection.rs`

```rust
#[derive(Debug, Serialize)]
struct Reading {
    generation: u64,
    state: &'static str,
    native_ready: bool,
    message: Option<String>,
    transition: Option<ProviderTransition>,
    close: Option<CloseReason>,   // new; always serialized (null when absent)
}

impl Status {
    /// Ended through an orderly Close frame, or (None) because the attach
    /// found no owner / the shell exited.
    pub fn ended(&mut self, close: Option<CloseReason>, message: Option<&str>);
}
```

- `relay.rs` Close arm passes `Some(close.reason)`. The `connect()` path for
  `Ok(None)` (no owner left) passes `None`.
- `close` resets to `None` in `connect()` alongside `native_ready = false`, so
  a later generation never carries a stale reason.
- `CloseReason` already derives `Serialize` with snake_case (wire.rs:103). Reuse
  that type and don't add a second enum.

### Swift: `swift/LoopflowMac/Services/ServerConnection.swift`

```swift
struct ServerConnectionReading: Decodable, Equatable {
    enum Close: String, Decodable { case replaced, finished, retired }
    let close: Close?   // required-nullable: decode(Close?.self, forKey: .close)
    /// Ended because the terminal moved or was retired, not because work finished.
    var reopensBySession: Bool { state == .ended && (close == .replaced || close == .retired) }
}
```

- Write a custom `init(from:)` so an absent `close` key fails parsing, per the
  wire-DTO rule. The `relayExited()` synthetic reading passes `close: nil`.
  `relayExited` already keeps an `.ended` reading, so the close reason
  survives the child's exit.

### Swift: `GhosttyTerminalView.connectionAction`

```swift
case .unavailable where serverConnection.canRetry: ("Retry connection", serverConnection.retry)
case .unavailable: recovery.map { ("Reattach", $0.reattach) }
case .ended where connectionReading.reopensBySession: recovery.map { ("Reattach", $0.reattach) }
case .ended where childExited: recovery?.newShell.map { ("New shell", $0) }
```

Reattach shows as soon as the ended reading arrives. It doesn't wait for
`childExited`, because the relay returns right after the Close frame. A
Finished Session (`close == .finished` or `nil`) stays buttonless, and its
label "Session ended." stays selectable and copyable as it is today. Shell
panes get `recovery` with `newShell` set, so a Shell closed by Retired also
offers Reattach. That's right: retiring isn't exiting.

## Demo

In Desktop, open a Session in TUI mode, then move its terminal (a provider
transition or handoff that replaces the attachment). The pane keeps the last
screen. The bar reads "Session terminal replaced; reattach by Session." with a
**Reattach** button. Clicking it opens a fresh viewer on the Session's current
terminal. A Session that finishes shows "Session ended." with no button.

## Verify

- Rust: extend the existing status-reading test in
  `rust/loopflow/tests/transport_tests.rs`, the one near `:2624` that reads
  `status.reading()`. Drive a Close frame for each reason and assert
  `reading["close"]` is `"replaced"`, `"retired"`, `"finished"`, and that a
  connected reading has `close: null`.
  `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests status < /dev/null`
- Wire fixture: add `tests/fixtures/dto/server_connection_reading_ended_replaced.json`.
  Round-trip it in Rust (a serialize test in connection.rs) and in Swift
  (`ServerConnectionTests`, decode the fixture). Also add a Swift test that a
  reading with no `close` key fails to decode.
- Swift: `ServerConnectionTests.Relay.reading(...)` gains a `close: String? = nil`
  parameter, which always writes the key. Extend
  `WorkDesktopTests.sessionTerminalPostConnectReattach`: after the fresh
  viewer, publish `ended` with `close: "replaced"` and expect
  `retryConnection.title == "Reattach"`. Then `ended` with `close: "finished"`
  and expect it hidden, which is the existing assertion with the key added.
  Existing fixtures that hand-write readings
  (`GhosttyTerminalInputTests.swift:31,35`, `DesktopTerminalFixtures.swift:33`)
  gain `"close":null`.
- Screenshots: `uv run python scripts/loopflow-dev.py screenshots` for the
  replaced-Session bar with Reattach, and the finished bar without it.

## Delete — do not maintain

- The `relay.rs:56-60` comment becomes true, so keep the skip. Reword it to
  point at `close` rather than the prose message.
- Swift never matches message prose for replaced/retired. Don't add a fallback
  that parses "replaced" out of `message`.

## Slices (riskiest first)

1. Rust `Reading.close` and `ended(close, message)`, with the transport test.
2. Swift decode (required-nullable), the fixture round-trip, and updated test
   relays.
3. The `connectionAction` arm, the WorkDesktopTests extension, and screenshots.

## Visual Intent

1. Surface: the existing connection bar under the terminal. No new chrome.
2. Hierarchy: the label states why it ended, and one trailing button gives the
   way forward.
3. Control: the existing `retryConnection` NSButton, retitled "Reattach". It
   adds no new control.
4. Quiet state: a Finished Session shows a label only. Healthy panes show no
   bar.

## Open

- See `.lf/scratch/questions.md`.
