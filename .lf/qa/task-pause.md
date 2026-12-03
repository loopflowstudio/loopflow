Read when the change touches `lf task pause`, `lf task run`, worker teardown or what a paused Task reads.

# Pausing a real build

A real Claude worker running real `cargo` shows teardown better than a stand-in.
Keep the real `HOME` (Claude's login lives there) and give only `LF_HOME` a
private directory. Strip every inherited `LF_*` and `CLAUDE*` variable in a
wrapper (`CLAUDE_CODE_CHILD_SESSION` leaves the worker without a transcript):

```zsh
exec env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  $(env | grep '^CLAUDE' | cut -d= -f1 | sed 's/^/-u /') \
  LF_HOME=/tmp/lfqp/home LF_BIN=$BRANCH_LF $BRANCH_LF "$@"
```

Make a repository with a bare origin, `planning: {provider: git, personal: true}`,
`agent: claude` and `graph: qa` (`- compile`, `- step: demo`, then `- breakpoint`). Don't
call the skill `build`: a builtin Graph has that name and the run fails with
"graph cycle detected". Make the skill run
`cargo build --manifest-path slow/Cargo.toml` in the foreground. Give the crate a
`build.rs` that sleeps 240 s. Claude's Bash tool kills a foreground command at
its timeout, so tell the skill to use 10 minutes. Start `lf server run` before
creating Tasks.

Task checkouts are made from the commit that was current when the Task was
created. After you push a Graph fix, run `git merge --ff-only main` in each checkout.
Two Tasks running `lf task run <id>` one after the other put two
`build-script-build` processes up within about 30 s (`pgrep -f build-script-build`).
Each process chain is worker `claude -p` → `zsh -c` → `cargo` → `build-script-build`.
The primary `claude --name <id>` runs beside it. macOS `ps -o sess` prints 0, so
check survivors by PID.

After pause, `lf task status` says “Paused” at the saved Graph step and shows
the same primary Session. Send a steer to that conversation and check that it
receives the turn while the Graph stays paused. In `lf task list --json` the owned Task has
`section: working`, `run_control.held: true` and `working_group: active`. An auto Task beside it stays
under Shipping. Both count toward Working on Mac and iPhone.

The served answer to `task.pause` can read `pausing (Graph run … is finishing)`
while the CLI waits and prints `paused`. Read `lf task status` a moment later.

# Working groups and the open conversation

Call the Graph `hold` so the builtin `build` Graph continues using its `qa`
skill. Define `hold` as `- step: demo`, `- breakpoint`, then `- compile`. A Task
parked at `after-demo` reads Active, a pause during `compile` reads Idle,
and a Task running with auto on reads Shipping in `lf task list`.

Each primary `claude --name <id>` first stops on Claude's "Adding a new
directory" dialog for the main checkout, so a steer stays undelivered. Answer
it with `lf resume --task <id>` in a PTY: wait about 6 s, send `ESC [ B`,
then Enter, and disconnect. The first turn then reads the steer as direction
on record (`lf session steers <session> --json` shows `delivered_at`).

With the screen locked, the `LOOPFLOW_UI_TEST_MODE=live` snapshot in
[desktop](desktop.md) shows the sidebar groups and the Task bar. Rebuilding
`lf` while the private server runs makes Desktop answer "another executable
still answers": restart the server on the new binary first.

To select a Task in the live-mode Dev bundle, open `loopflow://<repo name>/task/<id>`
with `open -g -b <bundle id>` a few seconds after launch. `lf open --task <id> --link`
prints a title line before the URL, so don't pass its output to `open`.

# A landing stop

To see Active versus Shipping with a merge ahead, add a Graph `landing`
(`- compile`, `- cmd: land`, `- cmd: help task`), push it, and start a Task
with `lf task create '<words>' --run --graph landing` (`--graph` needs
`--run`). With auto unset the running Task reads Shipping, which is correct
because an unset auto merges. Only `lf task auto off` makes the landing a
human stop, and the Task then reads Active. After compile, the Task waits at
`land` and stays Active.

# Stopping the private home

Any branch `lf` command against the home registers a launchd job,
`com.loopflow.server.<socket hash>` (plist at `$LF_HOME/server.plist`), so a
killed `lf server run` comes back. The server's recovery also restarts killed
primaries, and their hooks restart the server. Run `launchctl bootout
gui/$UID/com.loopflow.server.<hash>`. Then check each PID's `LF_HOME` with
`ps eww` and `kill -STOP` the holder, the server and every
`claude --name <id>` together before sending TERM and CONT.

# Reading the workflow control

The Mac and iPhone bar read `task.get`: `result.overview.graph.control`
(`{action, label}`, e.g. `run` / `Run: compile`) and `.sentence`, beside
`result.row.lifecycle` and `.working_group`. Send it over the socket from
`lf server status` with the full envelope (see
[served launches](served-launches.md)). `task.run` needs `approve`.
A Task with no Graph has `overview.graph: null` and the app uses the
default Graph's Run control. Put the first step
in a sub-Graph (`- inner`, with `inner.yaml` holding `- compile`,
`- step: demo`, `- breakpoint`) to see the grouped name: `graph.list` gives
`workflow.start` `Run: inner`. A refusal should come back `conflict`;
`outcome_unknown` makes the apps add "It may have happened".

A private home last migrated by an earlier branch build refuses a build whose
merge from main added a migration ("migration history or schema differs").
Make a new home rather than reusing it.

# Run from a paused position

Pause a `runfirst` Graph (`- compile`, `- step: demo`, `- breakpoint`) during
compile. Check that `task.run` starts a new build in the same checkout.
For a paused breakpoint, check that the highlighted person marker stays on the
breakpoint. Send the saved arrival in `task.run`, the same action as ▶. Check that it
consumes the arrival without another review wake. Check that the previous
run changes from **Breakpoint** to **Completed**, and that it shows the
successor ID when a new run starts. Its diagram still marks the saved
breakpoint. Repeat with Auto on and check that it crosses subsequent
breakpoints. At a landing stop with Auto off, turn on Auto to land.

When a command drains into a breakpoint during pause, check that the primary
stays quiet. Open its conversation and send a prompt. The review arrives on
that turn and the workflow still highlights the paused breakpoint.

To see what a held review hands the conversation without a provider login,
have the stand-in `claude` write `env | grep '^LF_\|^CLAUDE_CONFIG'` and its
argv to files before `exec sleep 900` (macOS hides a platform binary's
environment from `ps eww`). A held-terminal restart or reopen then shows no
prompt after `--`. Run the hook settings' `__context-block --moment start`
command from the checkout under `env -i` plus that captured environment,
with `{"session_id":…,"hook_event_name":"SessionStart","source":"startup","cwd":…}`
on stdin: its `<lf:steers>` block carries the review, and
`lf session steers <session> --json` then reads `pending: 0`.

To stop the private home from zsh, put the PIDs in an array (`P=(…); kill -STOP $P`).
A scalar `P="1 2"` is one word in zsh and `kill` answers "illegal pid".

# Clicking the workflow track on the Mac

Use the hook route in [desktop](desktop.md) ("Driving the app with the screen
locked") with a Graph of sub-Graphs whose single step is `cmd: help graph`.
Have the `LF_BIN` wrapper hold that step until `<dir>/<checkout basename>` exists.
`- graph: forge`, `- breakpoint: review`, `- graph: finish`, `- graph: settle`
gives a chip reading `forge · help graph` and three step buttons. At 1500 pt the
bar sits at y = 56 pt: ▶/⏸ at x = 268, Auto at 1440, ✓ at 1474. Step buttons and
the chip move with the chip's text, so read their x from a fresh `snap` first.
Narrow the window with the hook's `size`: at 700 pt the bar folds to ▶ + chip.

A held `cmd:` step drains on pause (it is an lf command, possibly a mutation):
the chip reads `Pausing: <step>` until the go file is touched. Use an agent step
for a pause that stops the step at once.

`click` on ▶/⏸, ✓ and Undo can land without effect; `drag` with the same start
and end point reaches them every time, and selecting a sidebar row needs it too.
A `env -i` wrapper drops `LF_DESKTOP`: pass it inside, as
`env.sh LF_DESKTOP=<bundle id> lf-branch desktop state --json`, to read which
Task the window has selected.

Complete posts a Notice whose Undo lives for six seconds; at 1500×900 Undo sits
at (811, 863). Send ✓ and Undo from the same shell command about a second
apart; a `snap` between them can outlast the Notice. Undo reselects the
reopened Task. The hook's `tree` doesn't list the bar's controls. Use a stage
button on the track or **Start from…** in the Task context menu.

`sips --cropOffset` crops from the center on macOS. To cut the bar out of a
snapshot, use a small Swift `CGImage.cropping(to:)` tool.

# Natural stops from the CLI

To reach every natural stop without an app, use three command-only Graphs
behind the hold wrapper: `- cmd: help graph`, `- breakpoint: review`,
`- cmd: help task` for a breakpoint; `- cmd: help task`,
`- cmd: help graph` for `end`; and `- cmd: help graph`, `- cmd: land`,
`- cmd: help task` with `lf task auto off <id>` right after `create --run`
for a landing stop. Start the pause in the background (`( lf task pause <id> & )`):
it waits for the drain, and macOS has no `timeout`. Touch the go file, then read
`lf task status <id> --json` at `graph.control` and `graph.sentence`. For a run
that never paused, make a second Task on the same Graph: an unset auto completes
it at `end`. For the auto-on case, run `lf checkout <id>` and then `lf task auto on <id>`
on a `create` without `--run`. Primaries on a `exec sleep 900` stand-in are
reparented to launchd when the server stops, so find them with
`lsof -a -d cwd -p <pid>` (cwd `<repo>.agent`) and stop them by PID.
