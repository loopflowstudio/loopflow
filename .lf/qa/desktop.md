Read when the change reaches Loopflow Desktop: its windows, panes or bundled `lf`.

# Packaged Desktop

A packaged Desktop must use its signed bundled `lf` for the QA server too:
signing the bundle changes the CLI hash. Set `LF_DESKTOP` to the QA bundle ID
when using `lf desktop state`; otherwise it addresses the installed app.
Keep the private Machine and provider homes separate from normal Work. Record
window-access failures separately from successful CLI or protocol checks.
If computer use returns `cgWindowNotFound`, inspect the QA bundle with
`lf desktop state --json`; an empty `windows` list establishes no mounted UI.
Do not count a running app process or its background reads as a window test.
Desktop readiness may register a private launchd server. After quitting the QA
app, boot out only the label in that private Machine's `server.plist`; killing
its PID alone lets launchd restart it. Unregister temporary QA app bundles too.

# Loopflow Desktop

For Desktop in a headless run, follow `swift/README.md`'s Testing section:
`scripts/test_desktop.sh --filter '<affected suites>'` builds the app and CLI,
then runs model and production-view checks with WindowServer access denied.
Unset inherited `LF_*` and close stdin as described in `scripts/testing.md`.
`DesktopHeadlessTests/workStates` checks loading, unavailable and selected Work
and taps the production navigation button; `EmptyStateTests` checks the empty
repository. Report these as automated checks. With a display, `uv run python scripts/loopflow-dev.py
run-debug` builds and launches the development app; use `lf desktop state --json`
and the commands in `docs/surfaces.md` to inspect and drive it.

Use a private `LF_HOME` and an explicit branch `LF_BIN` for experiments. Clear
inherited `LF_*` first; isolate `HOME` and the repository too. Never attach the
Session running this QA step.

For headless relay checks, `lf resume --prepare --json` creates connection data
without launching a provider; repeating it keeps the same Session. Start the
branch's `lf server run` in the private Machine and parse `lf server status` as
JSON (its output is compact). Wait for `ready` before starting a relay, so its
initial readiness request does not register a background service. Stop and reap
the private server and every relay afterward.

A probe compiling `ServerConnection.swift` against real relay publications can
check mailbox delivery and cancellation without WindowServer. Label this as a
component probe: it does not establish mounted panes, hidden-pane rendering,
focus or copy/Find. Keep display diagnostics optional in
headless runs; record those limits and leave the full Swift suite and Xcode
fallback build to CI. See `swift/README.md` for the supported checks.

# Library requests without a window

When the change is in `swift/Loopflow` and someone is at the keyboard, drive
the app's request path without mounting a window: a probe package under the
private Machine's directory with `.package(path: "<checkout>/swift")`,
`swift-tools-version: 6.2` and `.macOS(.v26)` (the library's floor). Its
executable builds `RegistryQuery.served(readDeadline:link:)` over
`ServerLink.open(ServerEndpoint(...))`, with a small blocking `ServerCarrier`
on the private server's socket: Desktop's `UnixSocketCarrier` lives in the
app target and cannot be imported. Public `RegistryQuery` methods and
`ServerLink.write(_:requestID:)` then send the same bytes Desktop sends.
A server that cannot decode an operation answers "this server has no
operation"; a `conflict` answer means it decoded. `ServedRead` cases take
their `directory`: `.taskDetail(directory:issue:)`, `.skillList(directory:path:)`.
This is a component probe, not a mounted check: it says nothing about views.
Check `HIDIdleTime` (`ioreg -c IOHIDSystem`) before choosing a mounted run.

# Launching Loopflow Desktop

The snapshot and quit probe below needs a display; use the headless checks above
when WindowServer is unavailable.

- Build the CLI and local server: `cargo build -p loopflow --bin lf`.
- Build the debug app: `swift build --package-path swift -Xswiftc -gnone`
  (a few seconds when the build cache is warm). Binary: `swift/.build/debug/LoopflowMac`.
- `uv run python scripts/check_desktop_launch.py` launches it with
  `-ui-test-mode empty-workspaces`, waits for the snapshot and the quit, and
  prints the sampled stacks if it hangs. That mode renders fixture data and
  reads no registry, so it runs safely beside the person's live Loopflow.app.
- To look at the frame, call `check_launch(executable, dir)` from that script
  with a directory you keep. `snapshot.png` is written there.
- `scripts/release-loopflow.py` parses no flags. Even `--help` starts a full
  release build.

# Loopflow Dev on the live Machine

Use an unlocked, idle display. Set up the isolated Dev bundle below before
launch. The normal launcher replaces the shared Loopflow Dev bundle.

1. Record the server instance and executable hash with the installed entry
   (`~/.local/bin/lf server status`) and note the running holders with
   `pgrep -f 'lf holder run'`. Use that same `lf` for the commands below.
2. Make a visible Swift edit, build and open the isolated bundle as described
   below, and check the change over the live backlog.
3. Create a disposable Task with the installed `lf`. Watch it appear in Dev,
   rename it with `lf task update <id> --title 'Renamed QA Task'`, and check
   the row updates without relaunching. Abandon the Task afterwards.
4. Attach to a disposable running Session with `lf resume <session>` and open
   that same Session in Dev. Check that both views show the same output and
   that a line typed in Dev appears in the terminal view. Close and reopen
   the Dev pane and verify the Session is still running.
5. Compare the server instance, executable hash and original holder PIDs
   with step 1.

Dev reads no Work until its window is on screen. With `open -g`, the window
stays off screen on “Opening repository…”, the server logs only `config.theme`
and `lf desktop state` lists no windows. A mounted check takes focus, so wait
until nobody is at the keyboard.

`LF_DESKTOP=com.loopflow.mac.dev lf desktop state --json` inspects Dev's reads
even with the screen locked. Visible rendering and keyboard input need an
unlocked display.

To build the isolated bundle, import `scripts/loopflow-dev.py`, set
`DEV_APP` to `~/Applications/Loopflow Dev QA.app`, `DEV_EXECUTABLE` to
`DEV_APP.stem` and `DEV_BUNDLE_ID` to a unique ID ending in `.dev`. Run
`cmd_build()` and, if it succeeds, `_install_dev_app()`.
Run that script with `uv run python` from the checkout: the module imports
`boto3`, which only the project environment has.
Load it with `importlib` after `sys.path.insert(0, "scripts")`: it imports
`app_bundle` from beside itself. The Dev bundle carries no `lf` of its own,
so pass `LF_BIN` with `open --env`.
LaunchServices won't resolve a bundle ID under `/tmp`, so `lf desktop view`
fails there with `LSCopyApplicationURLsForBundleIdentifier`. Register with
`lsregister -f`, open it with `LOOPFLOW_DEV_WAVE_REPO` and `--repo` after
clearing `LF_*`, and unregister it and delete it afterwards.

An isolated bundle ID ending in `.dev` gets Dev behavior (terminals wait for
a visit). With the screen locked, Dev still mounts its window and reads Work,
so launch-time attaches can be counted: list `pgrep -f 'session attach'`
children of the app's PID. Session panes start in the background. Check that a
visited Session opens with the installed CLI as well as the branch CLI.
Ghostty never reports focus-in while locked. To check a pane opened by the installed CLI,
make a fresh private Machine whose `bin/lf` is a copy of
`readlink -f ~/.local/bin/lf` and start its `lf server run` from that copy; a
branch-built home may be past the installed CLI's schema. Point it at a private Machine
with `open -n --env LF_HOME=… --env LF_BIN=… --env PATH=…` (stand-in agents on
that `PATH`); quit with `osascript -e 'quit app id "<bundle id>"'`, which
reopens the last selected Task on the next launch.

These steps work with the screen locked, using that bundle ID in `LF_DESKTOP`:

- `lf desktop view 'task:<id>' --repo <repo>` and `lf desktop enter '<title>'`
  select a Task. Tiles are addressed by title, and `enter nosuchtile` lists
  them, which is how to watch a rename arrive. `enter` needs a window showing
  tiles; from a Task page, `lf desktop back` until it prints `repository`.
- `lf --task <id> desktop focus -p session` is a deliberate visit: on a
  restored selection it starts that one Session's relay.
- `lf --task <id> desktop capture|send -p session` reads and types into the pane.
  Without `--task`, these commands address the cwd's Task. From this
  checkout, that is this Task's own Session pane.
- `lf --task <id> desktop close -p session` leaves the pane `attachment:
  failed`. `show` says it's already shown. `focus -p session` reattaches it.
- For the original view, run `lf resume --task <id> -a claude` in a detached tmux
  (`tmux -L <name>`). First set the Task's notes to say "reply ready and
  wait", so the agent does nothing. `tmux send-keys -l` types from that side.
  Count `claude --name <title>` processes to check that no second provider
  started.

On launch, Dev can restore a selected workspace from the Machine's saved
layout. Verify that restoration starts zero `lf session attach` relays and
the first deliberate visit opens only that Session. Use a private Machine
with disposable Sessions and quit Dev when the check is done.

For a change to the branch server, follow the private setup in
[served launches](served-launches.md). For mounted app checks, use the
packaged app with its signed helper or launch a Dev bundle with `LF_HOME` and `LF_BIN`
after clearing inherited `LF_*`. Use the app's bundle ID in `LF_DESKTOP` and
issue its control commands with that same private home. Stop the private
server, holders and providers afterwards as described in [resume](resume.md).

# Looking at the Task pane with the screen locked

`-ui-test-mode live` renders through the real registry and, with
`LOOPFLOW_UI_TEST_SNAPSHOT_PATH`, writes the window with `cacheDisplay`, which
works while the screen is locked. Pair it with a private Machine (separate
`HOME`, `LF_HOME`, a disposable repository with `planning: {provider: git,
personal: true}`, `lf set --global default_agent claude`, a stand-in `claude`
on `PATH`) running the branch `lf server run`. A repository Graph whose
`cmd: help graph` step an `LF_BIN` wrapper turns into
`while [ ! -f <dir>/go ]; do sleep 1; done; exit 0` holds the Task "running"
at that step. `touch <dir>/go` moves it to the next breakpoint ("At breakpoint …"). Killing a held step fails it, and `lf task run`
starts it again. Put the held step in a sub-Graph (`- graph: make`, with
`.lf/graphs/make.yaml`) so the bar's top-level step differs from the running
concrete step. Run the wrapper and `lf` through a script that does
`exec env -i HOME=… LF_HOME=… LF_BIN=… PATH=… "$@"`: zsh does not split a
`$E` variable into words.

- Launch the isolated bundle with `env -i HOME=$HOME PATH=/usr/bin:/bin open -n
  --env LF_HOME=… --env LF_BIN=… --env LOOPFLOW_UI_TEST_MODE=live --env
  LOOPFLOW_UI_TEST_SNAPSHOT_PATH=… --env LOOPFLOW_UI_TEST_DELAY=14 --env
  LOOPFLOW_UI_TEST_WIDTH=… "<bundle>" --args --repo <repo>`. Width 760 is
  where the workflow bar keeps only its sentence.
- Select the Task with `open -g -b <bundle id> 'loopflow://<repo name>/task/<id>'`
  (`<repo name>` is the checkout's directory name; `lf open --task <id> --link`
  prints the title and a command around the URL, not a bare link). One
  `open -n` launch per Task gives one `LOOPFLOW_UI_TEST_SNAPSHOT_PATH` capture;
  quit with `osascript` between them. `lf desktop view 'task:<id>'` opens a
  Dashboard named for the expression instead.
- Test modes serve no Desktop control socket (`LoopflowApp.init` starts
  `DesktopServer` only when `AppTestMode.current()` is nil). To switch the
  Task pane's tab, move that `DesktopServer.start()` line out of the `if`
  for the local build only, then `lf --task <id> desktop do details
  page=brief|diff` (no `--task` fails with "No Task selected"). The Task
  page ("Task & workflow") opens only from the pane's menu; for a capture,
  point the `graph-log` action in `DesktopActions.swift` at `show(.task, …)`
  and run `desktop do graph-log`. Revert both before committing.
- Theme: write `theme: "Loopflow Light"` (or a file name in
  `$LF_HOME/themes/`, the imported-theme case) to `$LF_HOME/config.yaml`
  before launch.
- Not reachable this way: Ghostty panes (they open on a visit, and Ghostty
  sees no focus-in while locked, so `desktop capture` says "no native
  surface") and menus. Terminal faces need an unlocked display.
- Skew: restart the private server from a copy of the installed `lf` on the
  same `LF_HOME` (no migrations between them) to see the branch app read
  older responses.

# Driving the app with the screen locked

A production-mode launch (no `-ui-test-mode`) on a private Machine renders the
real windows, and a file-driven hook inside the app can snapshot and click
them. Nothing here needs WindowServer focus.

- Copy `.lf/qa/QAHook.swift` into `swift/LoopflowMac/` and call
  `QAHook.start()` in `LoopflowApp.init` after the appearance store is set.
  Delete both before committing. Build the isolated bundle as above, with
  `sys.path.insert(0, "scripts")` before importing `loopflow-dev.py`.
- Open with `--env LOOPFLOW_QA_HOOK_DIR=<dir>` beside the private `HOME`,
  `LF_HOME`, `LF_BIN` and `PATH`. Write one line to `<dir>/<name>.cmd`; the
  answer appears in `<name>.cmd.out`.
- Give `snap` and `frame` an absolute prefix: a relative one is resolved
  against the app's cwd (`/`), and the `.out` lists a file that was never written.
- Skew without relaunching: start the private server through a symlink
  `bin/lf` and swap the binary it serves (`kill` the server PID, relink,
  start again on the same `LF_HOME`); the running app reconnects to the new
  one, which is how "update the older one" is checked.
- For a launch against an older server, point the app's `LF_BIN` at that
  server's binary too. A launch with a newer helper can replace the older
  server. Compare `lf server status`'s `executable_sha256` with the copied
  helper's hash before counting the skew check.
- `snap <prefix>` writes every window with `cacheDisplay` (no title bar) and
  lists index, title and size. Indices change as windows open: read the list
  before each click.
- `click <window> <x> <y>` takes points from the top left. Scale from the
  PNG: a 1280 pt window is 2560 px. The hook posts the mouse-up to the queue
  before sending the mouse-down; sent the other way a segmented control spins
  in `trackMouse` and the app hangs. Don't `activate` or `makeKey` in the
  hook: every later click goes dead. The first click after launch can be
  swallowed. Check `lf desktop state --json` for the expected row order before
  clicking the status toggle again. If a SwiftUI button misses `click`, use
  `drag` with the same start and end point, which sends mouse-down and
  mouse-up directly to the window. This activated both states of the sidebar
  status toggle. To select a Task, `click` its sidebar row: points are PNG
  pixels ÷ 2, and the `.out` echoes y flipped from the bottom. An `open -g`
  `loopflow://` link may reach the installed app instead of the QA bundle,
  and `lf desktop view 'task:<id>'` opens a filtered view, not the Task.
- Restarting the private server resumes each Task's conversation in a new
  holder, so stand-ins come back and `$QA_MK/<checkout>/{prompt,stop,error,blocked}`
  markers drive Busy, Available, Error and Blocked again without relaunching.
- Clicks land only in a window whose `lf desktop state` reading is
  `current`. Locked, a launch may mount no window until a
  `loopflow://<repo>/task/<id>` link arrives, and with a saved
  `$LF_HOME/desktop-cache/workspace.json` that window stays `updating`
  (saved planning, highlight on the saved selection) and answers no click.
  Quit the private app, move `workspace.json` aside, relaunch the isolated
  bundle with `open -F` to skip AppKit window restoration, then open the link.
  The window reaches `current` and the sidebar buttons answer. Otherwise drive
  through `lf desktop do <action>` (`new-task` opens the New Task sheet) and
  the CLI command behind the button (`lf desktop dashboard move`), and report the click itself as not reached.
- Stand-in `claude` markers `error` and `blocked` that print
  `\x1b]7501;id=turn:state=error\x1b\\` (or `blocked`) give rows Error and
  Blocked beside the Busy and Available described below.
- `snap` with two windows can block the main thread for minutes while
  `cacheDisplay` renders; wait for the `.out` rather than timing out. Quit
  a restored second window first: one left on “Updating…” after killed
  reads keeps a stale list. `lf desktop state --json` lists each window's
  sidebar rows under `list`, which reads order without a snapshot.
- `frame <prefix>` writes each window's frame view, title bar and toolbar
  included; `snap` and a locked-screen `screencapture -l` ("could not create
  image from window") both miss the title bar. The hook's windows are never
  key, so the bar draws lighter than its stated color (`#722f37` reads back
  `#7e4448`); compare bars against each other, not against the file.
- `menu Settings…` performs a main-menu item, which is how Choose Theme
  opens. `close <window>` closes one. Customize answers `click` a few
  seconds after the first; the editor's disclosure groups never open, and
  after the editor opens Apply answers no click either.
- `import <path>` stands in for the Import tile's file panel (unreachable
  locked): it cancels any open panel and imports the file as the panel's OK
  does. `size <window> <w> <h>` shows the "Yours" row. Keep the whole window
  on the display: `tree` prints its frame, and a part below y = 0 answers no
  click. On a 982 pt display 900x1250 sits at y = −384; 1500x900 puts the
  dark section of System mode within reach.
- Imported themes: most Ghostty files (GitHub Light Default, Catppuccin
  Latte) are refused for cursor or selection text. A catalogue file from
  `git show main:…` loads and stands in for a theme saved before a change.
- Packaging refuses ("Third-party inputs changed") after an edit to a
  third-party input (`Cargo.lock`, fonts, Ghostty resources) until `uv run
  python scripts/third_party.py refresh` rewrites
  `ThirdPartyNotices/inventory.json`; commit that. Theme files are not inputs.
- `set -- $pair` does not split words in zsh; copy captures out of the
  private Machine one by one before deleting it.
- Theme: `lf set --global theme "<name>"` on the private Machine, then
  relaunch. An imported theme is a file in `$LF_HOME/themes/`; Ghostty.app's
  `Contents/Resources/ghostty/themes/` has many.
- A Wave's backlog: `open -g -b <bundle id> 'loopflow://<repo>/wave/<wave>'`. In
  one run it left the repository backlog showing; a click on a sidebar Wave
  row then selected the row below the one aimed at, and a relaunch reopens
  the last selected Wave. Store writes made with `sqlite3` behind the server
  reach the app only after a relaunch.
  The Portfolio: `loopflow://portfolio`. It lists Waves only for repositories
  under its folder (`$HOME/src`); a symlink there works, but a Task click then
  opens a second repository window for the symlinked path that stays on
  "Updating…". Sidebar Wave rows did not answer hook clicks.
- `lf desktop <tile-or-dashboard>` with `LF_DESKTOP` set to the bundle ID
  works in this mode (`lf desktop working-tasks`, `lf desktop back`).
- Navigate with `lf desktop goto <n>`, `working-tasks`, `back` and `forward`;
  `lf --task <id> desktop do details page=brief` switches the Task pane. A tile
  shows its workflow sentence only after its Task was visited in that window.
  `lf desktop do new-task` opens the New Task sheet, and `snap` lists a sheet
  as its own untitled window. Card clicks in the chooser preview reliably;
  Apply and Cancel answered one hook click in round 7 (Apply wrote
  `config.yaml`) after missing in earlier runs. If they miss, set the theme with
  `lf set --global theme`. Send Customize once: Done Editing takes its place,
  so a second click closes the editor again.
- Opening a Task changes it: a link to an unstarted Task places its checkout
  (the server then calls it `idle`), and opening a Task whose worktree was
  moved away puts the worktree back. Read `lf plan list --json` for what a
  row is drawn from.
- Relaunching: a window the app restores is titled with the bundle's name and
  stays on "Updating…" while the screen is locked; a link then opens a second
  window on the same repository and the two draw each other's selection. Before
  quitting, close the Portfolio and leave one repository window on a Task that
  is not finished. Stop the app by PID (`osascript` quit is refused while a
  sheet is up), `defaults delete <bundle id>`, relaunch, and use the window
  titled with the repository's name; if none appears in 15 s, open
  `loopflow://<repo>`. Never send a finished Task's link to a relaunched app.
- A theme set from the CLI reaches the running app. Close and reopen Settings
  a few times (`close`, then `menu Settings…`) to check the chooser's grids
  draw: a `LazyVGrid` there drew no cards, or a short Yours row, after a reopen.
- On a display someone is using, `open -n -g` keeps the app behind their
  windows and the hook works as it does locked. `screencapture -l <number>`
  shows what WindowServer composited (to tell an app bug from a `cacheDisplay`
  one), but after Settings is reopened under the same window number it fails
  with "could not create image from window".
- `tree <window>` prints the window's accessibility elements with frames;
  a lazy grid's cards appear there only once drawn.
- `drag <window> <x> <y> <x2> <y2>` sends down, twelve moves and up straight
  to the window, which drives a SwiftUI `DragGesture`: sidebar Task rows
  reorder this way. A system drag (`.draggable`/`.dropDestination`, the
  Working Tasks grid) starts no dragging session from synthesized events.
  What a drop sent is in the private home's `logs/lf.log`: grep
  `desktop.dashboard.move` for its `member`, `destination` and `side`, and
  `ok=` for the answer. To drop from a stale order, start a CLI
  `lf desktop dashboard move working-tasks/task:<id> --destination task:<id>`
  in the background and send the hook `drag` in the same command; the tiles
  take full `task_…` IDs.
- The hook directory is the one passed in `LOOPFLOW_QA_HOOK_DIR`; a leftover
  `open` can start a second instance polling it, so check `pgrep -f` for one
  app PID before sending commands.
- Sidebar row clicks did not select a Task; `open -g -b <bundle id>
  'loopflow://<repo>/task/<id>'` does.
- `osascript` quit hung with the screen locked; stop the app by PID.
- Run every command against the private repository through the env wrapper.
  If the installed `lf` or installed Desktop opens it, the live Machine
  registers the repository. Its repository and Wave Sessions then run under
  the live holder, and an installed-Desktop window on that path resumes them
  within seconds of a kill. Before teardown, check
  `lf desktop state --json` with `LF_DESKTOP` unset for windows on the
  private path. Close those windows, then stop the agents.
- Not reachable: hover, system drags, the jump menu (its shortcut needs
  a key window, and setting `navigation.palette = .search` draws nothing),
  popovers and sheets opened from a "+" (New Wave never appeared) and file
  panels. The in-process accessibility tree is empty, so there is no finding a
  control by name.

## Typing into a Session pane with the screen locked

In production mode a Session pane does get a Ghostty surface while locked.
Prepare a Session for a disposable Task (`lf resume --task <id> --prepare
--json`) with a stand-in `claude` that sets `/dev/tty` raw and prints each
`x`-terminated batch as hex. Select the Task by link, then `lf --task <id>
desktop focus -p session`; `desktop capture -p session` reads the provider.

- `terminal` (hook) makes the pane first responder and prints its screen.
- `key post <keyCode> <flags> <chars> [unmodified]` posts a keyDown/keyUp
  pair through the app's event queue; `key send …` hands it to the window
  instead. Flags are letters `s c o m`, plus raw device bits
  (`o+0x20` left Option, `o+0x40` right). Write `\r` and `\t` literally,
  with `printf '%s\n'`: zsh's `echo` turns `\r` into a carriage return,
  which the hook trims away.
- Locked, the window is never key, so AppKit skips `performKeyEquivalent`
  on the view and offers ⌘ chords straight to the main menu; Desktop's key
  monitor (which checks `isKeyWindow`) does not act either. `claims` asks the
  window first, as AppKit does for a key window, then names the menu that
  takes ⌘↩. `equivalents` lists every menu key equivalent with its mask
  and its `isEnabled`/`isHidden` as read before AppKit validates. SwiftUI
  command items read disabled there yet still fire, and a disabled or hidden
  item still consumes its chord, so neither state says who owns a key.
- A locked relaunch can leave both windows on "Updating…" and drop every
  `key post` while `key send` still reaches the pane. This happened while other agents
  kept the Machine busy and the main thread stalled every second (`main
  thread stalled` in the private `lf.log`). Run key scenarios on the first
  launch, before any relaunch, and use `key send` to confirm the responder.
- A Settings window opened under lock stalls the main thread for several
  seconds in AppKit's window snapshotter; hook answers then arrive late and
  out of order. Close it and send the next command once the last answer is in.
- Quitting and relaunching the app keeps the held provider: reopening the
  Task and focusing the pane again reattaches to the same process.
- A private Machine can be kept for the next run: `rm` its `lf` copy, copy
  the new build in and start `lf server run` again. A Task whose held step
  was running when the old server stopped comes back blocked ("process left
  no exit record"), and opening it does not unblock it: that is the route to
  a blocked Task's page and Brief.
- Window indices move whenever a window opens or the app restores one. Read
  the index by title from `snap` before each `click` or `close`
  (`awk '$2=="Portfolio" {print $1}'`). `lf desktop working-tasks` answers in
  whichever repository window is first; in a restored one it drew "Dashboard
  unavailable". Close Appearance and the Portfolio before quitting.
- Portfolio buttons answer hook clicks: Start on a Roadmap row runs the Graph.
  With the `LF_BIN` wrapper holding `help graph`, the row reads "Moving" until
  `touch <dir>/go`, then "Waiting".
- The app prepends the person's own tool directories (`~/.local/bin` …) to
  `PATH`, so a conversation it reopens runs the real `claude` in the private
  `HOME`. Put the stand-in in `$LF_HOME/bin`, which stays first.
- A Session's provider transition is written when the SessionStart hook
  reports. To get `started`, then `resumed`, have the stand-in read
  `--settings`, run `hooks.SessionStart[0].hooks[0].command`, and pipe
  `{"session_id":…,"cwd":…,"hook_event_name":"SessionStart","source":"startup|resume"}`
  into it. Then kill the provider: the pane reopens it with `--resume`. The
  transition is the `transition` column on `agent_sessions` and a
  `Provider transition:` line in `lf session history show <session>`.
- Connection bar: stopping the private server shows "Reconnecting…", then the
  relay's "Session unavailable…" with **Retry connection**. Killing the pane's
  `lf session attach` shows nothing, because the app starts a new relay within
  1.5 s. `tree 0` gives the bar's label and button frames. The hook's `press` is
  refused once the button hides.
- Composited pixels without Quartz in Python: a `swift` script calling
  `CGWindowListCopyWindowInfo` prints the window number for `screencapture
  -l`. A window behind others shows a stale Ghostty frame; read the terminal
  with `lf --task <id> desktop capture -p session`.
- Stand-in providers exit at once here, so a Session pane shows "Process
  exited" under its opening overlay. That is the stand-in, not the pane.
- Rows show Available and Busy from live conversations. Start each Task's
  work session with `lf checkout <id>` and a stand-in `claude` that stays
  running (see [session reads](session-reads.md)); attach a viewer
  (`script -q <log> lf resume --task <id>` fed by `sleep 3000 |`). Available
  follows the `Stop` hook. Busy comes only from the provider's terminal: the
  stand-in prints `\x1b]7501;id=turn:state=working\x1b\\` on a prompt and
  `state=idle` before `Stop` (Program Status, OSC 7501). A provider started
  before the stand-in learned that keeps the old code: quit it and reopen with
  `lf resume --task <id>`.
- The installed `lf` reads a branch private home when the branch adds no
  migration, so `lf desktop view show [state:busy|state:available]` from both
  binaries compares old and new order on one store.

# Settings window on an unlocked display

With the display unlocked, `open -n -g` and the hook still work behind the
person's windows, and `screencapture -x -o -l <window number>` returns the
composited Settings window (Forms included) even while it is not frontmost;
`snap` still comes back white. Get the number from a `swift` script calling
`CGWindowListCopyWindowInfo` filtered to the app's PID. A pane's window title
changes a few seconds after `return`; wait about 4 s before capturing. Dark:
`click 0 898 126` on Appearance at 960x648 is the Dark segment (`theme:` in
`config.yaml` confirms). `size 0 1400 900` gives the wide layout; the window
will not go narrower than about 760 pt.

Unlocked, the first switch click lands: don't send it twice, or the row
toggles back. A Reset under a row moves the rows below it, so read positions
again from a fresh capture. Release channel is the `stream` key. A Wave
destination's Applies to menu won't open through the hook, so drive a Wave
edit over the socket with `config.edit`
(`{"kind":"shared_wave","repo":…,"wave":…}`, `expected` the entries the
edit assumes: `[]` for an absent key).

# Settings window with the screen locked

The ⌘, window (`menu Settings…`) is a `NavigationSplitView` of grouped
Forms. Locked, `snap`, `frame` and a `CALayer.render` of the frame all come
back white below the title: the rows draw through RenderBox layers. Read it
as text instead.

- `views <window>` prints each view's window-space center, every text
  field's value (row values are `SelectionTextField`s) and the form's clip
  origin. A row whose y exceeds the window height is scrolled off; `click`
  there lands outside the window.
- Sidebar rows ignore hook clicks. Navigate with search:
  `field Search settings|context.paste`, then `return <window title>` opens
  the first match. An exact catalog key or title ranks first. The form's
  `NSClipView origin` in `views` shows the scroll in Project & Wave Config.
- Switch clicks toggle both ways on Settings rows (`yolo` On→Off wrote
  `yolo: false`). The first click after a launch is often swallowed.
- Use the placeholder printed by `views` in `field <placeholder>|<text>`,
  then `return <title>` to commit. A rejected value shows its error below
  the field.
- An explicit null in a text row shows as the placeholder `Explicit null`;
  choice rows put it in a popup, which `views` cannot read.
- Interrupted moves: with the server stopped, write
  `$LF_HOME/settings-moves/<sha256 of [destination, key] JSON>.json` holding
  `{"receipt": <a config.promote preview's review.receipt>, "undo": false}`,
  then start it again. `config.scope` offers `resume` on that slot.
- The Undo notice and the Refresh button are missing from `tree`, and the
  window's `undoManager` is not the one SwiftUI registers with. Click Refresh
  by position (the first click after a change is often swallowed).
  `frame` does draw the notice (bottom centre, "Reset <title> · Undo", gone
  after six seconds), but hook clicks on its Undo do nothing and `menu Undo`
  answers `refused` (the window is never key). `ContextSettingsWorkflowTests`
  performs that Undo.
- `field <placeholder>|` with nothing after the bar empties a field; Return
  then resets that declaration (a number row included).
- Killing the private server (by PID) shows "Loopflow server unavailable or
  owned by another account" at the top of an open Settings pane; the last
  reading stays and a typed edit is dropped. Start it again and the pane
  reconnects by itself within about 20 s; poll `tree 1` for that line.
  The server's PID: `ps -E -p <pid>` shows its `LF_HOME`.
- Personal config edits are in `$LF_HOME/config.yaml`. Project & Wave Config
  writes to the selected destination. Hand edits and a broken
  file reach the open pane within a few seconds.
- `size 1 700 480` clamps to 760x592. `views 1` then gives the sidebar
  wrapper (0–228) and each form section's frame (`_NSGraphicsView`), which
  shows overlap without a display; how it looks still needs one.
- Project & Wave Config opens on the active checkout. Menus (Applies to,
  Save in) don't open through the hook. `ContextSettingsWorkflowTests`
  drives destination changes.
- The hook's `tree` and `views` block the main thread for seconds; the
  matching "main thread stalled" lines in `lf.log` are the hook's.

# Driving sheets and captures with the screen locked

One capture per launch is slow. For a run with many states, add a loop to
`uiTestSnapshot()` in `LoopflowApp.swift` for the local build only and revert
it before committing: with an env variable naming a directory, poll it, and
for each `<name>.req` write `SnapshotService().snapshotWindow(window, …)` to
`<name>.png` and `window.attachedSheet` to `<name>-sheet.png`. Start
`DesktopServer` under the same variable so `lf desktop` works in `live` mode.

- The loop also needs every other visible window written out (`<name>-w<n>.png`):
  the Open Work window is its own window, not a sheet. Send clicks and keys to
  `window.attachedSheet ?? window`.
- Relaunch with `--args -ApplePersistenceIgnoreState YES --repo <path>`. After
  the first quit the bundle restores "no windows" and a later launch sits with
  none (`desktop state` lists `"windows": []`, the log shows only
  `config.theme`).
- With a sheet open, `osascript … quit` fails with "User canceled"; stop that
  one PID. `open -n` beside a live instance leaves two; check `pgrep` first.
- New Task: `lf desktop do new-task` opens the sheet. Type with
  `(sheet.firstResponder as? NSTextView)?.insertText(…)`; ⌘↩ and Esc work as
  `sheet.performKeyEquivalent(with:)` on a synthesized key event.
- A synthesized click presses SwiftUI buttons, sidebar rows and backlog rows.
  Post the mouse-up with `NSApp.postEvent` before sending the mouse-down
  through `window.sendEvent`: a text field or other control that tracks the
  mouse waits for the up event in the queue, and the app hangs without it.
- To type into a SwiftUI `TextField`, find its `NSTextField` by placeholder in
  the content view, `makeFirstResponder` it, then insert into the window's
  first responder (the field editor) and send Return.
- Menus cannot be opened or read: an `NSPopUpButton` behind a SwiftUI `Menu`
  has no items until it tracks. Change the repository's `graph:` to see the
  sheet on another workflow.
- With `LF_DESKTOP` set to the QA bundle ID, `lf desktop view 'task:<id>'
  --repo <repo>` opens its Dashboard in the QA app, and `lf desktop enter
  '<title>'` then selects the Task without opening a conversation. That is
  the way to an unstarted Task's pane: a `loopflow://<repo>/task/<id>` link
  opens its conversation, which claims and places it, and so does
  `lf open --task <id> --link`.
- A fresh `git init` directory with no conversation opens on "No planned Work
  in this repository"; **Open the repository conversation** starts the
  conversation and brings the page, whose backlog reads "Nothing is waiting
  in this repository." beside **New**. Filing a Task brings the page too.
- "Not filed." and "Not started.": stop the private server (`kill` its PID),
  wait five seconds, then `lf desktop do new-task`, type, and press File or ⌘↩.
  The sheet then shows "running …" with no step line. Start the server again
  and **Try again** starts the Task. An unwritable `.git` or a repository
  default naming a missing Graph ends in creation recovery (a notice, and the
  Task is filed), not in "Not started.".
- A SwiftUI `ScrollView` that meets the title bar comes back white from
  `cacheDisplay`, background included ("Not started." with no Task selected).
  To see it, build once with the scroll view padded 60 pt from the top; do not
  commit that.
- A stand-in `claude` must answer `--version` (exit 0) and then stay alive
  (`cat > /dev/null; while :; do sleep 5; done`). One that exits fails the
  Graph at its first step with "claude --version failed", and a repository
  conversation reads "Session ended."
- For what a released build does, install a second bundle whose ID does not
  end in `.dev`: it opens a repository's conversation on arrival, so a fresh
  repository shows its page and never the empty state.
- `lf desktop state --json` is one long document; read it through `jq`. A
  pane's `location.worktree` and `attachment` say where it points and whether
  it opened.
- A window's size comes back from the bundle's defaults. Before measuring one,
  quit and `defaults delete <bundle id> "NSWindow Frame open-work"` (or
  `workspace-AppWindow-1`); otherwise a frame from an earlier build is what
  opens.
- "Workspace did not open.": `open -g -b <bundle id>
  'loopflow://nosuchrepo/task/abc123'` opens the Open Work window on it.
- "Latest read failed." in the Files pane: open a started Task with its
  `loopflow://<repo name>/task/<id>` link, run `lf --task <id> desktop do files
  path=<file>` from its checkout, then `chmod 000` the checkout for a few
  seconds and restore it.
- A synthesized click does not give a SwiftUI `TextEditor` the keyboard (the
  backlog's brief editor), so text cannot be typed there; New Task's field
  works because the sheet opens with it focused.
- Moving a repository's `.git` away under an open window shows nothing: the
  page keeps its last read.
- Stopping the private server leaves its holder, the stand-in providers and any
  `lf task run` alive. List them with `ps -axo pid,ppid,command | grep
  <private dir>` and stop those PIDs, children first.
- Give the isolated `HOME` a `src/` directory, or the status line shows
  "Read …/home/src: No such file or directory".
- Launched while the private server is stopped, the app registers a launchd
  job for that Machine (`launchctl list | grep com.loopflow.server.`, the
  label ends in the socket directory's hash) and the server comes back on its
  own. To keep it stopped, `launchctl bootout gui/$(id -u)/<label>`; boot it
  out at the end too.
- Do not name the bare origin `<repo>.repo`: the repository conversation's
  checkout takes that path, and opening it fails with "git worktree add:
  worktree path already exists". (Useful when a real refusal is wanted.)
- Failure lines, each with the private server stopped (kill it, wait five
  seconds) unless said otherwise:
  - "…'s order not saved.": on a Wave's page (`lf wave create`, two `lf task
    create --wave`; a repository's backlog cannot reorder), select a row and
    press the up arrow. A read-only `.git` does not stop a rank.
  - "Some Work did not load.": server running, `lf desktop view 'wave:<real>
    or wave:nosuch'`. Three members give two tiles about 185 pt wide.
  - "Hidden paths were not saved.": a started Task's Diff tab, the sidebar
    toggle, a pattern typed into the "tests/, *.lock…" field, then stop the
    server and send Return.
  - "Diff settings did not load." and "Comparison unavailable.": stop the
    server, then open the Diff tab (from Files, with the sidebar open).
    Captures of this state take 20 to 30 seconds each.
  - "Conversation failed to open": select a repository or Wave whose
    conversation this launch has not opened, or press **Open conversation**.
  A broken `.lf/config.yaml` in the Task's checkout fails none of these.
- "File not read." in the Diff tab: `echo x > new.txt; chmod 000 new.txt` in
  a started Task's checkout, then open the tab. `chmod 644` and **Retry**
  reads it.
- "Skipped lines did not load." under a file's header: the Task's base needs
  a long file (commit one to the repository before `lf task create … --run`), two edits
  far apart in the checkout, then `chmod 000` the file and click an
  "N unchanged lines" row. The stream moves down when "Comparison
  unavailable." arrives, so capture first and take the row's position from
  that capture.
  A press within a second of the `chmod` can win the race and open the
  lines; press the file's other row. Open rows are gone after a relaunch.
- On an unlocked display that someone is using, launch with `open -n -g`:
  in `live` mode the window mounts behind the others and the capture loop
  and `lf desktop` work as they do locked. Starting a Task brings the app to
  the front once.
- A real screen capture of that window, title bar included, needs no focus:
  take the window number from `CGWindowListCopyWindowInfo` (owner name is
  the bundle's name, `kCGWindowIsOnscreen` 1) and run `screencapture -x -o
  -l <number> out.png`. This is the way to see a `ScrollView` that meets the
  title bar ("Not started." with no Task selected).
- `lf desktop do files path=<file>` follows a file: with another file being
  read it opens a tab and leaves the selection. The Read/Diff control is a
  menu, so a file's own Diff in Files needs a local-only line setting
  `store.mode = .diff` after `presentFile`.
- After a `chmod` back, "Comparison unavailable." goes on its own in 12 to 40
  seconds; wait for it before reading the stream.
- A capture right after a change in the checkout can take 15 seconds or more
  to arrive; wait for its `.out` before reading the image.
- The run's quit script stops the QA app by the PID `pgrep -f` finds for the
  bundle's full executable path, never `pkill`.
- `lf desktop do details page=diff` fails with "The Task file location
  changed" in the window a Task was started in (Task ea8659); quit, relaunch
  and open the Task by its link first.
- Stop the run's processes by PID (`ps -axo pid,ppid,command | grep <private
  dir>`), never by pattern.

# Terminal faces without focus

Ghostty panes render in a window launched behind others, so a glyph check
needs an unlocked display but no keyboard or focus.

- Production mode (no `-ui-test-mode`), isolated bundle, private Machine:
  `open -n -g --env HOME=… --env LF_HOME=… --env LF_BIN=… --env PATH=…
  "<bundle>" --args -ApplePersistenceIgnoreState YES --repo <repo>`, then
  `open -g -b <bundle id> 'loopflow://<repo>/task/<id>'`.
- `lf --task <id> desktop run "sh <script>"` (from the checkout, with
  `LF_DESKTOP` set) opens a Shell tab and runs the script in it. `desktop
  capture -p shell` answers "not a terminal"; take pixels instead.
- `screencapture -x -o -l <n> terminal.png` with `<n>` from `CGWindowListCopyWindowInfo`
  (owner = bundle name, onscreen, titled with the repository). Once the
  screen locks it fails with "could not create image from window".
- Personal Ghostty settings come from `$HOME/.config/ghostty/config` of the
  app's `HOME`; change it and relaunch the app (kill its PID) to compare.
- Locked, Ghostty's glyph path can still be measured offscreen: draw with
  CoreText into an alpha-only `linearGray` context with the flags
  `src/font/face/coretext.zig` sets (`setShouldSmoothFonts` = thicken) and
  sum the alpha.

# Diff and Files without clicks

A headless run's shell may lack Accessibility and event-posting rights:
`osascript` keystrokes fail with error 1002, and CGEvent clicks and scrolls
silently do nothing. `lf desktop` still selects Work and pages:
`lf --task <id> desktop do details page=diff|files|brief`,
`lf --task <id> desktop zoom --on -p files` (the details pane) and
`lf --task <id> desktop do files path=<file>`. Capture just the app's window
with `screencapture -x -o -l <CGWindowID>`; get the ID from
`CGWindowListCopyWindowInfo` filtered on the owner name. The ID changes on
relaunch. "could not create image from window" means the display slept:
`caffeinate -u -t 1` wakes it.

The Diff can't be scrolled without input, so put the scenario first. Use a
disposable repository with a `qa` Graph (see the Task setup in the qa skill), run
the Task once for a checkout, then edit its working tree. The Diff includes
uncommitted changes, so one edited file at a time is the whole stream. The
store reads again on file events. Twice a list stayed stale after a `git
checkout` of one file plus an edit to another; the next write to any file
cleared it.

Files' pane actions need `-p files` (`lf --task <id> desktop do files-find -p files`);
without it the command answers "Several panes are eligible". `lf desktop files
<path>[:LINE[-END]]` presents a file and builds jump history for `files-back` and
`files-forward`. A relaunch can restore with the session pane zoomed, which hides
Files while `desktop files` still answers `files`: `desktop zoom --off -p session`.
With the QA hook (see above): `field Find file|<text>` (or `Find in file`, `Search
checkout text`) types into the picker or Find bar, and `windowkey 0 - down|return|escape`
drives the focused field. `click` presses Buttons (Read, Edit, Diff, the sidebar
toggle; it toggles, so send it once). SwiftUI tap gestures never fire from the
hook in a window that isn't key: rail and outline rows and the update bar's
Open. `tap <window> <x> <y> m` (down and up through the event queue) is a
code-reader ⌘-click; the definitions peek's rows then answer `click`. A plain
press on the reader's text or gutter is AppKit's first click in an inactive
window and never reaches the view; `mousedown <window> <x> <y> [<x2> <y2>] [s|m]`
queues the drag and release and calls the hit view's own `mouseDown`, which
drives drag-selection, gutter line picks and ⇧-click ranges. The comment card's
field is matched by its placeholder (`field Comment on main.rs:L6 · working
file|<text>`, then `windowkey 0 - return`); `desktop capture -p session` shows
what Send to conversation typed, since `snap` draws no Ghostty pane.
`desktop files <path>:<line>` from another file is the check for landing in a
newly mounted long file (`scrolls` shows the clip's y).
`field` matches a placeholder set as plain or attributed text. `snap` shows
WebKit pages only right after a load and goes blank once the display sleeps;
`web <png>` takes WebKit's own snapshot and writes body text and `scrollY` beside
it, and `webscroll <y>` scrolls the page, which is how the settled HTML reload and
its scroll restore are checked. BSD `sed -i` writes `scratch/.!<pid>!<page>` and
renames it: a quick atomic-save check for the scratch rail.
`scrolls` lists every scroll view's visible rect and document size. It tells a
scroll that never happened from content too narrow to scroll: the code reader's
document must be as wide as its widest line. Put the wide line below a short
line 1 when checking sideways reveals. A shorter line 1 once hid a clipped
reader. To trace a SwiftUI task, append to a file under the private directory:
`NSLog` lines did not reach `/usr/bin/log stream` (in zsh, bare `log` is a
builtin). `sips --cropOffset` takes y, then x.

In-memory view state (the layout picker's `reviewLayout`, Source,
`DiffReviewState.sourceFiles`) and the change stepper (`]`) have no
control command. Use the QA hook above to click Source, the layout picker
or the stepper in an instrumented build.

A Dev build whose served reads take new fields (`task.file`'s `at`) needs a
branch server. To use real Tasks, copy the store into a private home
(`sqlite3 ~/.lf/loopflow.db ".backup <home>/loopflow.db"`, same for
`history.db`, and copy `config.yaml`). Then fence it off: run
`update task_auto set state='off'` in the copy, put stand-in `claude`, `gh` and
`launchctl` first on `PATH`, and set `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` to
`http://127.0.0.1:9`. Tracker tokens live in the keychain, not the home.
`<home>/logs/linear-requests.jsonl` should show only `"outcome":"failed"`.
Start `lf server run` from that environment and open the bundle with
`open -n --env …` for each variable. Building the bundle runs
`scripts/third_party.py package`, which fails when `swift/Package.swift`
changed without `uv run python scripts/third_party.py refresh`.

# Terminal links (⌘-hover and ⌘-click)

Works on an unlocked display with the window behind others; no real pointer.

- Private Machine, disposable repository with the `qa` Graph, and
  `.lf/qa/link-standin.py` as `bin/claude` (set `LINK_QA_MK` in the provider's
  environment or edit its `MK`). Write `$MK/links.txt` before the Task starts:
  a stand-in that finds no file exits 1, and the conversation restarts a minute
  later. `touch $MK/print` reprints after an edit.
- `lf task create '<words>' --run` started from an `env -i` wrapper gives a
  held terminal with no inherited `TERM_PROGRAM`; line 1 then shows what the
  held terminal set (avoid dumping the full process environment, which carries
  `LF_TRANSPORT_CONTROL`).
- Build the isolated bundle with `QAHook.swift`; open the Task by link and
  `lf --task <id> desktop focus -p session`. `link hover <col> <row> [pane]`
  and `link click …` drive the view's own `mouseMoved`/`mouseDown`/`mouseUp`
  with ⌘ and print the classified target (`feedback=`, with query/fragment
  omitted), the cursor (`hand`, `not-allowed`) and whether the terminal kept
  first responder. `linkstate` lists every terminal. Refusal notices appear in
  Desktop's bottom Notice bar.
- Rows: the hook estimates cells from padding and cell size. In zoomed panes
  and Dashboard tiles it can be one row off, since the reflowed grid differs
  from the background window's stale frame. Hover first and read `feedback=`
  before clicking. A soft-wrapped link answers on either row.
- `desktop capture -p session` reads the grid; `screencapture -l` of a window
  behind others can show garbled or stale glyphs. `caffeinate -u -t 2` before
  a capture that fails with "could not create image from window".
- A web or plain-URL click opens the person's default browser; keep those to
  one. An external scheme (`x-lfqa://…`) opens a sheet: `snap` lists it as its
  own window and `click <sheet> <x> <y>` presses Cancel or Open.
- Remote: a second private home ("mini") behind a stand-in `ssh` (see
  [remote Task workspace](remote-task-workspace.md)); `lf task move` the
  unstarted Task, then `lf task run`. Edit mini's checkout before a click to
  tell its bytes from a laptop copy. For skew, point mini's `lf` wrapper at a
  copy of the installed `lf` and restart only mini's server.
- Teardown: the app by PID, then each stand-in, `server connect`, holder and
  server under the private paths, children first. A held step on mini can
  start a fresh holder while its server stops; list again before deleting.

# Telemetry window (Go → Telemetry)

Test mode opens no secondary window: `LOOPFLOW_UI_TEST_VIEW=telemetry` only
captures a Telemetry window the bundle's saved state restored, else it prints
"target window did not open" to stderr (run the bundle's executable directly to
see it; `open` drops it). Launch in production mode with the QA hook, send
`menu Telemetry`, wait about a minute for the reads, then `snap`. A theme set
with `lf set --global theme` reaches the open window.

Real history: `sqlite3 'file:~/.lf/loopflow.db?mode=ro' ".backup <home>/loopflow.db"`
(and `history.db`) into a private `LF_HOME`. That copy holds `provider_tokens`;
delete the home when done. Usage rows are `session_events` with
`kind='captured'`; the `preserve_capture_delete` trigger refuses deletes. Drop it
to trim, then recreate it from the source schema, or the server refuses the
store as a different schema. `session.usage` answers over 32 MB (`MAX_BULK`)
fail with "server message exceeds its carrier limit". 30 days on the main
laptop was 55 MB; 3 days (20 MB) fits.
