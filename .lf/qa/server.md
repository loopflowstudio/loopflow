Read when QA runs a branch-built `lf`, its server or a private Machine (`LF_HOME`).

# Private Machine

In a shallow checkout the build panics ordering migrations (`CREATE INDEX
… graph_processes …`), and `rust/loopflow-storage/migration-order.txt` lags
main. Deepen with `git fetch --shallow-since=<months ago> origin main`, write
`_migration_order(Path('.'))` from `scripts/test_task_installation.py` to a
file (import with `sys.path` on `scripts/`) and build with
`LOOPFLOW_MIGRATION_ORDER=<file>`. When an earlier build of the same base is in
`target/`, its `target/debug/build/loopflow-storage-*/out/migrations.rs` already
holds the order: `grep -o 'version: "[^"]*"'` it into the file.

For live server QA, build `cargo build -p loopflow --bin lf`, then use a fresh
Git repository with a local Git identity and a private `LF_HOME`. Put Desktop
QA homes under a short path such as `/tmp/lf-qa-*`: macOS
`$TMPDIR` can exceed the Desktop Unix socket path limit even though the shared
server uses a short hashed socket. Use that built
binary for every command below. Unset inherited
`LF_*`; close CLI stdin. A private Machine initializes through ordinary commands:
`lf task create --title 'Recover a report' --request-id qa-report --json`.
Create `$LF_HOME` first: in a missing home `lf server run` exits at once and
`lf server status` says only "No such file or directory". Run `lf server run` in the foreground and read its socket from `lf server status`;
the socket is hashed under `/tmp`, not inside `LF_HOME`. Speak the documented
newline JSON protocol, disconnect before an answer, then look up
`lf server receipt qa-report --json` before retrying identical content.
Commands that print "Opening loopflow://…" (`lf desktop view`) leave the
private Machine: the installed app opens the repository under the real `~/.lf`.
Stop every server and holder launched for the walkthrough: a private home's
`lf holder run` outlives its server, and the providers it holds are its direct
children. For input and resize checks without a provider login, hold a real
shell with `lf desktop shell <task> --id <id> --create [-- <command>]` in a PTY.

A private home keeps two SQLite files: `loopflow.db` (state, inputs as
`captured` `session_events` with their newest ended turn) and `history.db`
(`session_history`, observations; `turns`, one row per turn with Task, skill,
Graph, step, model, token and final-message columns). Read them with `?mode=ro` while a writer may be open:
`immutable=1` skips the WAL and shows a stale file. For an upgrade check, record
turns with the installed `lf` (`lf -b <skill> '<message>'` records a batch
Session with one turn; `session resume` takes no `--message`), copy the home, then open it with the
branch: `lf session history <id>` is empty until `lf machine prune` or the
branch server's start-up pass moves the old rows. To make a history write fail,
hold `BEGIN EXCLUSIVE` on `history.db` from Python. A process's first write
then waits about 5 s (a 2 s busy timeout, retried by
SQLite's WAL path) and logs one `recording gap: history.db: …` line; its later
writes fail at once, at debug. Sample the
branch `lf` itself (`$LF_BIN …&`), not a shell wrapper's PID. Set `LF_BIN` to
the branch binary for every turn: hook settings name `LF_BIN`, else the
installed `lf`, whose hooks write history rows (transitions) into `loopflow.db`.
`lf machine prune` moves them, which is the upgrade skew, not a branch bug.

# Loopflow's local server

Build `cargo build -p loopflow --bin lf` and use that binary for branch QA.
For write scenarios, use a temporary Git repository with a local Git identity,
an isolated `HOME` and `LF_HOME`, and no inherited `LF_*` caller variables.
Set `default_agent: codex` in its `.lf/config.yaml`. Create real records with
`lf task create --title ... --json` and `lf session resume --prepare --json`;
`--prepare` creates connection data without starting a provider. For an upgrade
scenario, prepare a Session with the installed binary before opening the same
state with the branch binary. `lf -b graph <name>` runs a command-only Graph
(`- cmd: help`) in place with no server; run it in a checkout adopted by
`lf task create --worktree <path>` to give that Task Graphs. A `cmd:` step must
name a real `lf` command (`version` is not one). To keep a Graph live, give it
a skill step run by a stand-in `claude` that `cat > /dev/null`: `-p` stream-json
keeps stdin open, so the step runs until you kill the stand-in. The stand-in
must answer `--version` and `auth status --json` and exit first: a launch runs
both, and one that reads stdin hangs the step at `claude --version`. macOS has no
`setsid` command; detach with Python (`os.fork()`, `os.setsid()`, `os.execvp`).
A skill step is `- step: <skill>` with the skill at `.lf/skills/<skill>.md`.
Bare `lf task run` on a Graph with no interactive step approves Auto-Ship, so
after `lf task interrupt` the next read's recovery starts
`lf --task <id> ship` and a fresh Graph run: run `lf task hold <id>` before
checking that an interrupt leaves the Task stopped. A home written by an
earlier draft of this branch's migration is refused ("checksum does not
match"); build the returning home with the stack base or main instead. Start
`lf server run` for that home before the base binary's `lf -b task run` too:
without one it registers a launchd `com.loopflow.server.<hash>` job for the
temporary home (`launchctl bootout gui/$UID/<label>` after checking its
`LF_HOME` with `launchctl print`).

Run `lf server run` as a child with closed stdin; get its socket from
`lf server status`. Use the current revision's newline JSON protocol in
`rust/loopflow/src/server/README.md` over that Unix socket. Exercise Swift
encoding with the built `Loopflow` library's `ServerClientMessage` and
`ServerOperation`; this checks live interoperability, not Desktop UI behavior.
After building Desktop, compile a standalone probe importing `Loopflow` with
`swiftc -I swift/.build/debug/Modules .lf/scratch/probe.swift swift/.build/debug/Loopflow.build/*.swift.o -o .lf/scratch/probe`.
Send its encoded messages to the private socket and decode the live results
with the production DTOs. Plan reads take a positional Wave:
`lf plan board <wave> --all --json`; global `--wave` is context that `--all` ignores.
Check the resulting state through the CLI as well as the socket. Dashboard
queries accept `task:<id>`; hide/show members use that same selector.
`lf desktop layout query:<id>` already prints JSON and takes no `--json` flag.
Save Dashboard slots with `desktop.dashboard.slots`; `desktop.layout.save`
accepts Task, Wave and repository pane layouts. A Task layout holds one Session,
shell and browser pane and includes its `work` key and current `revision`.
Paged Session reads return `entries` and `next`; the unpaged `session.list`
subscription returns an array. Stop and reap every server child,
including on failure; no service installation is needed for this isolated run.

# Loopflow server

Build the branch with `cargo build -p loopflow --bin lf`. Start that binary's
`server run` with an isolated `LF_HOME`, after removing inherited `LF_*` from
its environment. `server status` reports its socket. This leaves the installed
service alone; stop and reap the foreground server when finished.

Drive newline-delimited JSON over that socket, using the hello, subscription,
request and checkpoint shapes in `rust/loopflow/src/server/README.md`.
Never open a copy of the Machine's own store with `lf`, a read included:
`lf session list`, `lf session history`, `lf task status|list|show`,
`lf wave status|list|show` and `lf plan list` run recovery first
(`ops/recovery.rs`), which follows the real worktrees and PIDs the copy
records. It starts `lf task run <id>` in the real checkout of any Task whose
run's carrier has exited, and can stop a headless agent the stale copy takes
for orphaned. A copy
(`sqlite3 "file:$HOME/.lf/loopflow.db?mode=ro" ".backup <copy>"`) is for
`sqlite3` only: counts, `EXPLAIN QUERY PLAN`, timing a statement. For
returning-state checks, build the earlier state in a private home with the
installed `lf`, then open that home with the branch. Never seed rows through
internal APIs, keep probe files in the current checkout, and restore its prior
file bytes and index entries.
Comparison bases accept `parent`, `head` or a resolved commit SHA, not `HEAD`.

For typed subscription events, open `task.get` with `resume: null`, then use
`lf comment <task> '<message>'` to create a real steer. Its `comment` includes
the stored provenance markers: compare the whole entry with
`lf task show <task> --json` at `comments.comments`, not just the input text.
`lf comment` writes; it is not a thread-reading command. Overlapping watches
share a connection sequence but carry the same occurrence ID. A local command
Graph supplies real `graph.step_finished` events; a live
`task.shipped` check requires an actual recorded GitHub merge. Reconnect with a
fresh reading and check that missed comments return as state, without events.
To include an unstarted Task in a dashboard watch, save a query with
`lf desktop dashboard query 'Event walkthrough' 'task:<id>'`; the default
dashboard can have no members for that Task.

Task checkout can also start a background primary conversation when the provider
CLI is installed, even for a command-only Graph. Set `CODEX_HOME` and
`CLAUDE_CONFIG_DIR` inside the private HOME. After the Graph ends, find those
conversations' providers by their disposable checkout cwd and stop them with
their descendants; they are children of the private home's `lf holder run`, so
stopping the foreground server alone leaves them running.

# Comparing served reads between two builds

Make two private Machines with the same script (a repository, a Wave with its
own `config.yaml`, Tasks created with `lf task create '<title>' --wave <wave>`,
a few adopted with `--worktree`), one per binary: the branch build and the
installed `lf` (`whence -p lf`) as the base. Keep `HOME`, `LF_HOME`,
`CODEX_HOME` and `CLAUDE_CONFIG_DIR` under `/tmp/lf-qa-*/<tag>/home`. Build the
branch with `--release` before timing anything: the installed `lf` is a
release build and a debug server is several times slower.

`wave.plan` is `lf wave status --json` as a request; it has no subscription.
The reads that subscribe are `plan.list`, `task.get`, `task.status`,
`session.list`, `session.history`, `repo.tracker`, `task.wait` and the Desktop
views; anything else answers "has no --subscribe". `subscribe` needs
`"sender": null` as `request` does. `skill.list` takes `"path": []`, not null.

A settings or skill file edit reaches the next served read after the Local
refresh, about a second: wait two before asking. Normalize the home path and
`home_<id>` Machine IDs, then diff each step's answer between the two servers.

For CPU, open several connections holding `plan.list` and `task.get`
subscriptions, write through `task.update` (`notes`) a few times a second, and
read `ps -o time= -p <server pid>` before and after; `sample <pid> 5 -file …`
during. Count a function from the call-graph section by summing the top-most
frame of each stack that names it: `grep -c` counts lines, not samples. Rust
v0 symbols are mangled; match `settings14validate_value`, not
`settings::validate_value`. File warnings go to the server's stderr.

Remove and re-add a Task's worktree (`git worktree remove --force`, then
`git worktree add <path> <branch>`) as one of the changes: most recorded Tasks
have no checkout left, and a read that locates a file from the worktree goes
wrong only then. A second repository with nothing under `.lf` in Git, one Task
adopted into a worktree and `lf config set agent …` as its only setting shows
it in `task.get` at `execution.provider` (a subscription frame holds the same
object under `body`).

To see what a later commit changed, keep the earlier branch binary as a third
tag beside base and branch. For a returning Machine, stop the base server,
link a new tag's directory to the base's (`ln -s old ret`) and start the
branch binary there.

Stop the servers by the PID you recorded, after checking its `LF_HOME` with
`ps eww -p <pid>`: other worktrees run their own `lf server run`.

# Comparing a branch with the installed lf

The live store is for `sqlite3` only (above). When it lacks only the branch's
migration (`comm -3` of `ls rust/loopflow-storage/src/migrations` against
`select version from schema_migrations`), snapshot it with
`sqlite3 "file:$HOME/.lf/loopflow.db?mode=ro" "VACUUM INTO '<copy>'"`
(`.backup` restarts on every write and may never finish), then feed the copy
`PRAGMA foreign_keys=OFF; BEGIN; <migration>; COMMIT;` with `.timer on`: the
runner turns foreign keys off too, and with them on a table rebuild fails.
Count before and after, then `pragma foreign_key_check` and `integrity_check`.

For what people see, build the earlier state in a private home with the
released `lf` (`/Applications/Loopflow.app/Contents/MacOS/lf`; `whence -p lf`
can be another worktree's `target/debug/lf`, so check `lf --version`), then run the branch on that home and
alternate the two. Unset `LF_*`, close stdin, set `LF_BIN` to the branch
binary for branch commands only, and put stand-in `claude` and `codex`
scripts first on `PATH`. `lf task create '<words>' --worktree <path> --json`
adopts a worktree; inside it `lf -b graph qa` records a run,
`lf -b default hello` a finished headless Session (the stand-in fails the
turn; the row stays; it must `exit 1` without reading stdin, since `cat` on
`-p` stream-json never ends) and `lf session resume --prepare --json` the Task's
primary. A live Graph for that: `.lf/graphs/live.yaml` holding `- step: default`
(not `skill:`), committed where the run starts, and `default_agent: claude`
with the `cat > /dev/null` stand-in. A run started before `lf task create
--worktree` adopts its directory keeps `task_id` NULL and blocks `lf task run`
there. To stop it all: list PIDs whose cwd is in the world (`lsof -a -d cwd
-F pn`); kill a `lf task run` carrier first or it relaunches the step, and
SIGKILL the stand-in `sh` (it waits on `cat` and ignores TERM). A live taskless conversation is `lf -a claude : 'hello'` under a PTY
driver in a plain worktree, with a stand-in that `exec sleep 300`.
`lf task show <id>` piped prints JSON: `execution.work.sessions[].id` and
`execution.work.graph_processes[].id` are a Task's membership; in SQL, a
Session's Task is `agent_sessions.task_id`, a run's `graph_processes.task_id`
(keyed by `lf_process_id`), a primary a `task_primary_sessions` row, and
`tasks.issue_identifier` holds `lf-<uuid>` for a Task with no tracker. `lf
session resume --prepare --json` prints more than one JSON document; read the
first. `lf session list` shows unfinished Sessions only: a prepared primary lists, a finished `lf -b default` row does not, even with `--headless`; read those in SQL. Its `--task` and `--wave` read `agent_sessions.task_id` (a Session under a Wave names the Wave or one of its Tasks), so they match `lf task show` after a move. `lf task show <id>` answers only from the Task's repository (elsewhere "is not registered", on the installed lf too). A Working-board drag is `lf desktop dashboard move
working-tasks/task:<id> --destination task:<id>`, run from the repository; it
is the only CLI that changes a Task's rank (`lf task move` changes membership
or Machine), and `lf task list` and `lf task show` show the result, `lf task
status --json` carries no rank. A worktree nested inside another Task's checkout (`git worktree add <checkout>/nested`)
is its own Git root, so it belongs to no Task until adopted with `lf task
create --worktree`: launches, bare `lf resume`, `lf task status` ("this checkout
has no Task") and `lf commit` there all answer none, while a plain
subdirectory of the checkout is the Task's. To act as another Task, set
`LF_AS=task:<id>` (a bare id is "invalid Work selector"); a checkout's owner
still wins over it. To move a repository with its checkouts,
keep the worktrees inside it, `mv` it, `git worktree repair`, then run
`lf task list` from the new path (the branch follows the move; released lf
answers "occupied without a Git locator" until `lf config repo --relocate
<repo id>` runs there). Reuse the old path with `git clone` of the origin and
a worktree at the old checkout path. Once every writer has exited, `sqlite3
?mode=ro` cannot open a home's store (no `-shm`); open it read-write.

# Idle server work

`lf server diagnostics --json` reports the server's `threads`, `store_opens`,
`spawns` and `held_facts`; take it twice a minute apart around a quiet stretch.
To name what a quiet server forks, put a `git` script first on the private
`PATH` that appends `$(date +%T) ppid=$PPID cwd=$PWD $*` to a file and execs
the real Git: Command lookups read `PATH` on each spawn, so it works on a
server already running. Group by timestamp. A Git-planned repository with a
claimed Task fetches its plan every 30 s (`watch_owned_work`): a quiet tick is
`fetch` and `for-each-ref`, plus one `cat-file -p` after the tip moves. A
claimed repository with no remote forks nothing; one whose remote comes from
an `[include]` runs `git remote` once. The minute exchange covers the other
active repositories. A claimed Task alone does not keep a custom home's server
up: it idle-exits after 10 minutes and the polls stop, so hold a socket client
(`hello` as `desktop`, then sit) for any watch longer than that. To check the
Git backoff, `git remote set-url origin /missing.git` until one server fetch
fails (next try 2 min later, then 4), restore it and run `lf task sync <id>`
from the CLI: the server's next 30 s tick fetches again, and a comment made on
another Machine meanwhile arrives with it. `scripts/benchmarks/server_idle.py
<lf> --seconds 60` crosses the first minute exchange in `quiet`; 10-second runs
miss anything slower than ten seconds.

A held terminal's echo under a locked store: drive `lf desktop shell` from
Python `pty.fork()`, hold `BEGIN EXCLUSIVE` on `loopflow.db` from `sqlite3`
with `isolation_level=None`, and time `echo <token>` until the token shows
twice. Exit a second shell (`exit 7`) under the lock: the view gets its code
at once and `held_terminals.exit_code` lands after `COMMIT`.

A custom home's server exits 10 minutes after its last client, held terminal
and unfinished Graph or agent; store writes alone don't hold it. Deleting the
home stops server and holders within a second and leaves no directory behind.
A home made by the released `lf` keeps its `com.loopflow.server.<hash>` job
while that server answers: branch launches reuse it. `lf install server` from
the branch replaces it and boots the job out.

# Stalling Work

To hold every read of Machine settings open, make the home's config a FIFO
before `lf server run`: `mkfifo $LF_HOME/config.yaml`. `open()` blocks until a
writer appears, so the server's Machine identity read (`Read::MachineSelf` →
`global_settings_at` → `config::files::read`) and any served Work read wait;
`sample <pid> 1` shows them in `__open`. `status`, hellos and
`lf server diagnostics` still answer; a local `lf task list` blocks in its own
process, never reaching the server. To release every waiter at once, open the
FIFO for writing, `unlink` it, write the real `config.yaml`, then close the
writer (Python `os.open(p, os.O_WRONLY)`): blocked readers get EOF and read an
empty config. The identity is held after its first success, so re-stalling
needs a server restart onto a new FIFO. Bad YAML does not fail the identity
read. On 0.16.0, the FIFO reproduces the connection-slot exhaustion seen on
2026-12-01: hellos time out and 64 dead connections answer `busy` to everyone.

# Filesystem watch churn

The Dec 1 filesystem watch stall (a thread yield-spinning in `notify::FsEventWatcher::stop`,
every other in `__psynch_mutexwait`, `hello` never answered) reproduces in
seconds against 0.16.0's server, and stays wedged until SIGKILL. Make a private
home with one repository and eight linked worktrees adopted by
`lf task create '<title>' --worktree <path>`. Then, over the socket at once:
hold `task.get` plus `task.files.watch` for four Tasks; from three connections
open and cancel both subscriptions for the other four as fast as their first
readings arrive; rewrite a file in every worktree every 20 ms; and from fresh
connections send `hello` and a `task.get` request with a 10 s timeout. A wedged
server stops completing churn cycles after one or two. `sample <pid> 3` names it.
A move of a checkout aside and back drops its `task.files.watch` for good
(`follow_record` sees no `.git`, and nothing wakes it again), on 0.16.0 too.
