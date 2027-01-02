Read when the change reaches the iOS app's screens and a Simulator on the Machine's Mac will do.

# Fixture screens on a disposable iPhone

Run `--screenshots` headlessly without pairing a Machine. PNGs go to
`.lf/scratch/screenshots/ios/` (pass `--output DIR` or empty it first; the
runner exits `2` before building if the destination isn't empty).

```sh
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileHomeChatAndCompanion \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens \
  -only-testing:LoopflowiOSTests/SessionChatTests/testChatShowsCheckoutSnapshots
```

Build once and capture twice for repeatability (`0 of 6 differ` across Light, Dark, Terracotta):

```sh
( set -e; runs=$(mktemp -d .lf/scratch/screens.XXXXXX)
  uv run python scripts/test_ios.py --action build-for-testing
  for d in a b; do
    uv run python scripts/test_ios.py --action test-without-building --screenshots \
      --output "$runs/$d" -only-testing:LoopflowiOSTests/SessionChatTests/testChatShowsCheckoutSnapshots
  done
  uv run python scripts/diff_screenshots.py "$runs/a" "$runs/b" )
```

To review, point `--write` at a new directory (magenta sheets; exits `1` on a diff):

```sh
uv run python scripts/diff_screenshots.py .lf/scratch/base .lf/scratch/head --write .lf/scratch/diff
```

`interact` runs after first layout while SwiftUI may still be mounting views.
Use `Self.mounted(_:in:matching:)` for views and `Self.until` for state (10 ms
poll, 10 s default, throws `UntilTimeout`). For `MobileDeckView`, wait for
`feed.reading` to advance. `self.reviewPage(in:)` allows 30 s and logs
`review-page-timing` from wait start (`0` = under 1 ms, `-` = never observed).

`HeldServer` starts with no snapshots; call `showTurnDiffs(joining: turnKey)` to
attach a patch (without a key, only the skipped row appears), toggle the returned
interval ID, and wait for the `session.turn_patch` request in `patchReads` before scrolling.
The harness suppresses software keyboards when a `UITextField` or `UITextView`
takes focus and hides blinking cursors. It forces each draw to keep Liquid Glass
consistent across runs and waits for 600 ms of identical pixels. After 4 s it
fails and exports the last frame.

For touch checks, match `SimulatorCapture.swift` (390 × 844 pt) and verify `axe describe-ui`
frames against a screenshot before tapping; adjacent panels stay mounted.

# Pair a Simulator

**Live Machine.** Use the real store only if `lf server mobile --status` reports
`"ready":true` and `~/.lf/mobile-same-device` exists; leave both alone.

**Private Machine.** Use fresh `HOME` and `LF_HOME`, and one [server binary](mobile.md#phone-access-against-the-macs-real-tailscale)
for all commands. Clone under `$HOME/src/<name>` with `insteadOf` pointing at
the local origin (else `lf config set repositories '{mode: manual, paths: [<repo>]}' --global`).

1. Seed the clone with `lf work create 'Check the harvest'`. With several
   harnesses, set `lf config set default_agent <harness> --global`. Put `theme:` in `$LF_HOME/config.yaml`.
2. Start `lf server run` with `tailscale` on `PATH` and save its PID.
3. Once `lf server status` is ready, `touch "$LF_HOME/mobile-same-device"` and
   run `lf server mobile` for a separate tailnet port.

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

Wire-shape changes also need `xcodebuild test` (`swift test` skips `LoopflowiOSTests`).
Use `axe … --udid $U` for `describe-ui`/`tap`/`type`/`swipe`, `xcrun simctl io "$U" screenshot screen.png`
for captures, and `xcrun simctl ui "$U"` for `appearance dark` or `content_size accessibility-large`.

- Pair: tap "Enter address", type `configuration.endpoint` from `lf server mobile --status`
  (read into a file, don't print), tap `machine-address-continue`, then "Connect Machine".
- Open menus expose Buttons; tap New Work sheet/picker and Backlog filter by
  screenshot coordinates (then `--label Backlog`). Expand “N without a conversation” for seeded Tasks.
- Swipe from x=330 to x=120 on a row to show "Complete".

If the firewall holds an ad-hoc `lf` (ready, but connections time out), leave
it on. A temporary XCTest can give `RemoteMobileClient` a `ServerEndpoint` and
`openTerminal` over its Unix socket; this skips pairing and WebSocket. Both
carriers are newline JSON; after `bridged` the ticketed socket carries raw
terminal bytes. Build the Work with `MobileWork(MobileWorkRow(id:title:))`,
since an unstarted Task gets no row in the phone's tree. Delete the test and
stop its `lf holder run` afterwards.

## Disposable Tasks on the live Machine

Give the clone a local bare origin and Git identity. New Work lists configured
Repositories (`lf config get repositories --json`; place the clone in that folder
in folder mode). Set `graph: qa` in `.lf/config.yaml` with a no-agent Flow:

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

To see "This Session is open on another device.", run `lf session resume <id>`
in a Mac PTY (Python `pty.fork` + `TIOCSWINSZ`) while open on phone; the phone
resumes drawing when that view leaves.

To see a refused action, `mv` a started Task's checkout out of the folder while
visible (Run/Auto-Ship grey with reason), then move it back. Decline any
provider trust prompt.

iPad: use any listed Simulator; uninstall and shut down, don't delete. Nothing headless rotates.

Don't run `pgrep -fl` (prints prompts); use `ps -axo pid,command | grep <clone name> | cut -c1-110`.

Clean up: `/exit` each conversation via PTY `lf session resume <id>`, `lf work abandon <id>`
unfinished Tasks (Done Tasks stay Done), delete the clone/checkouts/`.ready`,
then `xcrun simctl shutdown` and `delete` the Simulator by UDID.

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
