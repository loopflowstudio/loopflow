Read when the change reaches the iOS app's screens and a Simulator on the Machine's Mac will do.

# Fixture screens on a disposable iPhone

For synthetic captures without pairing a Machine, run the native snapshot
test and export its PNG attachments. Use a fresh result path each time.

```sh
mkdir -p .lf/scratch
capture=$(mktemp -d "$PWD/.lf/scratch/iphone.XXXXXX")
uv run python scripts/test_ios.py \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileHomeChatAndCompanion \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobilePagesScreenshot \
  -resultBundlePath "$capture/screens.xcresult"
xcrun xcresulttool export attachments --path "$capture/screens.xcresult" \
  --output-path "$capture/screens"
```

Match the scene names to PNGs in `screens/manifest.json`. The runner creates
and deletes its own Simulator.

To capture recovery, add another SessionChatTests selector. Find the current
methods with `rg 'func test.*(Offline|Recovered|Hold|Winner)' swift/LoopflowiOSTests/SessionChatTests.swift`.

For touch checks, match `SimulatorCapture.swift` to the screen (390 × 844 pt by
default). Check `axe describe-ui` frames against a screenshot before tapping.
Adjacent panels stay mounted.

# iPhone app in a Simulator, against the live Machine

Needs `lf server mobile --status` to say `"ready":true` and
`~/.lf/mobile-same-device` to exist; both are the person's settings, so read
them and stop if they are off. Paired that way, the phone talks to the
installed server and the real store.

To run against a private Machine, use an `lf` containing the server change under
test: if `git diff --stat <build>..HEAD -- rust` (`<build>` from
`/Applications/Loopflow.app/Contents/MacOS/lf --version`) leaves the server
untouched, use the installed signed `lf`. Ad-hoc branch binaries hit a per-build
macOS firewall prompt (connect timeout, not headless; see `.lf/qa/mobile.md`).
With private `LF_HOME`/`HOME` (`tailscale` on `PATH`, `~/.local/bin` here), seed
a Task (`lf work create 'Check the harvest'`) for Machine identity, start
`lf server run` (exits after 10 min idle, `CUSTOM_HOME_IDLE`),
`touch $LF_HOME/mobile-same-device`, and run `lf server mobile` (no launchd job;
takes another tailnet port from `--status`). Put `theme:` in
`$LF_HOME/config.yaml`; repos outside `$HOME/src` need `lf config set portfolio
'{mode: manual, paths: [<repo>]}' --global`. "Forget Machine" unpairs; pairing
survives `simctl uninstall`.

```sh
brew install cameroncooke/axe/axe          # taps, typing, swipes and the accessibility tree, headless
U=$(xcrun simctl create "QA SE" com.apple.CoreSimulator.SimDeviceType.iPhone-SE-3rd-generation com.apple.CoreSimulator.SimRuntime.iOS-26-2)
xcrun simctl boot $U
xcodebuild build -project swift/LoopflowMobile.xcodeproj -scheme LoopflowiOS \
  -destination "platform=iOS Simulator,id=$U" -derivedDataPath swift/.build/ios \
  -skipPackagePluginValidation CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- < /dev/null
xcrun simctl install $U swift/.build/ios/Build/Products/Debug-iphonesimulator/LoopflowiOS.app
xcrun simctl launch $U com.loopflow.ios.dev
```

Run `xcodegen generate --spec swift/ios.yml` first (stale projects miss files
added on main) and run `xcodebuild` with `LF_*` unset; no Simulator window is
needed. Wire-shape changes also need `xcodebuild test` with the same flags
(`swift test` never runs `LoopflowiOSTests`, whose fake server reads operation
keys by name).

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
Machine’s portfolio (`lf config get portfolio --json`). In folder mode, put
the clone in that folder. Set `graph: qa` in the clone’s `.lf/config.yaml`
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

Clone under `$HOME/src/<name>` with `insteadOf` pointing at the local origin.
With several harnesses installed, Create & start can fail before filing.
Run `lf config set default_agent <harness> --global` in the private home.

1. In Work, tap **+** and **Create & start** with a unique request. Kill the
   private server by PID as soon as its `creation_receipts` row commits.
   Expect `Waiting for <Machine>`. Restart the server with Work visible.
2. Repeat, relaunching the app while offline. Switch from Waiting to Work
   to see the restored request before restarting the server.
3. For a silent peer, `kill -STOP <pid>` during the send. Close the sheet to
   watch **Starting…** change to `Waiting for <Machine>` within 25 seconds,
   then `kill -CONT <pid>`.

Each case should settle without Retry. Match the UUID in
`Loopflow/submissions/<machineID>/<uuid>.json` to one receipt and one Task. The
file clears even if the interrupted Run shows Stopped. Finish with `lf server mobile --off`.
