# LOO-1134: `macOS on main` goes red on the iOS two-Machine tests

## What is failing

One post-merge check is red: `macOS on main`, run 46292716917 at `8e7cc155c8`
(#2061). `CI`, `Packages (main)` and `Notarization check` are green on the same
commit. `last-green` stays at `ef2e7c8d3c`.

The red job is `macos / loopflow-ui-test`, step "Test the iOS app on
Simulator". 55 of 57 tests pass. The two that fail are both of
`swift/LoopflowiOSTests/RemoteTaskWorkspaceTests.swift`:

- `testAMoveIsFollowedAndAnOldShellAsksForANewOne`, 146 s: `lf task move … --machine mini`
  exited 1 with "mini cannot receive it; nothing was sent / Machine command
  unavailable: peer timed out: deadline has elapsed". That is the 20 s bound on
  one peer request in `rust/loopflow-execution/src/machine/ssh.rs:98`.
- `testEveryViewOpensOnTheOwningMachine`, 100 s: "Loopflow server did not
  answer in time" (`ServerLink.unanswered`, a read deadline in the phone client).

## Findings

**#2061 did not cause it.** Its Rust diff changes a held terminal's
`TERM_PROGRAM` and the directory answer of `file_snapshot`; neither runs in
`task move`'s peer check. The same test failed on 2026-11-25 (run 45609723731,
"machine \"mini\": unreachable"), four days before #2061. Nothing to revert.

**The suite has always run next to its deadlines, and unpredictably.** Durations
of the two tests over the 15 main runs that ran them (seconds, pass unless
marked):

| test | fast runs | slow runs |
| --- | --- | --- |
| move | 49 50 52 53 54 64 76 | 98 108 111(fail) 126 127 142 146(fail) 168 |
| every view | 30 38 39 46 62 63 65 69 | 100(fail) 100 104 113 123 131 132 157 |

Same commands every run. Two of 15 runs failed; the rest passed with 20 s
deadlines somewhere inside a 100–168 s test.

**The Simulator job is where the time goes, not the debug `lf`.** The macOS
sibling (`swift/LoopflowTests/RemoteTaskWorkspaceTests.swift`, job `swift-test`)
drives the same two debug servers and stand-in `ssh` on the same `macos-26`
runner class. Its whole two-Machine test took 16–37 s in the same 14 runs, and
it passed in the run where the iOS one failed.

**Measured here** (a Mac at load average 111, so only ratios mean anything):

- The fixture's CLI sequence costs about 6 s with a release `lf` and 25 s with
  `target/debug/lf` (`CARGO_PROFILE_DEV_DEBUG=0`, as CI builds it). First open
  of each store (`lf desktop portfolio --json`) is 5–10 s of that in debug.
- `scripts/test_ios.py -only-testing:LoopflowiOSTests/RemoteTaskWorkspaceTests`
  with per-command timing patched into the fixture host: the move test passed
  in 23 s; `task move` took 2.2 s; teardown (close shells, stop both servers)
  took under 0.3 s.
- The every-view test failed here twice a third way: "Mini never started
  <session>" after the 20 s wait at `RemoteTaskWorkspaceTests.swift:79`. Mini's
  `launch-timing.jsonl` shows `connect_begin` and nothing after: the launch was
  under way and the Mac was too loaded to finish it in 20 s. On this Mac mini's
  checkout also logs "No agent selected", because `lf` restores
  `/opt/homebrew/bin` and finds the installed harnesses; CI's runner has only
  the stand-in.

**Not known.** Which step holds the extra 50–100 s on CI. The job log has no
line between a test's start and its end, and the fixture homes (with both
`logs/lf.log`) are deleted. Two candidates fit the table:

1. The Simulator is still in its first boot. `test_ios.py` creates a new device
   and hands it to `xcodebuild` unbooted, so tests start as soon as the app can
   launch, while a 3-vCPU runner is still migrating the new device's data.
2. A discrete wait. The slow runs sit roughly 60 s above the fast ones, which
   is the stand-in provider's `read -t 60` (`RemoteTaskWorkspaceTests.swift:231`)
   and `ServerLink.busyWait`/`transfer`. On CI mini's checkout prepares a
   conversation that mini's server starts and the move test never quits.

Neither reproduces on a developer Mac, so the first pass reads it off CI.

## Outcome

`macOS on main` is green on every push that reaches `loopflow-ui-test`, and when
an iOS two-Machine test is slow or fails, the job log already says which
command took the time.

## Design

Choices here were made with nobody to ask; each is marked.

**The job log names the slow step.** `scripts/ios_fixture_host.py` writes one
stderr line per request it serves: wall time, duration, exit status and the
command's tail. `test_ios.py` passes the host's stderr through, so the lines
land between `Test Case … started` and its result. About 25 lines per test.
Kept after the fix: this is the only place a slow run can be read once the
fixture homes are gone. *(Choice: always print, not only on failure. A passing
168 s run is the thing worth seeing.)*

**The suite starts after what it depends on has finished.** Expected fix,
confirmed or replaced by pass 1's numbers:

- Candidate 1: `test_ios.py` runs `xcrun simctl bootstatus <device> -b` after
  `simctl create`. It boots the device and returns when boot, data migration
  included, is complete. That is a wait on the event, not a longer timeout.
- Candidate 2: the fixture ends what it started. The move test quits or closes
  the conversation mini's server launched before teardown, the way the
  every-view test types `quit`, and the stand-in's `read -t 60` goes if nothing
  else needs it.

Passed over: raising the 20 s waits in the test or the 20 s peer bound in
`machine/ssh.rs` (a longer timeout is not a fix, and the peer bound is what a
person waits on a dead Machine); building the fixture `lf` in release (the
macOS sibling is steady on the same debug binary, and a second profile doubles
the job's Rust build); deleting the iOS two-Machine tests (they are the only
check that the phone's `RemoteMobileClient`, `TaskFilesTree` and `TerminalLink`
reach a Task on another Machine, and those types build only in the iOS app
target, so they cannot move to the SwiftPM suite without restructuring the
app).

**A change to the fixture host selects the job.** `IOS_INPUTS` in
`scripts/macos_inputs.py` lists `scripts/test_ios.py` but not
`scripts/ios_fixture_host.py`, so a host-only change skips `loopflow-ui-test`.
Add it, with its case in the classifier's Python test.

## Acceptance check

On the Task's PR, the `macos / loopflow-ui-test` job, run five times on the
final commit (`gh run rerun <id> --job <job>`): all five pass, both
`RemoteTaskWorkspaceTests` cases finish in under 80 s each, and each log shows
the host's per-command lines. Today about half of runs put each test over
100 s, so five fast runs in a row by luck is under 1 in 1000. Reruns here
measure a distribution; they are not how a failure gets cleared.

After merge: `macOS on main` for the merge commit is green and
`git ls-remote origin refs/tags/last-green` names it.

Local, for the script changes only:
`uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/RemoteTaskWorkspaceTests`
prints the per-command lines. On a loaded Mac the every-view test can still
fail its 20 s session wait; CI is the judge.

## Affected

- `scripts/ios_fixture_host.py`, `scripts/test_ios.py`
- `swift/LoopflowiOSTests/RemoteTaskWorkspaceTests.swift` (if candidate 2)
- `scripts/macos_inputs.py` and its test under `python/tests/`
- `scripts/testing.md` (the iOS paragraph) and `.github/CI.md` where they
  describe the job
- No product code, wire type or CLI changes. The macOS sibling suite is
  unchanged; it shares no fixture code with the iOS one.

## Exclusions

- The macOS sibling's one failure (run 45525621179, 2026-11-25, `notes.txt`
  missing from Changes) on the commit that added it. Fourteen runs since are
  green.
- Why a debug `lf` takes 5–10 s to open a new store. Real, shared by every
  Rust fixture, and its own Task if wanted.
- The local "No agent selected" on mini when a Mac has harnesses in
  `/opt/homebrew/bin`. The Rust missing-CLI fixture hides them with
  `scripts/test_network.py`; the iOS host does not.
- Rerunning run 46292716917. `last-green` moves on the next push that passes.

## Passes

1. **Read it off CI.** Per-command lines in the fixture host, the
   `macos_inputs.py` entry, pushed as the PR's first commit. Its
   `loopflow-ui-test` run shows where each test's time goes: slow commands
   throughout (candidate 1), one long gap (candidate 2, and the lines around
   the gap name it), or something neither predicts. If the first run lands in
   the fast mode, rerun the job until one lands slow. This pass can prove the
   expected fix wrong.
2. **Fix what it showed**, then the five-run acceptance check and the doc
   lines.

## Done when

`macOS on main` passes on the merge commit, five consecutive PR runs of the iOS
job keep both two-Machine tests under 80 s, and a slow run can be explained
from the job log alone.
