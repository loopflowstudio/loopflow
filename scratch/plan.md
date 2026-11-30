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
- `a99d5f74f5`: routed reads, terminal tickets, watch opens and bulk fetches
  name a stalled peer within 45 s; saves and terminal effects keep the 120 s
  answer limit and report a lost reply as outcome unknown. The caller's
  deadline travels with each exchange, including the existing CLI and plan
  hub deadlines.
- `0523ccb581`: changes to the SSH and Machine client paths select
  `swift-test`.
- `39c587729d`: Try again reopens the same terminal link. A shell whose first
  start was refused for lack of a checkout can still start on the next open.
- `587cebdd45`: the routed workspace integration test caught macOS returning
  `EINVAL` while setting a write timeout on a closed SSH socket. Mapping that
  error to a broken pipe restores the pooled read after a peer restart. The
  integration test and the lost shell-close reply test passed with the fix.

- `6b6ab0e5b`: Reconnect retries the first phone shell start until confirmed.
  Both phone journeys passed locally in 105 s against the pre-pass `lf`.
- `48fcb2441`: the plan hub, Task status and steer carry their SSH deadlines
  through `Connection` methods. A stalled watch handshake names the Machine
  and missed 10 s welcome. The six client tests, welcome test, four Machine
  integration tests and four documentation checks passed locally.

Concept review at `d8027f9838`: first-shell recovery and single-use CLI
deadlines aligned; no implementation work left on this Task. Its two open
items are the first two deferred findings below.

## Before shipping

Ship-review can start with `scratch/tour.yaml`. Run `swift-test` on the
published candidate to check the two-Machine timing and shell retry together
with the current `lf`. The four earlier peer tests, the macOS input classifier,
the Swift multiplatform check and the LoopflowiOS Simulator build passed locally.

## Deferred findings

- **`MachineSocket` back into `LoopflowiOS`** (reviews at `a0dcf0649b` 3a
  and `5d4716950c` 1a). Move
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
