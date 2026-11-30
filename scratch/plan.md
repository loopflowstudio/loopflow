# LOO-1134: `macOS on main` goes red on the iOS two-Machine tests

## What failed

`macOS on main` run 46292716917 at `8e7cc155c8` (#2061): `loopflow-ui-test`,
two tests in the Simulator copy of `RemoteTaskWorkspaceTests` (move: "peer
timed out", 146 s; every view: the phone's 15 s `requestDeadline`). Same test
failed 2026-11-25 (run 45609723731). Over 15 main runs the Simulator copy took
30–168 s per test; the macOS sibling took 16–37 s.

## Built

- `5e1f583a16`: `LoopflowMobile` holds the platform-free phone client; phone
  two-Machine tests run on macOS (`MobileRemoteTaskWorkspaceTests.swift`) on
  the shared `TwoMachines` fixture. Simulator copy and
  `scripts/ios_fixture_host.py` deleted. Phone reads use
  `ServerLink.readDeadline` (60 s); served writes have no client deadline.
- `19664e46c7`, `014aab6031`, `a0dcf0649b`: both phone journeys run through
  `TerminalLink` over an injected `TerminalCarrier`, 10 s owner-attach bound.
- `49605c4c10`: `PeerPool::query` gives routed reads 45 s (`READ_TIME`).
- Hosted CI run 46343639137 at `a0dcf0649b`: every job green, including
  `swift-test` and `loopflow-ui-test`. The prior candidate (run 46341913258,
  `23cf447605`) failed `swift-test` on the provider marker `a0dcf0649b` fixed.

## Next pass: one read-vs-effect rule for peer waits

From the concept review at `a0dcf0649b` (`scratch/concept-review.html`).
Decided headless at the review's recommendations (1a, 2a, 3a); marked for
ship-review.

1. **Peer deadlines by operation, not helper** (`rust/loopflow/src/server/peers.rs`,
   `service.rs`, `rust/loopflow-execution/src/machine/client.rs`).
   - Read-like (45 s `READ_TIME`, `Unavailable`, names the peer):
     `PeerPool::query`, a new attach path for `session.attach` /
     `task.shell.attach` (today `PeerPool::terminal` passes `None` = 120 s,
     past the phone's 60 s, so the phone blames the paired laptop),
     `PeerSubscription::open`'s subscribe ack (today 120 s and raw
     "deadline has elapsed"; wrap in `unavailable_on(machine, …)`), and
     `Connection::fetch_peer` (today `None`).
   - Effectful (120 s `ANSWER`, `OutcomeUnknown` on a lost pipe):
     saves and `session.continue`, `task.shell.start`, `task.shell.close`.
     `task.shell.close` passes `request_id: None` (`service.rs` ~1622), so a
     lost pipe is tagged `Unavailable` today; classify by operation.
   - Pass `until: Option<Instant>` per exchange into `Connection::request_as`
     / `fetch_peer`; delete `Connection.until` / `set_deadline` mutation on
     pooled connections.
   - Unit tests in `peers.rs`: a stalled attach and a stalled watch open each
     name the peer under 60 s. Break the bound in your head: both fail.
   - Docs: `rust/loopflow/src/server/README.md` ~1290–1299 says every client
     gives `session.attach` 10 s and terminal requests keep 120 s; rewrite to
     the read/effect rule.
   - Alternative passed over (1b): ship with only Files/Changes bounded and
     file attach + watch as a follow-up. Passed over because the phone's
     Session/Shell open is the journey this Task fixed, and it still blames
     the wrong Machine.
2. **CI selection** (`scripts/macos_inputs.py`): add
   `rust/loopflow-execution/src/machine/client.rs` and `.../machine/ssh.rs` to
   `_SWIFT_TEST_INPUTS`, one row in `python/tests/test_macos_inputs.py`.
3. **Try again on Not started** (`swift/LoopflowiOS/TerminalView.swift:72`):
   call `link.open()`, and drop `.notStarted` from `TerminalLink.canStart`
   (`swift/LoopflowMobile/TerminalLink.swift:81`). On a Session it re-checks
   instead of calling `session.continue`; a Shell still auto-starts once.
   Alternative (2b, keep `start()`) passed over: it launches a provider on a
   retry.

Checks: `cargo test -p loopflow --lib server::peers::`, the focused macOS
inputs pytest, a Swift build of `LoopflowiOS`. CI's `swift-test` covers the
two-Machine journeys; the pass teaches whether the attach split changes the
journeys' timing.

## Deferred findings

- **`MachineSocket` back into `LoopflowiOS`** (review 3a). Move
  `MachineSocket` and `ServerEndpoint.machine(_:)` to `swift/LoopflowiOS/`;
  `RemoteMobileClient`'s opener becomes `(String) async throws -> any
  TerminalCarrier` (drops the `https://laptop.invalid` test URL and
  `#if targetEnvironment(simulator)` / `platform: "ios"` from
  `LoopflowMobile`). Give `UnixTerminalCarrier.open` the 10 s handshake bound
  and `ServerError` decoding. One file move, two call sites. Its own Task.
- **Server logs on two-Machine failure**. `TwoMachines.swift:12` deletes both
  `logs/lf.log` in `defer { world.remove() }` even when a test throws. Copy
  them to an env-named dir under `$RUNNER_TEMP/swift-tests/` on failure plus
  the env var in `macos.yml`; ~30 lines. Its own Task.
- **Debug `lf` takes 5–10 s to open a new store** (1.8 s release); every
  fixture pays it.
- **Desktop Changes omitted `notes.txt`** on main run 45525621179:
  [LOO-1135](https://linear.app/loopflow/issue/LOO-1135/make-the-desktop-remote-changes-assertion-deterministic).

## Done when

`macOS on main` passes on the merge commit (`last-green` names it), the phone
two-Machine tests drive `TerminalLink` over two real servers in `swift-test`,
and a stalled connected peer is named before the client's 60 s for reads,
attaches and watch opens.
