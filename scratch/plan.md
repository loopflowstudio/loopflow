# LOO-1134: `macOS on main` goes red on the iOS two-Machine tests

## What is failing

One post-merge check is red: `macOS on main`, run 46292716917 at `8e7cc155c8`
(#2061). `CI`, `Packages (main)` and `Notarization check` are green on the same
commit. `last-green` stays at `ef2e7c8d3c`.

The red job is `macos / loopflow-ui-test`, step "Test the iOS app on
Simulator". 55 of 57 tests pass. The two that fail are both in
`swift/LoopflowiOSTests/RemoteTaskWorkspaceTests.swift`:

- `testAMoveIsFollowedAndAnOldShellAsksForANewOne`, 146 s: `lf task move … --machine mini`
  exited 1 with "mini cannot receive it; nothing was sent / Machine command
  unavailable: peer timed out: deadline has elapsed" (the 20 s peer request
  bound, `rust/loopflow-execution/src/machine/ssh.rs:98`).
- `testEveryViewOpensOnTheOwningMachine`, 100 s: "Loopflow server did not
  answer in time" (`ServerLink.unanswered`): the phone's 15 s
  `RemoteMobileClient.requestDeadline`.

## Findings

**#2061 did not cause it.** Its Rust diff changes a held terminal's
`TERM_PROGRAM` and `file_snapshot`'s directory answer; neither runs in
`task move`'s peer check. The same test failed on 2026-11-25 (run 45609723731,
"machine \"mini\": unreachable"). Nothing to revert.

**The tests are slow only inside the Simulator job.** Durations over the 15
main runs that ran them (seconds, pass unless marked):

| test | fast runs | slow runs |
| --- | --- | --- |
| move | 49 50 52 53 54 64 76 | 98 108 111(fail) 126 127 142 146(fail) 168 |
| every view | 30 38 39 46 62 63 65 69 | 100(fail) 100 104 113 123 131 132 157 |

The macOS sibling (`swift/LoopflowTests/RemoteTaskWorkspaceTests.swift`, job
`swift-test`, step "Run headless two-Machine tests") drives the same two debug
servers and stand-in `ssh` on the same `macos-26` runner class in 16–37 s, and
passed in the run where the iOS one failed.

**The iOS copy uses nothing iOS** (concept review, checked against the code).
It imports `Foundation`, `Loopflow`, `XCTest` and `@testable LoopflowiOS`; it
talks to the laptop server through its own `UnixCarrier` and
`TerminalConnection`, not `MachineSocket` or the Ghostty surface. Every `lf`
call goes through `scripts/ios_fixture_host.py` (a Python Unix-socket process
spawner, because the Simulator can't run `lf`), `test_ios.py` builds `lf` a
second time, and the fixture opens both stores cold with
`lf desktop portfolio --json` (5–10 s each in debug, measured here) while an
unbooted Simulator starts on a 3-vCPU runner. It is in the Simulator only
because the types it tests (`RemoteMobileClient`, `TaskFilesTree`,
`TerminalLink`, `RemoteTaskObservation`) live in the iOS app target.

**The plan's candidate 2 was wrong.** The 146 s move failure is at
`lf task move` (line 134), before mini's stand-in provider (`read -t 60`)
starts. Which step held the extra time on CI stays unmeasured; with the test
out of the Simulator it stops mattering.

**The phone's deadline is below the server's.** `RemoteMobileClient.requestDeadline`
is 15 s (`swift/LoopflowiOS/RemoteMobileClient.swift:14`). The server's peer
request bound is 20 s, Desktop's `ServerClient.readDeadline` is 60 s
(`swift/LoopflowMac/Services/ServerClient.swift:12`). On a slow or dead peer
the phone reports "Loopflow server did not answer in time" before the laptop
can say "mini: unreachable". `RegistryQuery.served(deadline:)`
(`swift/Loopflow/Services/ServerLink.swift:502`) applies the same deadline to
writes, against `ServerLink`'s rule that a write waits rather than leaving its
outcome unknown (`RemoteMobileClient.swift:122` already follows it elsewhere).
This is a real-phone bug, not only a CI one.

## Outcome

`macOS on main` is green on every push, the phone's two-Machine tests run on
macOS beside Desktop's in well under a minute each, and a phone reaching a
slow Machine hears that Machine's error instead of a client timeout.

## Design

Choices made in a headless run, for `ship-review` to surface:

- *Move the phone's two-Machine tests to macOS* (concept review 1a). Passed
  over: keeping them in the Simulator and instrumenting `ios_fixture_host.py`
  (the old plan), which keeps the sidecar, the second `lf` build and the
  contention; deleting the tests, which drops the only cover for the phone
  reaching a Task on another Machine.
- *A separate `LoopflowMobile` library target* (2a). Passed over: putting the
  files in `swift/Loopflow/Mobile/`, which has no new target but lets
  `LoopflowMac` see phone-only types beside its own `ServerClient` and
  `TaskFilesStore`.
- *Match Desktop's deadlines* (3a): 60 s for phone reads, no client deadline on
  writes. Passed over: raising the 20 s peer bound in `ssh.rs` (that is what a
  person waits on a dead Machine).

**`LoopflowMobile`.** A multiplatform library target in `swift/Package.swift`
(macOS and iOS), depending on `Loopflow`, linked by the iOS app in
`swift/ios.yml` and by `LoopflowTests`. It holds the platform-free phone client:
`RemoteMobileClient`, `RemoteTaskObservation`, `MachineConnection`, the
`TaskFilesTree` model, `TerminalLink`, the `MobileTask*` model types,
`Loaded` (now in `TaskWorkspaceView.swift:301`) and `machineConnectionMessage`
(now in `MachineConnectionView.swift:5`). What stays in `LoopflowiOS`:

- `TaskFilesTreeView` (split out of `TaskFilesTree.swift`, lines 106–170).
- `Perf` (imports UIKit). `TerminalLink` takes its timing marks through an
  injected observer that `TerminalView` supplies; the four `Perf` calls at
  `TerminalLink.swift:90,170,214,231` go through it.
- `MachineKeychain`/`SavedMachine` persistence. `RemoteMobileClient.connect`
  stops calling `MachineKeychain.save` (line 31); the app edge saves.

Whatever else the move drags in, follow the compiler; keep the public surface
to what the app and the test use. `scripts/check_swift_multiplatform_boundaries.py`
treats the new directory as shared (no platform-only imports).

**The test.** `swift/LoopflowTests/MobileRemoteTaskWorkspaceTests.swift` uses
Desktop's `TwoMachines`, `BuiltLf`, `LocalServerFixture` and Unix carrier. The
terminal fixture redeems the phone's ticket on that socket and reads the owner
protocol. The Session test uses the phone's Start action when the prepared
Session needs it. `SWIFT_MACHINE_TESTS` in `.github/workflows/macos.yml`
matches both suites.

**Deleted:** `scripts/ios_fixture_host.py`; the `cargo build -p loopflow --bin lf`
and host lifecycle in `scripts/test_ios.py` (lines ~45–80) and whatever
`loopflow-ui-test` in `macos.yml` does only for them
(`TEST_RUNNER_LOOPFLOW_FIXTURE_HOST` and friends). The old plan's
`IOS_INPUTS` fix goes away with the file. `scripts/macos_inputs.py` adds the
new `swift/LoopflowMobile/` directory to both the iOS and the swift-test
inputs, with cases in its Python test.

**Deadlines.** `RemoteMobileClient.requestDeadline` → 60 s, the same as
`ServerClient.readDeadline`. `RegistryQuery.served` passes no deadline to
writes (`write:`), keeps it on reads. Its doc comment changes to match. Check
the Desktop callers of `RegistryQuery.served` see the same change as intended.

**Not doing:** `simctl bootstatus -b` in `test_ios.py`. With the heavy tests
gone the Simulator suite is the 55 in-memory tests, 15/15 green.

## Checks

- Local: `scripts/test_desktop.sh --filter RemoteTaskWorkspaceTests` runs both
  Desktop's and the phone's two-Machine tests; the iOS app still builds
  (`uv run python scripts/test_ios.py` with one quick `-only-testing` class).
- On the PR: `swift-test`'s "Run headless two-Machine tests" step passes with
  the phone tests in it, inside its 6-minute PR timeout; `loopflow-ui-test`
  passes without building `lf`.
- After merge: `macOS on main` for the merge commit is green and
  `git ls-remote origin refs/tags/last-green` names it.

## Docs

Updated in place for the intended design:

- `scripts/testing.md` (iOS Simulator suite without `lf` build / `ios_fixture_host.py`; `scripts/test_desktop.sh --filter RemoteTaskWorkspaceTests` for Desktop + phone two-Machine tests)
- `.github/CI.md` (`swift-test` Desktop + phone two-Machine group; `loopflow-ui-test` in-memory iOS tests)
- `swift/LoopflowiOS/README.md` (`LoopflowMobile` / `LoopflowiOS` file split and both test commands)
- `swift/README.md` (`LoopflowMobile` in the shared-library boundary; three `swift-test` groups)
- `rust/loopflow/src/server/README.md` (`swift/LoopflowMobile/MachineConnection.swift` path; Desktop and phone 60 s read / unbounded write deadlines)

## Passes

1. **Move and fix.** `5e1f583a16` moved the phone tests to macOS, removed the Simulator host and fixed the deadlines.
2. **CI.** Push; read `swift-test` and `loopflow-ui-test` on the PR; fix what
   they show.

The headless filter ran both phone journeys (21.885 s and 12.516 s), both
Desktop journeys and the served-write deadline regression in 65.081 s. The
prepared debug CLI was at `8e7cc155c8`; the merge into this checkout changes
only the installer in Rust. The Simulator ran 21 `MobileTaskCreationTests`
successfully. The focused Python checks passed all 41 cases.

## Deferred findings

- **Server logs on two-Machine failure.** Both fixtures delete `/tmp/lf-*`
  (with both `logs/lf.log`) in `defer { world.remove() }` even when a test
  throws, so a CI failure leaves no server log. A helper in `TwoMachines`
  copying them into an env-named artifact directory before removal, plus the
  env var in `macos.yml`: about 30 lines. Its own Task.
- **Debug `lf` takes 5–10 s to open a new store** (1.8 s release). Shared by
  every Rust and Swift fixture.
- **The macOS sibling's one failure** (run 45525621179, 2026-11-25,
  `notes.txt` missing from Changes) on the commit that added it; fourteen
  green runs since.
- Rerunning run 46292716917 is not needed; `last-green` moves on the next
  green push.

## Done when

`macOS on main` passes on the merge commit, `scripts/ios_fixture_host.py` is
gone, and the phone's two-Machine tests run in `swift-test`.
