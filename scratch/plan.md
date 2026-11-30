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

## Terminal journeys and routed reads

`19664e46c7` runs both phone journeys through `TerminalLink` and gives owner attachment 10 s. `49605c4c10` shares a 45 s deadline across a routed read, keeping 120 s for save and terminal answers.

- A stalled read on a reused connection named `Fixture Mini` in 45.27 s. The headless
  CI filter ran both phone and both Desktop journeys in 122.33 s with the
  rebuilt `lf`. Removing `startsShell = false` after attachment made the move
  test fail with `.opening` in place of `.ended`. The assignment was restored
  before the passing run.
- The iOS app built and all seven `MachinePairingTests` passed on a disposable
  Simulator, including the Keychain round trip.

## Hosted CI

- Run [46334598645](https://github.com/loopflowstudio/loopflow/actions/runs/46334598645) compiled the first scratch-cleared candidate and found the pipe test still used a duration. `e2542d00ff` moved its assertion to an absolute deadline. The focused pipe test passed locally.
- Run [46335228883](https://github.com/loopflowstudio/loopflow/actions/runs/46335228883) passed `loopflow-ui-test`, Rust lint and all eight Rust partitions. Both Desktop journeys and the phone move passed. The phone's owning-Machine journey reported “Timed out: the prepared Session offers to continue live”. Mini's recovery watcher had already opened the prepared Session.
- `014aab603` opens and cleanly quits the primary Session on mini before the phone continues it. The focused phone journey passed in 19.38 seconds. Verify `swift-test` on the new scratch-cleared candidate, including the two-Machine step under its six-minute PR timeout.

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
- **Desktop Changes omitted `notes.txt`** on main run 45525621179. Tracked in
  [LOO-1135](https://linear.app/loopflow/issue/LOO-1135/make-the-desktop-remote-changes-assertion-deterministic).

## Done when

`macOS on main` passes on the merge commit (`last-green` names it), the phone
two-Machine tests drive `TerminalLink` over two real servers in `swift-test`,
and a stalled connected peer is reported by name before the client's 60 s.
