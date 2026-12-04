# Machines and processes

`lf machine` manages execution destinations: connections, defaults, pools and
rentals. `lf --machine` runs a command at its destination. Client access and
server installation have separate owners; see the accepted
[server boundary](server.md).

A machine is one OS user's Loopflow authority in one data directory. It owns local processes,
credentials, planning storage, command and conversation records, and OS locks.
Two users on one host, or two data directories, have separate machine identities.
Its SSH route may change without changing its identity. `LF_HOME` still selects
the data directory; provider and account homes remain filesystem locations.
Opaque `home_…` IDs, existing scheduled-job keys and historical evidence retain
their stored spelling. Live commands and DTOs use `machine` and `machine_id`.

```bash
lf machine add mini
lf machine list
lf machine status mini
lf --machine mini session list
lf --machine mini --task LOO-123 implement
lf --machine mini machine add builder
lf machine rename mini builder
lf machine remove builder
```

`--machine <label-or-id>` transports the entire command. Unscoped commands use
its saved repository; Work-addressed commands carry a repository plan ID instead.
`--forward-agent` requires `--machine`; `machine add` sets the saved default.

SSH aliases, `user@host` and SSH URIs are passed to OpenSSH. Add reads the remote
identity itself; `--label` overrides the host name. The label is Loopflow's, not
OpenSSH's: `ssh mini` resolves only if `~/.ssh/config` names it too.

List reads saved connections. Status checks without prompting and shows remote
and local versions. Different versions produce an explicit remote update command;
Loopflow does not maintain old-version compatibility or replace an existing peer.
When `add` finds no `lf`, it offers the published installer with a default of yes,
then reads the new identity. Batch, JSON and nonterminal commands never install.

SSH key authentication and a known host key must already work. Failures identify
sign-in, unknown or changed host keys, unreachable hosts, or missing `lf`, with a
command to resolve each. Host-key repairs require verifying the fingerprint.
Connections share a private OpenSSH control socket and expire after 60 idle
seconds. Personal SSH control sockets are never reused or closed. Explicit
agent forwarding uses a separate connection. Add and status
transfer no credentials. SSH requires an added connection and checks its identity
before dispatch. Every receiving invocation validates identity through read-only
storage before help, repository lookup or Process admission; no shell-side identity
probe duplicates that check. Launch retains its sender probe and service credential
preparation. `--context`/`--explain` skip both, and neither side admits a Process.
Names and paths resolve at the destination. Missing or changed identity fails without
initialization, repair or local fallback.

`lf machine login <provider> mini` signs a Machine in. For Codex it runs
`codex login --device-auth` on the destination as one SSH exchange with no PTY
(`BROWSER=true`, so the destination opens no window of its own), reads the
approval URL and code from its output, hands them to the approver here and then
reads `codex login status` there. Claude never signs in remotely: the
`CLAUDE_CODE_OAUTH_TOKEN` named in `forward.env` rides each launch, and the
launch's login probe (`claude auth status --json`, run with the launch's
environment) sees it. Nothing else in that
output is shown or logged. Services install their credentials through SSH stdin
into `lf machine credentials receive`. `lf machine logins --json` on the
destination is the one remote read of what is signed in. Personal `forward`
settings send per-run variables and home files; native clients interpret them.
See [Sign in on any Machine](../subscriptions.md#sign-in-on-any-machine).

Remove forgets the connection without contacting the remote. Historical machine
identity and routes remain in SQLite, and ownership entries keep naming the Machine. Previously observed routes
need an explicit add before they can receive a login.

## Local by default

```bash
lf session list --json                           # live conversations on this Machine
lf graph list --runs --state current --json # live Graph runs on this Machine
lf wave status product                 # Project, Task conditions and Session evidence

lf --machine build-home session list   # run the same reader on build-home
lf --machine build-home --wave product wave-operate
```

`lf --machine` is transport, not a second API. The target runs its own `lf`, verifies
its Machine identity, resolves its own files and store, and returns the result.
Planning intent, including Task ownership, has one owner of record: the planning
provider, or Loopflow's journal when the plan is local. Execution facts stay with
the Machine that produced them, and inventories remain local. Work sent to
another Machine runs in that Machine's server: a Task or Session write for a
Task mini runs travels over SSH to `lf server connect` there, a pipe to mini's
server that starts it when none is running. Commands run on a Machine itself
need no server, and `ssh mini lf …` by hand is the way in when its server
cannot run. LOO-718 adds authenticated remote client access. Neither moves
execution ownership into a central service.

The Machine and ownership types live in
[`durable.rs`](../../rust/loopflow-execution/src/durable.rs). SSH routing is exposed by
the CLI under [`lf/`](../../rust/loopflow/src/lf).

## Own Tasks

```bash
lf task claim LOO-123               # you, on this Machine
lf task move LOO-123 --machine mini # same person, mini's Machine
lf task unassign LOO-123             # unowned, history intact
lf task show LOO-123 --json      # ownership: {owner, superseded_by, log}
```

A Task is owned by (person, Machine) or unowned. Its append-only ownership log
holds `claim` and `unclaim` entries; the later entry wins, in the tracker's
order or, without a tracker, the order each entry's writer gave it, and
no current owner is stored beside it. Each entry names its person, the Machine
it puts the Task on and the Machine that wrote it, so every Machine stores the
same rows. Moving a Task is a claim by the same person naming another Machine;
it needs only the target's identity, not a connection. Entries an earlier `lf`
wrote as `handoff` read as such claims. `lf task run` and `lf task checkout`
claim an unowned Task when they allocate its checkout. Completion, abandonment
and reopening write no entries; a Done Task shows its last owner as history.

A person is named once, in `people`: by the tracker's user
(`linear:<user>`, learned when Linear first shows the Task's assignee), else by
the planning user key a released Git journal recorded (`journal:<key>`), with a
display name.
Ownership entries and Machines refer to that row; the Git email names nobody new.
Entries written before a Machine knew its person still carry only the Git email.
A claim naming your person is yours; one naming a different person is still
yours when its Git email is, so connecting Linear keeps journal-era claims.

Which Machine runs a person's Wave work is that person's choice, never
repository content:

```bash
lf --wave infrastructure set machine mini            # this Wave's new Tasks and its Session
lf --wave infrastructure set machine.session laptop  # only the Wave Session
lf --repo loopflow set machine.tasks mini            # only the repository's new Tasks
lf --wave infrastructure unset machine               # back to the repository's, else this Machine
lf machine list                                      # each Machine with the defaults naming it
```

`lf set` without `--wave` sets the repository, even in a Wave's Task worktree;
`lf task move <task> --machine mini` moves one Task.
A Wave or repository has two settings, where its new Tasks run and where its
primary Session runs. `machine.tasks` or `machine.session` sets one; `machine`
sets both. Each resolves on its own, with no fallback from one to the other.
Placement preferences are authored in personal configuration files. The private
repository file is shared across linked Task worktrees; independent clones can have
different defaults. Machine alias/identity references are portable declarations;
this installation's own identity and observed state remain runtime facts. Connection
addresses may require host-local bindings. [Settings ownership](settings.md) defines
the catalogue, file writer and migration boundary.

Resolve the selected machine to its durable ID at the initiating LF instance. If
it is the current identity, execute locally. Already assigned work does not choose
placement again on arrival. The executor provides local tools and credentials;
the originating profile supplies portable preferences. Retaining those preferences
for later direct commands is a separate, inspectable file update.

Saving a preference selects future placement. Moving an existing Task or Session
is an explicit domain operation that preserves its identity and native history;
it must not be hidden in a generic file edit. CLI and Desktop expose the same
placement resolution and movement operations.

A Task's Machine is captured in its claim, not inherited. Changing the Wave Machine
moves no existing Task; `lf task move <task> --machine <machine>` moves one (see
[Move a Task between your Machines](#move-a-task-between-your-machines)).

Forwarding stays within one person's Machines. Claim, move, unclaim,
`task run`, `task checkout` and global `--task` pick their writer and re-check
inside one IMMEDIATE transaction:

| Task is | Writer |
|---|---|
| Yours, on another of your Machines | That Machine, as a typed operation over SSH |
| Unowned | Your Wave Machine |
| Someone else's | Your own Wave Machine; your later claim wins |

A write for a Task another Machine runs travels as the operation itself, not
as a command line. Running, claiming or unassigning the Task, setting
its auto, steering it, and opening or resuming its Session, reach the writer
the same way:

```bash
lf task auto off LOO-123 --json         # LOO-123 runs on mini; mini's server answers
ssh mini lf server status               # while it runs, the laptop is a connected client
```

The sender runs `lf server connect` on the writer over SSH, a pipe to the
writer's server that checks its Machine identity and starts the server when
none is running. The write goes as itself, with a `sender` naming the
repository and the sender's profile, participant name and agent override; a
run or ship also carries the values `forward.env` names, and the files
`forward.files` names are delivered first. `lf task status <issue>
--subscribe` for a Task mini runs subscribes to mini's server the same way.
The writer's server runs it in its own checkout and answers; an operation that
arrives this way is never forwarded again. An older `lf` there fails naming
its version and `ssh mini 'lf install'`; one that dies, or SSH that cannot
reach mini, fails with what the destination printed.

A writer with an older `lf` fails the call and names its version and the
update command, for example ``mini runs lf 0.15.2, which cannot take this
operation; update it with `ssh -- 'mini' 'lf install'` ``. A writer with a newer
protocol asks you to update this Machine with `lf install`. Nothing falls back
to running the write locally, except a steer, which is a Task comment and has
another way there
([Steer and read a Task another Machine runs](#steer-and-read-a-task-another-machine-runs)).

Nothing routes to another person's Machine, and nobody moves or unclaims
another person's claim; moving a Task to another person is deferred. The Machine in a claim
comment is informational. Routing reports its source: `owner`,
`owning_machine:wave:<name>` or `owning_machine:this_machine`. Ownership does not move
a checkout or launch a process. `lf wave status` reads planning, Task conditions
and Session history; no process needs to be running.

`RepositoryId` identifies the selected repository plan. `repository_plans` binds
that ID to the Machine-local repository locator; it contains no copied Work or
execution. Existing repository paths receive distinct opaque IDs; new Wave writes
use the same binding, and `lf repo` covers repositories without Work.
`lf config repo --bind ID` explicitly associates even an established checkout.
The same table retains prior IDs as local locators and exactly one selected ID
per path; Work, provider mappings, pending effects and execution are untouched.
An ID already bound to another local path is not reassigned. To share the plan
through a hub, bind both checkouts to the same ID. `--repository ID` resolves at the target before Process admission.

Ownership entries travel as marked Task comments ("Jack Heart claimed this on
mini" plus a `loopflow-ownership` HTML comment carrying the entry) through the
configured tracker or hub. The receiving Machine adds each entry to its log
with the Machine that wrote it. An unknown Machine remains an
entry reference, never an invented SSH route.

Desktop reassociates retained windows on opening or restoration. The planning
writer handles provider correspondence when two roots have different Work IDs
for the same tracker object.

Read execution separately from planning:

```bash
lf task location LOO-123 --peers --json
```

The local read uses one store snapshot. `--peers` addresses added Machines by
exact repository/Task identity through bounded, noninteractive SSH reads. Each
reply echoes a fresh request ID and its observing Machine; a cached, mismatched,
unreachable or unassociated reply is unavailable. A negative reading says only
that its Machine has no record. No connections, execution records or credentials
are imported or created by observation.

Peer observation routes nothing; the ownership log alone selects the Machine.
Added peers are not a complete global inventory, and an observation reserves
nothing. No execution-location cache exists.

`lf task location` is a diagnostic; no client routes by it. Desktop, the phone
and `lf open` name a Task, and the local `lf server` sends its reads, saves,
shells and Session attachments to the Machine `task_execution_route` names,
over pooled `lf server connect` connections
([Tasks on another Machine](../../rust/loopflow/src/server/README.md#tasks-on-another-machine)).
No client runs `ssh` or holds an owner of its own. A `task_checkouts` row on a
Machine that no longer owns the Task is history: `task.get` and `task.status`
there report no workspace. An unreachable owner is `unavailable` naming it, and
nothing falls back to a local path.

An entry another Machine wrote never ends this Machine's own open claim; only a
later entry this Machine wrote does. If another Machine claims later, every other Machine shows the
later claim, while the earlier claimant still owns it locally, reports
`superseded_by` ("Also claimed later by Kim on mini" in `lf task status`) and
steers its live Sessions. Nothing is cancelled. If the log stops showing this
Machine as owner for any other reason, such as a stale Machine's unclaim, the
owner claims again.

Without Linear or Asana a claim is first-wins. Each entry carries its `order`,
taken from its writer's clock and past every entry that Machine held for
the Task, and `seen`, the entry in effect when it was written (itself when
there was none). Every Machine sorts the log by `order`, then by the writing
Machine's id. A claim whose `seen` is not the entry in effect just before it
loses to the claim holding the Task: it stays in the log and names no owner on
any Machine. When the claim that lost was this Machine's, its Sessions are told
who claimed first and the Task is interrupted, which stops its Graph and
changes nothing in its checkout. `lf task claim` then takes the Task over, as a
claim that has seen the other. Claims and runs use the locally held entries.
Entries written before `order` and `seen`, and every
entry with Linear or Asana, never lose.

With Linear, a claim sets the assignee to that Machine's Linear viewer and moves
backlog, triage or `unstarted` to `started`; unclaim clears the assignee; a move
keeps the person, so it leaves the assignee. The assignee is not a second ownership store: assignee changes write no
entries, and the claim's Machine re-asserts its assignee while its claim is
unsuperseded.

Where a Task runs and whether this Machine has it checked out are two
questions with one answer each. The ownership log answers the first. A
`task_checkouts` row answers the second: worktree path, branch, base commit and
parent PR, stored only on the Machine that has the checkout. Planning never
carries a path, so no Machine holds another Machine's path:

```console
$ lf --machine mini task status MTG-321      # mini never checked it out
MTG-321  Runs on laptop since Nov 12 09:15
  Not checked out on mini
```

Changing ownership leaves checkouts and running processes in place. Status and
file access read this Machine's checkout row. Sessions and Graph runs record
their Task when they start, so its history survives checkout removal.

## Move a Task between your Machines

Start on the laptop, send the Task to the always-on mini when the laptop is busy
or about to close, and bring it back when you sit down again:

```console
$ lf task move MTG-321 --machine mini
Checked mini: it can take MTG-321
Stopped MTG-321 at `implement`
Committed and pushed MTG-321 on mtg-321
Arrived on mini (Graph at `implement`); its Session moved with it
Running on mini as Graph run 0199a213-81c0-7800-8aa1-bbab2a035a55
  follow: lf task status MTG-321
```

The Graph is running on mini when the command returns, from the step it was on.
Moving back is the same command, run from either Machine: on the laptop
`--machine` takes its host name, on mini the name you registered it under
(`lf machine add laptop`). Mini then says `MTG-321  Runs on laptop since …`;
asked from the laptop (`lf --machine mini task status`), it reads the laptop's
preferences, which don't name the laptop, and shows its Machine id.

**Reopen the conversation there.** The terminal that was showing the Task's
Session ends it with `This conversation moved to mini: lf resume --task MTG-321`;
that command opens it again from mini.

**The conversation goes only with its Task.** `lf --machine mini resume <session>`
on a Task's conversation moves the Task, exactly as `lf task move` does, then
resumes the conversation there. A conversation outside any Task moves alone.
`lf resume <session>` opens a Task's conversation wherever the Task runs now:
when a rental ends and its Tasks come back to the laptop, their conversations
resume on the laptop.

**A running step starts over from the checkpoint.** The Task's primary Session
travels with its transcript, and the checkout's untracked scratch notes
travel with the Move (replacing untracked notes on mini while leaving tracked
files and `git status` clean). A headless step that was mid-run, such as
`implement`, is stopped, and mini runs that step again from the commit the move
pushed: the step's edits arrive, its conversation does not. Steps the run had
already finished are not repeated. Programs the agent
had started, such as a training job or a dev server, end on the laptop and are
not restarted.

**Nothing to prepare on mini.** The check before the move clones the repository
on a Machine that has none and takes the Task in from planning. When mini is the
hub, the laptop’s server sends the plan to the new binding. Authenticate the
native provider on mini before moving work; a missing login produces the native client's error. Both Machines need an `lf` that
knows how to take a Task in; an older one fails the check, and nothing moves.

**The laptop afterwards.**

```console
$ lf task status MTG-321
…
MTG-321  Runs on mini since Nov 12 10:42
$ lf task list
MTG-321 · Jack · Runs on mini since Nov 12 10:42 · Resume a Session anywhere
$ lf machine list
mini  mini.local  home_7c0d…
  MTG-321 since Nov 12 10:42
$ lf wt prune
removed mtg-321  /Users/jack/src/project.mtg-321  (Task MTG-321 runs on mini)
```

`lf task status`, `lf task list` and `lf machine list` read where the Task runs
from its ownership, not from the laptop's stopped records. The laptop's worktree
stays until `lf wt prune`, which removes it once the Task is owned elsewhere and
it has no source changes beyond what the move pushed; moving back checks the
branch out again.

**Failures.** A move refuses before anything stops when mini can't be reached or
can't take the Task, or the worktree is mid-merge or mid-rebase; nothing changes.
The move hands the Task to mini before it stops the Graph, so nothing on the
laptop restarts it meanwhile. If the checkpoint can't be pushed, the Task is
handed back: the log shows both claims, its conversation stays on the laptop,
and the Graph stays stopped at the step `lf task status` names.
The Machine the Task leaves records the move as `leaving` with the claim,
keeps the step it stopped, records it as `sent`, with what it sent, before it
answers, and as `arrived` once mini has taken the Task in. A move killed while
it was leaving, or one whose answer was lost on the way back, shows in status:

```console
$ lf task status MTG-321
MTG-321  Moving to mini since Nov 12 10:42: not sent
  retry: lf task move MTG-321 --machine mini
  take back: lf task claim MTG-321
```

Once sent, the stage after the colon reads `sent, not arrived`; `since` stays
when the move began.

On mini, status shows its recorded check separately from ownership and checkout:

```console
$ lf task status MTG-321
…
MTG-321  Checked move from laptop at Nov 12 10:42
  retry: lf task move MTG-321 --machine mini-host
MTG-321  Not checked out on mini-host
```

The retry names mini's own hostname. This is a past check: the laptop may have
claimed the Task back since then. It establishes no ownership or active arrival;
retrying asks the source for the current move. Once the Task arrives, the check
line disappears.

Running the same move again, from any Machine, asks the Machine the Task left.
Run on mini, it asks the Machine mini checked the move with, so mini needs that
Machine added (`lf machine add`). Mini may not know itself by the laptop's
label; then the refusal prints the same check and retry. Addressed to mini from the laptop
(`lf --machine mini task move MTG-321 --machine mini`), a move the laptop began
runs on the laptop, which holds the move. A leaving move carries on: it
commits, pushes and takes the conversation, which are safe to repeat. A sent
move is delivered as it was sent, conversation included, without committing or
pushing again. For a Task with auto not on, the move continues a Graph it
stopped, starting it on mini at the saved step. If the Graph does not start,
the move still stands and prints `lf task run MTG-321 --from 'implement'` to
start it on the Task's owner.

`lf task claim MTG-321` on the laptop first asks mini whether the move arrived.
If it did, its answer lost, the Task runs on mini and the claim is written
there. If it did not, or mini is gone, the laptop takes the Task back and the
move ends.

Auto travels with the move, as the Graph position does: it is one setting
on the Task (on or off, who, when), carried whether or not the Task has run. The continued run is a plain
`lf task run`; with auto on it stands in at interactive steps on mini, as
it would have on the laptop. `lf task auto off MTG-321` turns it off on either
Machine. A Machine ships only Tasks it owns: once a Task has
left, its old checkout starts nothing.

## Steer and read a Task another Machine runs

From the laptop, where mini is added (`lf machine add mini`), a steer and a
status read go straight to mini's server:

```console
$ lf steer MTG-321 "also check bar"
mini · Saved 0199a2f1; MTG-321's worker reads it at its next boundary
$ lf task status MTG-321
Check the parser · MTG-321
Runs on mini since Nov 12 10:42; read from its server.
…
```

Mini reports where its Graph stands, lists its Sessions and shows the Task's
parent and children. A finished Task opens with `Read from mini's server.`
instead: it runs nowhere.
`--json` and `--subscribe` say so with `reading.kind: "owner"` and
`task.runs_on` naming mini. One-shot status waits at most 15 seconds for mini.

A rented sandbox sends shared plan changes through its renting hub. On
`modal-2`, a steer for a Task running on `modal-3` can travel that way:

```console
$ lf steer MTG-419 "stop refactoring foo"
Queued 0199a2f4 in the hub for modal-3; modal-3 is not registered here. modal-3 reads it when it next syncs
$ lf task status MTG-419
…
MTG-419  Runs on modal-3 since Nov 23 09:05; modal-3 is not registered here, so its Graph and Sessions are not read here
```

The hub's server checks trackers for its bound repositories. A spoke's server
holds an SSH connection to the hub, exchanges bound repositories when the hub
reports changes, and polls every 15 seconds as a fallback.
A managed Graph worker needs `lf server` to start. If the server exits during a step, the running Graph keeps checking and the worker reads
incoming steers after its next tool call. With the server running, a steer
also wakes an idle or stopped Task conversation. A low Linear budget stretches
the hub's tracker check interval.

When mini is registered but offline, the steer goes through the shared plan.
Its receipt names the connection failure. Status gives the same reason and
shows the saved planning, comments and PR. If the connection drops after the
steer was sent, check `lf task status` to see whether mini saved it.

When the owner cannot answer, status returns `task.state: null` and
`task.next: null` for open work. Finished Tasks keep their terminal state. A live reply carries the owner’s own state
and next move. `lf task list` puts work held on another Machine in Working
and reads the Machine name from the ownership log without contacting the
owner. A Machine your preferences don't name shows the public name its
claim carried, else its id.

```console
$ lf task list
MTG-419 · Jack · Runs on modal-3 since Nov 23 09:05 · Stop refactoring foo
```

List JSON carries the local lifecycle projection. Its `section` is the
board placement. An open Task running elsewhere offers no local run action and
does not match a local runtime state filter. Status and steering read an unowned
Task here even when its Wave names a Machine for its next run.

| `--json` field | Says |
|---|---|
| `task.runs_on` | `{machine, since}`, or `null` when this Machine runs it or nobody does |
| `reading.kind` (status) | `here`, `owner` (the owning Machine answered) or `unobserved` with its `reason` |
| `delivery.reached` (steer) | `owner`, `shared` (in Linear, Asana or the hub) or `here` (only this Machine has it so far) |

## Own and rent Machines

A **pool** names machines you own (`pool_machines`: pool, Machine, `cost_usd`
and `expires_at`); it knows no provider. A `machines` row is only identity: id,
public name and the person it belongs to. An **on-demand** declaration in personal configuration is a
provider, hardware and a budget limiting machines at once and dollars per hour.
Pools and on-demand declarations share one namespace.
RunPod, AWS and Modal offer a single GPU. RunPod and AWS also sell spot capacity.
Modal treats `--vcpus` and `--memory-gb` as limits. `--reserved` requests the full
limits for the sandbox’s lifetime.

A **rental** (`rentals`, `rent_…` ids)
is one paid window: hardware, price, cap, deadline, state and cost, separate
from the Machine it becomes once reachable. Task execution never learns a
Machine is rented.

`lf task run --pool P` hands the Task to the first machine in P that holds no
unfinished Task and has not expired; there is no queue. `--rent R` admits
(limit, then the price from the provider's published per-second rates), writes
the rental as `requested` with its sandbox name `lf-<id>` before the create,
creates once, waits for SSH, installs `lf`, adds the Machine, forwards GitHub
and, when the repository plans in Linear, installs a freshly refreshed Linear
access token, clones and binds the
repository, and exchanges its plan before handing off. With a remote hub the
laptop sends the Task to the hub, and `rental.place` runs every step above on
the hub from its checkout, then starts the Task through the hub's Machine
connection with the hub's `forward` values. `rental.end` gives a hub-held
rental back. Neither request is replayed. A spoke sees the hub's claim in the
plan and asks it for `rental.route` when it needs the Task's execution owner.
The hub authorizes the spoke's public key on the rental and returns the SSH
host key it trusts. Daytona authenticates at its gateway with the rental's
short-lived lease. The hub records an SSH alias and keeps the lease in its
private SSH configuration. The spoke also uses a private alias with
`ProxyJump` and a pinned host key. The renting Machine
holds the plan connection and exchanges changes with the rental while the
laptop is offline. The repository binding includes Tasks beyond the placed Task's
Wave. A sandbox that never answers SSH is deleted at once.
An unanswered create is `unconfirmed` until its name finds it (then deleted,
since it has no route) or the create's window passes (`lost`); it is never
resent. The caller asks the sandbox for its architecture. For a release, it
downloads the Linux package at the caller's tag and checks its SHA-256. For
a packaged dev build, it downloads the Linux artifact from the same CI run
using its own GitHub login. The sandbox promotes the uploaded executable.
The caller checks its revision and waits for the selected server to report ready
before recording the Machine. For an unpublished build, set `LF_RENT_LINUX_BIN`
to the Linux executable. A `~/.local/bin/lf` wrapper runs it with its own
disposable Machine home (`~/.lf-dev`); Modal sandboxes allow no `sudo`.

`lf [--repo REPO] [--wave WAVE] set machine.capacity R`, naming a pool or on-demand, sets the
scope's personal Tasks capacity preference in place of a Tasks
Machine; the nearest scope that sets either wins. `lf task run` places an
unowned Task by that default as `--pool` or `--rent` would. Its Session stays
where it runs. Pool and on-demand bindings remain host-local; transporting a
preference does not create that capacity on another machine. File-backed setting
resolution must distinguish the authored capacity choice from its runtime binding.

Providers are reached through one embedded bridge
(`rust/loopflow-execution/src/rental/sandbox.py`) under `uv`, with the provider's pinned
SDK where it has one (RunPod speaks plain HTTP). It creates, finds and
deletes machines by the name lf gave them. Daytona and Modal build an image (an
`lf` user, git, gh, Node, Claude Code, Codex, Rust, uv); RunPod and AWS boot
stock Ubuntu 24.04 and install the same tools before admitting `lf`. Modal runs
key-only sshd behind a TCP tunnel; Daytona's SSH gateway takes a token valid for
the sandbox's life, which rides in the Machine route; RunPod maps port 22 on a
public IP, and AWS opens 22 in a `loopflow-rentals`
security group.

The hard deadline never needs the laptop. Daytona (`ttl_minutes`) and Modal
(`timeout`) hold it themselves; elsewhere the guardian
(`rust/loopflow-execution/src/rental/guardian.py`) does, starting before anything else on
the machine. On RunPod it is the main process and the setup its child: when it
exits it deletes its pod with
the pod-scoped key RunPod injects, after reading the price charged so the
budget can shorten the deadline. On AWS it powers the instance off, which
terminates it. A guardian only ever shortens the deadline. A machine found
ended is still deleted, freeing what it leaves (a pod's disk).
The renting Machine gives back
when a Task rental has drained and its last Task finished 15 minutes ago, at
the soft deadline (15 minutes before the hard one), or on `lf machine end`; any
of them refuses while the sandbox holds uncommitted or unpushed work. Owned
machines are never deleted.

The renting Machine’s server collects Session history over SSH on its recovery
pass, including when the server has no provider API credentials. The first
export covers the rental’s lifetime. Subsequent exports revisit Sessions
changed in either the state or history database and check open provider
transcripts. A clean give-back reads the full window once more to catch late
file writes.

Copied Session events, history observations, provider text and recorded turns
live in `machine_records`, keyed by origin Machine and source identity. Capture
files live under `~/.lf/machines/<origin>/runs`. A successful SSH export and
import advances the checkpoint. An interrupted exchange leaves the previous
checkpoint available after restart. Before giving a Machine back, the renting
Machine copies its Session history and drains the rental's unsent plan records.
`lf machine end --force` can discard work that could not be copied.

`lf session list` and `lf task status` identify copies by origin. Read a
Session with `lf session history show <session> --json`, its saved text with
`--transcript`, and its totals with `lf session usage --session <session>`.
The collection time shows how far the laptop saw before losing contact.

## Process topology

```text
shell / automation / Loopflow.app
               |
               lf ---- Linear / GitHub / provider auth
               |
        store + repository
               |
          Graph process --> step Process --> LfSession <--> AgentProcess
```

[What runs on a Machine](index.md#what-runs-on-a-machine) is the process
model and its four launch kinds. Wave operations are finite attributed conversations.
Each Task Graph runs through the common Graph runner. Cron invokes commands on schedule;
local PR supervision watches and repairs delivery in the invoking process.

The process that directly spawns a child owns its child handle. Cross-process
recovery requires exact saved process identity and the applicable lock. A PID, tmux name, parent Process, Work identity or telemetry row alone grants
no signal authority.

## Observe processes

```bash
lf session list --json
lf graph list --runs --state current --json
lf machine doctor
```

Each owner record (a Session's agent and attachment, a Graph run or step, a
Task's carrier) carries the pid and OS start time of the process it runs
as; liveness is one OS lookup against them. The Machine server's liveness pass
records the end of an owner whose process died without writing it.

The server's recovery pass may reap only AgentProcesses whose recorded
identity is live and whose attached lf is provably dead. `lf machine doctor`
reports strays, OS processes carrying `LF_STEER_SESSION` or `LF_PROCESS_ID`
that no live record claims, and kills nothing. An unclaimed provider PID is
never killed merely because it resembles a Loopflow child.

Cross-process control requires exact PID/start identity and the applicable
conversation and AgentProcess record. Revalidate native scope or exclusive process
group before signaling. An attached LfProcess may disappear while its AgentProcess survives;
recorded endpoints alone do not prove liveness.

## Move a Wave without changing its identity

Wave identity is a UUID. The readable Wave locator is `(canonical repository, slug)`.
A bare slug may be ambiguous across repositories and is not mutation authority.

```bash
lf relocate <wave-id> --repo <target> --name <slug>
```

Relocation fences the locator, moves authored files, commits the new locator transactionally, and keeps planning and Work
joined to the unchanged UUID. A local receipt bridges the filesystem
and SQLite commit boundary so retry can finish verified cleanup after a crash.

## One main Machine

```bash
lf install                            # update the installed release and main Machine
uv run python scripts/install.py local # build an experimental CLI
LF_HOME="$(mktemp -d)" local-bin/lf wave list --json
```

Ordinary commands, provider children, hooks, Session connections and Graph steps
use the stable installed entry. Each new execution selects the current installed
CLI; main-Machine dispatch ignores inherited `LF_BIN` selections. The caller's
Machine selection and Session attribution stay intact. Installation quits and
reopens a running Desktop. It does not restart other processes or wait for their
exit; they may continue or fail naturally. A holder on a superseded lf keeps
its conversations until their agents quit; quitting one and running `lf resume`
continues it on the installed lf. Clients and hooks launched before this
behavior may retain their old executable paths.

On macOS, `lf install` keeps bundles used by running holders in hidden slots
under `.Loopflow.app.noindex`. Each bundle keeps the name `Loopflow.app`, which
macOS uses for the app's display name. An install also moves older flat
bundles into this layout and removes idle copies, even if the build is already
installed.

Private-Home development and tests retain explicit `LF_BIN` selection. Store
schema validation and migration authority still apply to every build; ordinary
main-Machine opens never initialize or advance its schema.

`LF_HOME` explicitly selects a private, disposable Home. Its store is
always `$LF_HOME/loopflow.db`, with history and turns in `$LF_HOME/history.db`;
no other
variable selects either. Every variable
Loopflow sets or reads is listed in [Environment](environment.md). A private Home
migrates itself on open, including a branch's unmerged migration; editing that
migration afterwards needs a fresh `LF_HOME`. Nothing in a private Home is
promoted to the main Machine. A private Home's server is never registered with
launchd or systemd: it runs as a detached `lf server run` that exits when the
directory is removed or after 10 minutes with no clients, held terminals, or
unfinished Graphs or agents, and its holders close their PTYs and exit when the
directory is removed.

In a private Home, `release/install.sh`, `lf install` and `lf install promote`
place a standalone CLI and print the `LF_HOME` to use when running it. The
main Machine's app, store, server and scheduled jobs stay in place.

| Install environment | Default CLI directory | Home to use when running `lf` |
|---|---|---|
| Private `LF_HOME` under the account's usual `HOME` | `$LF_HOME/bin` | `$LF_HOME` |
| Alternate `HOME` | `$HOME/.local/bin` | An explicit private `LF_HOME`, otherwise `$HOME/.lf` |

`LF_INSTALL_DIR` overrides the CLI directory. On its own it installs on the
main Machine. Only the installer infers a private Home from an alternate
`HOME`. Other commands need `LF_HOME` to select it.

Loopflow Dev opens the main Machine through the installed server and CLI,
using the Swift app from the current checkout. See [Loopflow for macOS](../../swift/README.md).

Published installation verifies immutable artifacts, validates the candidate on
a temporary database snapshot, and advances only the main database under the
installation promotion lock. The snapshot is validation input, never a second live
Machine. Published switch receipts support interrupted release installation;
they do not choose ordinary command data directories. Every published switch
makes its target the published fallback, so a settled install retains the active
build and the fallback it replaced, normally the previous build. Other
content-addressed binaries and app bundles are removed unless a live process
executes them.

`lf install` keeps a newer installed build when its release stream is behind.
Promotion refuses any candidate whose known
migrations lag behind `~/.lf/loopflow.db` (and `install.sh` enforces the same
check on already-shipped releases via `preflight --json` before
`recover-switch` or downloading `Loopflow.dmg`), while ordinary `open_sqlite`
remains tolerant so running holders and Graphs survive additive upgrades.
Installing an explicit older version with `install.sh --version` succeeds only
while the store has no migrations past what that release knows, and prints both
builds as it replaces `lf`.

`lf self` owns published updates and skill exports; `lf install`
remains the short update command. Its directory retains the stored
spelling `~/.lf-machine/install`: released entry gates, receipts and scheduled
jobs pin that path. The installation promotion lock likewise stays at
`~/.lf/promotion.lock`. Neither path is relocated.

Artifact switching lives in
[`installation.rs`](../../rust/loopflow-execution/src/installation.rs) and the
install command implementation under [`lf/commands/`](../../rust/loopflow/src/lf/commands).

## Boundary contracts

- Machine identity is stable; network route is replaceable.
- Commands act locally unless routed with `lf --machine` or retained Task
  execution. Shared-Task location discovery observes added peers without merging
  their planning or claiming their execution.
- Placement selects where Work belongs, not whether it is currently running.
- Detached processes use credentials installed on their Machine.
- Direct child handles are local capability; inferred process ownership is not.
- Promotion owns artifact selection and app replacement, not conversation
  lifecycle.
- Published preview uses a temporary snapshot; all ordinary writers share the main Machine.

## Next

[Data and persistence →](data.md) maps the stores on each Machine.
[Codebase map →](codebase.md) maps CLI and process entrypoints.
