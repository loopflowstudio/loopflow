Read when the change reaches the iOS app's screens and a Simulator on the Machine's Mac will do.

# Fixture screens on a disposable iPhone

For synthetic captures without pairing a Machine, run the native snapshot test
with `--screenshots`. It runs headlessly on a disposable Simulator and writes
the PNGs into `.lf/scratch/screenshots/` (override with `--output`).

```sh
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileHomeChatAndCompanion \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens \
  -only-testing:LoopflowiOSTests/SessionChatTests/testChatShowsCheckoutSnapshots
```

Check determinism with two fresh output directories. The exporter leaves older
PNGs in place. Expect `0 of 3 differ` for Light, Dark and Terracotta.

```sh
(
  set -e
  runs=$(mktemp -d .lf/scratch/screens.XXXXXX)
  uv run python scripts/test_ios.py --action build-for-testing
  for d in a b; do
    uv run python scripts/test_ios.py --action test-without-building --screenshots \
      --output "$runs/$d" -only-testing:LoopflowiOSTests/SessionChatTests/testChatShowsCheckoutSnapshots
  done
  uv run python scripts/diff_screenshots.py "$runs/a" "$runs/b"
)
```

For iOS or Desktop visual review, write sheets outside both screenshot trees.
Changed pairs show base, head and a dimmed head with changed pixels in magenta.
Resized pairs appear side by side. The tool exits `0` for byte equality, `1`
for differences (including missing files) and `2` for errors. A 16-bit PNG can
change even when its 8-bit preview looks identical.

```sh
uv run python scripts/diff_screenshots.py .lf/scratch/base .lf/scratch/head --write .lf/scratch/diff
```

In `interact`, use `Self.until` to wait for fetches, sheet transitions and
scrolls. A still frame can precede a delayed update. `HeldServer` returns no
checkout snapshots by default. Use `showTurnDiffs(joining: turnKey)` to attach
the fixture interval to a transcript turn. Bare `showTurnDiffs()` leaves the
interval on `gen_1 / line:18`, so only the skipped row appears.

The harness suppresses the software keyboard and blinking cursors, then waits
for 600 ms of identical pixels. After 4 s without settling, the test fails by
capture name. `--screenshots` exports the last frame with the other PNGs and
returns the failing exit code.

To capture recovery, add another SessionChatTests selector. Find the current
methods with `rg 'func test.*(Offline|Recovered|Hold|Winner)' swift/LoopflowiOSTests/SessionChatTests.swift`.

For touch checks, match `SimulatorCapture.swift` to the screen (390 × 844 pt by
default). Check `axe describe-ui` frames against a screenshot before tapping.
Adjacent panels stay mounted.

# Pair a Simulator

**Live Machine.** Use the real store only if `lf server mobile --status` reports
`"ready":true` and `~/.lf/mobile-same-device` exists. Leave both settings alone.

**Private Machine.** For recovery tests, use fresh `HOME` and `LF_HOME`.
Choose one [server binary](mobile.md#phone-access-against-the-macs-real-tailscale)
for all commands. Clone under `$HOME/src/<name>` with `insteadOf` pointing at
the local origin. For repos elsewhere, use
`lf config set repositories '{mode: manual, paths: [<repo>]}' --global`.

1. In the private clone, seed the Machine with `lf work create 'Check the harvest'`.
   With several harnesses, set `lf config set default_agent <harness> --global`
   in the private home so Create & start can file. Put `theme:` in `$LF_HOME/config.yaml`.
2. Start `lf server run` with `tailscale` on `PATH` and save its PID.
3. When `lf server status` reports ready, run `touch "$LF_HOME/mobile-same-device"`
   and `lf server mobile` for a separate tailnet port.

“Forget Machine” unpairs. Pairing survives `simctl uninstall`.

Build the app in a separate shell with `LF_*` unset. No Simulator window is needed.

```sh
brew install cameroncooke/axe/axe          # taps, typing, swipes and the accessibility tree, headless
U=$(xcrun simctl create "QA SE" com.apple.CoreSimulator.SimDeviceType.iPhone-SE-3rd-generation com.apple.CoreSimulator.SimRuntime.iOS-26-2)
xcrun simctl boot $U
xcodegen generate --spec swift/ios.yml
xcodebuild build -project swift/LoopflowMobile.xcodeproj -scheme LoopflowiOS \
  -destination "platform=iOS Simulator,id=$U" -derivedDataPath swift/.build/ios \
  -skipPackagePluginValidation CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- < /dev/null
xcrun simctl install $U swift/.build/ios/Build/Products/Debug-iphonesimulator/LoopflowiOS.app
xcrun simctl launch $U com.loopflow.ios.dev
```

Wire-shape changes also need `xcodebuild test` with the same flags.
`swift test` skips `LoopflowiOSTests`, whose fake server reads operation keys by name.

Use `axe … --udid $U` for `describe-ui`, `tap`, `type` and `swipe`. Capture with
`xcrun simctl io "$U" screenshot screen.png`. Try `xcrun simctl ui "$U" appearance
dark` and `xcrun simctl ui "$U" content_size accessibility-large`.

- Pair: tap "Enter address", type the endpoint from `lf server mobile
  --status` (`configuration.endpoint`; read it into a file, don't print it),
  tap `machine-address-continue`, then "Connect Machine".
- Open menus expose Buttons. Tap New Work sheet and picker controls by
  screenshot coordinates. Expand “N without a conversation” to see seeded Tasks.
  For Backlog, tap the filter by coordinates, then use `--label Backlog`.
- A swipe from x=330 to x=120 on a row shows "Complete".

## Disposable Tasks on the live Machine

Give the clone a local bare origin and Git identity. New Work lists the
Machine’s configured Repositories (`lf config get repositories --json`). In folder
mode, put the clone in that folder. Set `graph: qa` in the clone’s `.lf/config.yaml`
and use a Flow with no agent steps.

```yaml
# .lf/flows/qa.yaml
- cmd: help work
- checkpoint: first-stop
- cmd: help work
- checkpoint: second-stop
```

Stop at the first checkpoint. Continuing past the last requests completion.
`lf work create '<words>'` with stdin closed seeds an unstarted Task. On the
phone, Create & start also opens a conversation on the default agent.

Never open a personal Task's conversation from the phone: the view touched
last sizes the terminal. Changes and the workflow sentence of a Task with no
conversation are safe to read.

To see "This Session is open on another device.", run `lf session resume
<id>` in a PTY on the Mac (Python `pty.fork`, then `TIOCSWINSZ`) while the
phone shows the Session; the phone resumes drawing when that view leaves.

To see a refused action, `mv` a started Task's checkout out of the folder
while its screen shows: Run and Auto-Ship grey and the reason appears under
the sentence within seconds. Move it back to clear the refusal.
If a provider asks whether to trust the clone, decline to exit.

iPad: the same build installs on any iPad Simulator (`simctl list devices`),
which pairs the same way and shows the full workflow line. `simctl uninstall`
and `shutdown` it afterwards; it is not yours to delete. Nothing headless
rotates a Simulator, so landscape stays unseen.

Do not list processes with `pgrep -fl`: it prints every agent's whole prompt.
Use `ps -axo pid,command | grep <clone name> | cut -c1-110`.

Clean up: type `/exit` and Return into each conversation through a PTY
`lf session resume <id>`, `lf work abandon <id>` each Task that is not done,
delete the clone, its `.<task>` checkouts and `.ready`, then `xcrun simctl
shutdown` and `delete` the Simulator by UDID. Done Tasks cannot be abandoned
and stay in the store as Done.

## Creation recovery on a private Machine

For each trial use a unique request. Before reconnecting, record its UUID
from `Loopflow/submissions/<machineID>/<uuid>.json`.

1. In Work, tap **+** and **Create & start**. Kill the
   private server by PID as soon as its `creation_receipts` row commits.
   Expect `Waiting for <Machine>`. Restart the server with Work visible.
2. Repeat, relaunching the app while offline. Switch from Waiting to Work
   to see the restored request before restarting the server.
3. For a silent peer, `kill -STOP <pid>` during the send. Close the sheet to
   watch **Starting…** change to `Waiting for <Machine>` within 25 seconds,
   then `kill -CONT <pid>`.

Each case should settle without Retry. Match that UUID to one receipt and one
Task. The file clears even if the interrupted Run shows Stopped. Run
`lf server mobile --off` and stop the private server by its saved PID.
