Read when the change touches `lf repo tracker`, the `tracker:` config key, hub plan exchange or Wave Project edits.

# Tracker

With no hub or tracker, `lf repo tracker` reads `Plan: this Machine.` before
and after adding an origin. Create a Wave and a Task, run `lf task sync`,
and check the bare origin with `git for-each-ref refs/loopflow/plan`. It
should print nothing.

`lf config get repo.tracker` reads your `.lf/config.local.yaml`; pass `--shared`
for the committed `.lf/config.yaml`. A dotted set
(`lf config set --shared repo.tracker.linear.team T`) writes the released
`planning: {provider, …}` shape. Quote numeric Asana team IDs (`"'1209'"`):
YAML reads them as integers.

Linear status needs no Linear login: an `origin`-less repo with a Linear team
queues every create and `lf repo tracker` lists them as open, with the reason.

The served route is `repo.tracker` with `{"directory": …}`; send it after
`hello` on the private server's socket (see `server.md`).

An installed `lf` older than #1957 writes `task_changes`, not
`tracker_actions`, so its Tasks never show as open actions to a branch build.
That skew is #1957's, not a vocabulary rename's; compare against an `lf`
built from main for mirror-table checks.

The `sqlite3` CLI here refuses `-readonly` on a WAL store (error 14); read with
Python: `sqlite3.connect("file:…/loopflow.db?mode=ro", uri=True)`. With no `lf`
running there may be no `loopflow.db-shm`, and `mode=ro` then fails with
"unable to open database file"; a plain `sqlite3.connect(path)` works then.
Queued tracker work is the `tracker_actions` table (`kind`, `phase`, `error`,
`project_id`, `task_id`).

For two Machines, use separate homes and Machine servers with checkouts
bound to the same repository ID. Name mini as the laptop's hub. The
`the_later_change_shows_on_both_machines_through_the_hub` test in
`rust/loopflow/tests/machine_commands.rs` exercises this setup with a bare
origin, an SSH stand-in, a hub outage and a lost apply reply.

* Create a Task on the laptop. Run `lf task sync` there and check mini's
  `lf task list` so the assertion also exercises repository selection.
* Disconnect the hub route and save locally. After an exchange attempt,
  `lf repo tracker --json` shows the error, failing time and unsent count
  under `hub`. Restore the route and watch the count drain.
* Create a Wave named `design` on both Machines while disconnected. After
  reconnecting and `lf task sync`, both Machines list one `design` under the
  hub's id, with each Machine's Tasks and notes under it.
* For concurrent claims, use
  `of_two_claims_made_apart_the_first_holds_on_both_machines`. For imported
  direction, use `the_owner_server_picks_up_a_steer_from_its_hub`.

Without the test, one stand-in `ssh` drives real `lf machine add mini`,
`lf machine hub mini` and every exchange: route by the host argument
(`mini`, `laptop`) to that home's `HOME` and a `~/.local/bin/lf` wrapper
exporting its `LF_HOME` and `LF_BIN`, exit 255 when a `down-<host>` flag file
exists, and `exec bash -c` the last argument. Log the caller
(`ps -o command= -p $PPID`) to see that only `lf server run` dials. The
remote command is several lines ending in `exec 'lf' 'server' 'connect'`;
strip it before wrapping it in `{ …; }`, or a leading `;` line exits 2 and
the laptop reports "mini runs lf …, which cannot take this operation". To
skew the plan protocol, pipe the hub's stdin (or stdout) through
`sed -u -e '/"plan.apply"/s/"protocol_version":1/"protocol_version":2/'`
(and `"plan.changes"`, `"not_taken"`, `"more"`); a bare substitution also
rewrites the connection handshake. A fresh hub with no bound checkout shows
the `lf config repo --bind` step on the hub line; run it in mini's clone.
A third Machine written by the installed `lf` (it pushes
`refs/loopflow/plan/*`) joins the same way after `lf machine add mini`.
A held `plan.watch` connection (`lf-branch server connect`, a child of the
spoke's server) outlives the `down-<host>` flag: edits keep crossing through
it. To cut the hub, set the flag and kill that child by its PID. A hub with no
checkout clones the origin into `~/src/<origin name>` on the first exchange.
With a tracker set, the spoke's `lf repo tracker` reads mini's saved queue:
a new Task reaches mini at once and its queue in about 3 s, but shows in the
spoke's reading only after the next poll (about 15 s). `lf task sync <id>`
on the spoke runs on mini over SSH; mini's refusal prints as `on mini: …`.
A spoke without tracker configuration can create and edit Tasks in the
shared plan. The hub's checkout chooses the tracker and the hub sends the
changes.

A third, returning Machine: write its home with the installed `lf` in its
own clone of the same origin (Linear team set, a Wave, a Task, a note; it
pushes `refs/loopflow/plan/*` to the origin), start the branch server with
the stand-in `ssh` on its `PATH`, then `lf machine add mini` and
`lf machine hub mini`. Its own repository id conflicts with mini's: the hub
line names `lf config repo --bind <mini's id>`. After binding, compare
`lf task list` with `lf wave status <wave>`: Tasks made before the bind keep
the old id locally (`tasks.repository_id`) and only Wave-scoped reads list them.

`lf repo tracker --subscribe --json` watches the local store. Stop a
background subscription by its PID.

A Task missing from the Machine can be fetched from Linear. Asana reports
that its Tasks are not fetched yet. `lf task run <id> --explain` previews
local state. Off a TTY, `lf task show` prints JSON. `lf task list` shows the title.
`lf server status` already prints compact JSON. The planning previews
`lf --explain task create|update|move …` need no registry.

For a returning user on a stacked branch, the installed `lf` may be newer than
the branch base and its store refuses the branch ("migration … is unknown").
Build the base instead: `git worktree add --detach <dir> <base>` and
`CARGO_TARGET_DIR=<other dir> cargo build -p loopflow --bin lf` (about four
minutes), write the home with it, then open it with the branch.

A Wave has exactly one Project, made with it (`ProjectId::for_wave`, the
Wave's UUID); a Task's Wave is its Project's. Read both in `loopflow.db`:
`projects(id, wave_id, project_name, status, external_project_id)` and
`tasks.project_id`; `tasks` has no `wave_id`. The plan's demo runs offline:
`lf wave create billing`, `lf wave create billing/refunds`, `lf task create
--wave billing/refunds 'x'`, `lf task move <id> --wave billing`, and
`lf wave status <wave>` prints `Project   <name> (local|linked) · <status>`.
For a returning user, write the home with the installed `lf` (it names a child
Wave's Project `billing/refunds`; the branch names it `refunds`), then open it
with the branch. Every recorded Task keeps its Wave. A second clone on another
home lists each Task under the same Wave after hub exchange. Run `lf task sync` on the spoke after moving a Task.

A Wave's queued tracker actions are rows in `tracker_actions` (`kind`,
`phase`, `project_id`, `task_id`, `value_json`, `error`); with a Linear team
set and no login, Task actions stay `queued`. Nothing queues a Project
`create`: `lf wave create` and `lf wave plan connect <wave>` make the Project
in the tracker before they return; `lf wave sync` (and served `wave.sync`,
Desktop's five-minute clock) never makes one and succeeds with no login. With
no login, `lf wave create x` exits 1 with "wave/x has no tracker Project yet:
No Linear credential found… Run `lf wave create x` to make it", yet the
Wave is recorded and committed, its Project unbound. `lf wave status x` then
prints "not in Linear yet; `lf wave create x` makes it" under the
Project line (also for a Wave made before the team was set, renamed, or
upgraded); the same sentence is `project.value.unbound` in `--json`,
`wave.sync`, `wave.plan` and `plan.list`, null with no tracker. An Asana
repository (`repo.tracker.asana.team "'1209'"`) reads the same with "Asana";
`lf wave plan connect` there asks for a Linear login. A second create makes
no second commit. Rename
and removal of an unbound Wave leave no Project rows in `tracker_actions`.
Served `wave.create` returns the same message as `outcome_unknown` with ";
inspect the affected work before retrying" appended. Copy `loopflow.db` to
read it: `?mode=ro` on a live private home fails to open.

For the upgrade, write a home with the installed `lf` (team set, a Wave and
a Task: `lf repo tracker` lists the Wave's `create` and the Task's), then run
any branch command on it: the Project create is `retired` ("Wave Projects
are created by lf wave create or lf wave plan connect") and only the Task's
remains open. The installed `lf` at v0.16.0 opens fine under the branch.

Without a Linear login no command links a Wave's Project. To see what a
linked one does (status line, its URL, a rename's `project_name` action),
write the link the tracker read would: set `projects.external_project_id`
and insert a `tracker_projects` row with the same `id`, `repo` (the
`/private/tmp/…` spelling `waves.repo` holds), `tracker` `linear` and a
`url`. `lf wave status <wave>` then prints `(linked)` and the URL under it.
This skips the tracker read itself, so it shows the branch's handling of a
link, not the import.

To check a Wave received without its Project, send a `plan.apply` with the
Wave's `wave_name` and `wave_parent` fields. `lf wave status` shows
`Project   none` until its first Task makes the Project.

To see what the branch does to this Machine's real data without touching it,
copy the store with SQLite's backup API (`sqlite3.connect(src).backup(dst)`)
into a private `LF_HOME`, and run the branch `lf` under `sandbox-exec -f` a
profile of `(allow default)`, `(deny network-outbound (remote ip))` and
`(deny file-write* (subpath …))` for the real checkout and `~/.lf`. Run it
from the real checkout: Waves belong to a repository by path, so a clone
lists none. Its first command applies the branch's migrations; the Linear
credential then fails to read, so every tracker action stays queued and
`lf repo tracker` lists what an upgrade would send. Delete the copy after
(about 1.4 GB with its backup).

`lf wave plan connect <new wave> <project>` with no Linear login fails at the
credential before it touches the Wave: no Wave, commit or queued action is
left. To see what a failed connect leaves, compare `lf wave list` and
`lf repo tracker` before and after, and read `tracker_actions` from a copy.

There is no Linear stand-in for a release `lf`: `LINEAR_BASE_URL` is a
constant, and reqwest verifies TLS with the macOS platform verifier, so a
local HTTPS proxy needs a keychain trust change (a prompt). A successful
connect or reclaim is reached only by execution's simulated-Linear tests
(`ops::linear::task_planning_tests::connect_*`).

What a removal leaves for the tracker shows offline: complete a Task in a
Wave, `lf wave remove` it, run any save (`lf task create 'x'`), then `lf repo
tracker`. A completed Task left in a removed, unlinked Wave's Project has no
open actions (retired "its Wave was removed"); with the link written by hand,
its `create` stays queued for the linked Linear Project. Do it once with the
team set before the Wave, once with it set after the removal.

A released Wave with two Projects (a chapter) is the slice-8 upgrade case.
The installed `lf` has no command that makes a second Project, and `lf wave
plan bind` refuses one ("Wave already has a different configured Project").
Make it arrive instead: before setting a tracker, push a `projects/<proj_…>.json`
record for the Wave (fields `project_wave`, `project_slug`, `project_name`,
`project_status`, stamped by another `home_<32 hex>` with a later `at`) to that
Machine's ref on the development build that wrote Git plan refs and run
`lf task sync <id>`; `lf wave status` lists it as
`historical`. Then set `repo.tracker.linear.team`, commit, push and save once:
the installed `lf` queues one Project `create` for the Wave's own Project and a
Task `create` per Task. Copy the home (`cp -R`), then run any branch command
on it. A Task record pushed the same way, with `task_project` naming the second
Project, is how a released writer's Task in that Project arrives at a branch
Machine.
