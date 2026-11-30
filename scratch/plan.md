# LOO-1134: `macOS on main` goes red on the iOS two-Machine tests

## What failed

`macOS on main` run 46292716917 at `8e7cc155c8` (#2061): `loopflow-ui-test`,
"Test the iOS app on Simulator", two tests in the Simulator copy of
`RemoteTaskWorkspaceTests` (move: `lf task move` "peer timed out", 146 s;
every view: the phone's 15 s `requestDeadline`). #2061 did not cause it (same
test failed 2026-11-25, run 45609723731). Over 15 main runs the Simulator copy
took 30–168 s per test; the macOS sibling on the same runner class took 16–37 s.

## Built (5e1f583a16, 917ffb57c1)

- `LoopflowMobile` library target holds the platform-free phone client; the
  phone's two-Machine tests run on macOS in
  `swift/LoopflowTests/MobileRemoteTaskWorkspaceTests.swift` on the shared
  `TwoMachines` fixture. `scripts/ios_fixture_host.py`, the Simulator copy and
  `test_ios.py`'s `lf` build are deleted.
- Phone reads use `ServerLink.readDeadline` (60 s); served writes have no
  client deadline.
- Local run: headless filter ran both phone journeys (21.9 s, 12.5 s), both
  Desktop journeys and the write-deadline regression in 65.1 s; Simulator ran
  21 `MobileTaskCreationTests` green; focused Python checks 41/41.
- PR #2063 at `6cb755c186`: only `macos-inputs` and `scratch-clear` ran; every
  other check reported skipped. CI has not yet run `swift-test` or
  `loopflow-ui-test` on this branch.

## Next pass: real terminal controller in the phone tests (concept review f1–f3)

Choices made headless, for `ship-review`:

1. **Terminals go through an injected carrier** (review 1a). Add a small
   `TerminalCarrier` protocol (`sendBytes`, `receiveBytes`, `close`,
   `keepAlive`, default no-op) in `LoopflowMobile`; `MachineSocket` conforms.
   `RemoteMobileClient` takes a terminal opener beside its `ServerEndpoint`,
   defaulting to `MachineSocket.terminal`
   (`RemoteMobileClient.swift:91` today hardcodes it). `RemoteAttachment`
   holds any carrier and owns its attach bound at 10 s, matching
   `ServerLink.handshake` (today `connection.deadline(seconds: 5)`, line 296).
   Replace the test's 68-line POSIX `TerminalConnection` with a Unix carrier so
   both tests drive `TerminalLink` + `RemoteAttachment`: auto-start, Session
   continue, `send`, and after the move `.ended` → `start()` → live on mini.
   The move test must fail if `startsShell = false` (`TerminalLink.swift:113`)
   breaks. Passed over: shipping with `TerminalConnection` (1b), which leaves
   the phone's live terminal path uncovered across Machines.
2. **Forwarded reads get a bound below clients' 60 s** (review 2a). Bound
   `PeerPool::query` (routed reads only) at 45 s, keeping 120 s
   (`client::ANSWER`) for save and terminal, so a connected-but-stalled peer
   answers with its own name and Desktop/phone don't blame the local Mac and
   drop the link after `ServerLink.stalledReads`. Fix
   `rust/loopflow/src/server/README.md:1294` ("20-second peer bound" is
   `ssh::request`'s one-shot probe, `machine/ssh.rs:91`) to state 10 s connect,
   45 s routed read, 120 s peer answer for writes, 20 s one-shot probe.
   Passed over: README-only fix (2b) — leaves the 60 s/120 s inversion; raising
   client deadlines past 120 s — a stalled local server would hang UI reads.
   Needs one focused Rust test that a stalled peer read errors naming the
   Machine before 60 s (use a paused/ignoring stand-in, not a wall-clock race).
3. **Small fixes.** `SWIFT_MACHINE_TESTS` in `.github/workflows/macos.yml:32`
   names both suites (`RemoteTaskWorkspaceTests|MobileRemoteTaskWorkspaceTests`);
   drop the unused `= 15` default on `MachineSocket.deadline(seconds:)`
   (`MachineConnection.swift:74`); rename `swift/LoopflowiOS/SavedMachine.swift`
   to `MachineKeychain.swift` (update `swift/LoopflowiOS/README.md` if it names it).

Checks: `scripts/test_desktop.sh --filter RemoteTaskWorkspaceTests`; the iOS
app builds (`uv run python scripts/test_ios.py` with one `-only-testing`
class); focused `cargo test` for the peer read bound.

This pass teaches whether `TerminalLink`'s post-move state machine holds over
two real servers, and whether a 45 s routed-read bound fits every current
routed read (any legitimately slower read surfaces here).

## Then: CI pass

Push; get `swift-test` (machines step, inside its 6-minute PR timeout),
`loopflow-ui-test` and `rust-test` to run on #2063 and fix what they show. Find
out why every other check reported skipped at `6cb755c186`. Any flake in a
touched suite is fixed here or filed as its own Task, never waived.

## Docs

Updated already: `scripts/testing.md`, `.github/CI.md`,
`swift/LoopflowiOS/README.md`, `swift/README.md`,
`rust/loopflow/src/server/README.md`. Next pass corrects
`server/README.md:1294` (item 2).

## Deferred findings

- **`MachineSocket` back into `LoopflowiOS`** (review f4, 3a). After item 1,
  `MachineSocket` and `ServerEndpoint.machine(_:)` are the only reason
  `#if targetEnvironment(simulator)` / `platform: "ios"` sit in
  `LoopflowMobile`. Move them to `swift/LoopflowiOS/`, pass the endpoint and
  terminal opener from `MachineConnectionView`; one file move, two call sites.
  Its own Task.
- **Server logs on two-Machine failure** (review f5). `TwoMachines.swift`
  deletes both `logs/lf.log` in `defer { world.remove() }` even when a test
  throws. Copy them to an env-named artifact dir (e.g.
  `$RUNNER_TEMP/swift-tests/machines/`) on failure, plus the env var in
  `macos.yml`; ~30 lines. Its own Task.
- **Debug `lf` takes 5–10 s to open a new store** (1.8 s release); shared by
  every fixture.
- **The macOS sibling's one failure** (run 45525621179, 2026-11-25,
  `notes.txt` missing from Changes) on the commit that added it; fourteen
  green runs since. If it recurs in the CI pass it is a flake to fix or file.

## Done when

`macOS on main` passes on the merge commit (`last-green` names it), the phone
two-Machine tests drive `TerminalLink` over two real servers in `swift-test`,
and a stalled connected peer is reported by name before the client's 60 s.
