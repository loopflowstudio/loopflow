# Work

You've handed off a Task: `lf task create`, then `lf -b task run`. This page
picks up from there: handing off several at once and stacking them, steering
one while it runs, seeing where everything stands, sharing the plan with
teammates, and grouping longer objectives into Waves.

## Run Tasks in parallel

```bash
pbpaste | lf task create                     # first line is the title, the rest its notes
lf task run LOO-12                           # starts its Graph and returns immediately
lf task run LOO-12 --open                    # starts its Graph and opens its conversation
lf task run LOO-13 --stack-on LOO-12         # forks from LOO-12's branch before it lands
lf capture-tasks                             # talk through an idea; the agent files the Tasks
```

Each Task gets its own sibling worktree (`../<repo>.<task>`), its own branch,
and at most one open pull request. Every agent working on a Task starts from
the same shared context: the Task's title, notes, thread, checkout, the scratch directory,
[work memory](#memory), and (when in a Wave) the Wave's goal.

A new Task branches from `origin/<default>` as of the
last background fetch (its first `lf sync` catches up). Loopflow keeps one
warm worktree at `<repo>.ready` beside your repo so creation is instant, then
replenishes it in the background. `lf wt prune` leaves it alone, and deleting
it is safe.

To stack a dependent Task, pass `--stack-on LOO-12` when starting it, or
run `lf sync LOO-12` inside an existing Task's worktree to stack it on `LOO-12`.
`lf sync` carries the child through the parent's updates and squash merge, and
on to the parent's next PR when the stacked one closes unmerged; `lf sync main`
detaches it back onto the default branch.

`lf task run`, `lf task auto on`, and `lf task checkout`
prepare the Task's primary conversation and the local server starts it in the
background within seconds (with no background conversation cap). An in-place
`lf -i task run` uses your current terminal instead. Pass `--open` to attach
when launch returns: a direct CLI call attaches in the current terminal, while
an agent tool call opens a sibling tab ([Workspaces](workspaces.md#choose-where-it-appears)).
If opening fails, the Graph keeps running: fix the host issue and run
`lf open --task LOO-12`.

Task conversations stay alive while the Graph runs and come back automatically
after a kill, crash, or reboot ([Sessions](sessions.md#auto-recovery-after-a-kill-crash-or-reboot)).
A conversation you explicitly quit stays quit until you `lf resume --task LOO-12`.

To investigate a failure, run `lf incident` inside any Task checkout (even
after the Task is done) to run an independent investigation with that Task's
context without changing its Graph position or completion state.

## Steer work in flight

```bash
lf steer LOO-12 "keep the retry budget at 3"   # delivered at the next step or turn
lf task status LOO-12 --json                   # thread: your steers, teammates' comments, agent reports
lf task interrupt LOO-12                       # stop its running Graph; stay in Working
lf task pause LOO-12                           # hold the Graph and keep the conversation open
lf task unpause LOO-12 --run                   # lift pause and continue from the interrupted step
lf task unassign LOO-12                        # release ownership; stops CI repair
```

`lf steer` names the running Graph step or batch first.

```console
$ lf steer LOO-12 "keep the retry budget at 3"
Saved 0199a2f1 · running implement step "LOO-12 implement" will read it after a tool call or on its next turn · Task conversation "LOO-12 retry budget" will read it after a tool call or on its next turn
```

Once a worker has a Session, the receipt names it as
`starting implement step "LOO-12 implement" will read it when it starts`.
During the gap between Sessions, the receipt forecasts the next step.

```console
$ lf steer LOO-12 "keep the retry budget at 3"
Saved 0199a2f4 · the code Graph's next step reads it when it starts · Task conversation "LOO-12 retry budget" will read it after a tool call or on its next turn
```

A running interactive step appears first, followed by the forecast for the
next worker and the Task conversation.

If the Graph has stopped or is waiting at an interactive step, run the Task
to start the next step. A paused Task says `when LOO-12 is unpaused and runs`.

```console
$ lf steer LOO-12 "keep the retry budget at 3"
Saved 0199a2f6 · the code Graph's next step reads it when LOO-12 runs
```

A steer reaches every Session working on the Task before its next Graph step,
after a tool call or on its next turn. An idle Task conversation wakes for it.
Comments from teammates in Linear or Asana
arrive the same way. When the Task runs on another Machine, the steer goes to
that Machine ([Steer and read a Task another Machine runs](dev/machines.md#steer-and-read-a-task-another-machine-runs)).

`lf steer LOO-12 --json` returns the receipt: `delivery.reached` is `owner`
(the steer is in the store of the Machine running the Task), `shared` (it is
in Linear, Asana, or the hub, waiting for that Machine to sync) or
`here` (only this Machine has it so far); `delivery.runs_on` names the Machine
the Task runs on, or `null`. The CLI prints `delivery.sentence`. On a busy
Task it names the run and Task conversation and can group other Sessions by
delivery state. Each reader still has its own ID and sentence in
`delivery.sessions`, the run first. A future step appears only in the summary
until it has a Session.
Read the thread with `lf task status LOO-12 --json`.

`lf task claim LOO-12` takes ownership without starting a run; `lf task run`
claims and runs. To jump into the conversation directly, run
`lf resume --task LOO-12` ([Sessions](sessions.md)).

### Pause a Task

Pause an open, started Task to keep its checkout, claim, and Graph step for later.

```text
$ lf task pause LOO-12
LOO-12 paused

$ lf task status LOO-12
LOO-12  paused
  Graph code: Paused in build at implement. `lf task unpause --run` resumes it.
```

The worker and any subprocesses in its OS session stop. Other Tasks keep running.
Codex tool shells can create their own OS sessions, and processes in those
sessions can survive pause. A Graph command already in progress, such as `lf land`,
finishes at its current step. The pause receipt names the finishing run.
If cleanup was interrupted, repeat `lf task pause LOO-12` before unpausing.

The primary conversation stays open. You can talk to it, send steers, or
attach with `lf resume --task LOO-12`. The Task keeps its branch, dirty files,
PR, and auto setting. New Graph runs, Auto-Ship, and worker retries wait for
unpause, including after a Machine restart.

An owned Task stays in **Working**, under **Paused** on Mac and iPhone.
The Working rows in `lf task list --json` carry `working_group`.
Find held Tasks with `lf task list --state paused`. Plain `lf task unpause LOO-12`
lifts the hold. An interrupted step stays idle and ready for Run. If a step
failed before pause, its failure stays in the execution history and shows
in the Task’s condition again on unpause.
Use `lf task unpause LOO-12 --run` to resume interrupted work or start a Graph that has yet to run.
At a human step, at a landing step with auto off, or at the end, the command lifts
the hold and leaves the Task there. Unpause on Mac and iPhone follows the same
rule. Turn on Auto to continue from the landing stop.

Unassign clears the hold once cleanup settles. Complete, abandon, and reopen
also clear it. A move carries the hold to the destination, including a pause
issued while the source is pushing the checkout. A pause issued after the
payload was sent can need a retry when the checkout arrives.

Use `lf task interrupt LOO-12` to stop the current run and allow another to start.

## See where everything stands

```bash
lf wave show                                   # each Wave's plan and Tasks in shared order
lf task status LOO-12                          # state, Graph step, PR, Sessions, and Graph runs
lf task changes LOO-12                         # diff summary so far
lf task wait LOO-13                            # block until done or abandoned
```

Filter the flat Task inventory:

```bash
lf task list                                   # open Tasks in this repository
lf task list loo-60                            # filter by identifier or title
lf task list --wave infra --state idle
lf task list --closed --wave infra --since 7d  # closed in the last week
lf task list --subscribe --json                # stream a JSON line on every change
```

`lf task status` says where the Task stands on its Graph in one sentence, also
available in Desktop’s workflow tooltip:

```text
LOO-12  moving
  Graph code: build is running implement. You are next needed at ship-review.
```

With auto on, the second clause names auto: "Auto stands in next at
ship-review." A stopped Graph reads "Stopped in build at implement. `lf task run` starts it
again." During cleanup the Task reads "Pausing at …". A paused run reads
"Paused in build at implement. `lf task unpause --run` resumes it." At an interactive step,
it reads "Paused at ship-review. `lf task unpause` lifts the hold." `--json` carries the parts: `graph.steps` (each top-level step's
`name` and `interactive`, true when a person takes part anywhere inside the
step), `graph.current_step` (its index, null before the start and at the end)
and `graph.sentence`. Both apps use `graph.control` for the button’s label and action. Before a Task starts, Desktop draws the same steps from
[`lf graph list --json`](orchestration.md#describe-a-graph).

Every read queries this machine's local store, so it answers instantly and
works offline.

`--subscribe --json` also works on `lf task status <id>`, `lf wave show`,
`lf wave status`, `lf memory list`, `lf session list`, `lf session history`,
`lf repo tracker`, and `lf desktop` reads. Each line is `{"answers", "unavailable", "body"}`,
where `body` matches `--json`. Write `{"id": 1, "args": {"query": "parser"}}`
to stdin to change parameters or `{"id": 2}` to request a refresh; close stdin
to stop.

A Graph that stopped or crashed stays as history; nothing resumes it. Inspect
`lf task status LOO-12`, fix the cause, and run `lf task run LOO-12` to
continue from the step it stopped on. The Task keeps its worktree, branch, and
PR throughout.

## Adopt work already in progress

Already have a dirty checkout or an active conversation? Turn it into a Task
without losing anything:

```bash
lf task create --worktree . --title "Finish the prototype"
lf session list --json                         # find an existing Session ID
lf task create --session SESSION --title "Finish the prototype"
lf session bind SESSION --task LOO-12          # make SESSION this Task's primary conversation
```

Binding and creation change what a conversation belongs to, never where it runs.
The conversation keeps its directory, uncommitted files, provider history, and
live terminal attachment:

```text
$ lf session bind session_0123456789abcdef0123456789abcdef --task LOO-12
Session session_0123456789abcdef0123456789abcdef belongs to LOO-12.
Conversation stays in /src/repo.research; LOO-12's checkout is /src/repo.loo-12.
```

In an unowned worktree like `/src/repo.research`, `lf resume` and
`lf resume -a <agent>` keep finding the bound conversation there. From anywhere
(including a shared `main` or Wave checkout), `lf resume LOO-12` opens it in
that same directory.

- Plain `lf task create` always files new top-level work, even inside an
  existing Task checkout or Session. Pass `--parent <ID>` to file a
  [child Task](#file-follow-ups-from-a-task), or `--worktree` / `--session`
  explicitly to adopt.
- `--worktree` without `--run` adopts the checkout only; adding `--run` also
  starts the Task's conversation and Graph. When choosing a conversation from
  that checkout, creation skips Sessions already assigned to another Task.
- An open Task with no checkout adopts an unowned linked worktree on
  `lf task create --session` or `lf session bind`. Main and Wave checkouts stay
  shared, and done Tasks stay done without adopting a checkout.
- When a Task already has a different checkout, `lf session bind` notes both
  paths and leaves the conversation where it is. Graph workers,
  `lf task changes`, PR delivery, and `lf task move` still act on the Task's
  checkout. Closed or headless Sessions cannot become primary.
- In Loopflow Desktop, use **Create Task from this conversation**, **Bind to
  Task**, or **Make primary Task conversation** from the Task menu or command
  palette. The conversation and its files stay in their current directory.

## File follow-ups from a Task

In LOO-12's conversation, say "file the follow-ups", or run it yourself:

```bash
lf task create --title "Retry budget per host" --parent LOO-12  # child of LOO-12
lf task create --title "Unrelated cleanup"                      # top-level work
lf task update LOO-30 --parent LOO-12                           # adopt existing Task
lf task update LOO-30 --parent none                             # clear parent
lf task status LOO-12                                           # LOO-12 and its children
```

```text
$ lf task status LOO-12
LOO-12  idle
  …
  PR: #1972 merged
  Merged · 3 children open
  child: LOO-14  Retry budget per host  moving
  child: LOO-15  Log each retry         idle at ship-review · #1981 open
  child: LOO-16  Document the budget    unstarted
```

The receipt of a child names its parent:

```text
$ lf task create --title "Retry budget per host" --parent LOO-12
Retry budget per host · LOO-14
  parent: LOO-12
```

Passing `--parent <ID>` on `lf task create` (or `lf task update <ID> --parent
<parent|none>`) links a child Task under its parent. Plain `lf task create`
always files top-level work, even inside an existing Task's conversation or
worktree. Each child is an ordinary Task with its own worktree, branch and pull
request; on creation it joins its parent's Wave unless you pass `--wave`.
Tasks can nest at any depth within a repository. Loopflow refuses cycles. A parent says who conducts the
work, a stack says which branch it starts from, and neither sets the other: add
`--stack-on LOO-12` when a child needs LOO-12's unmerged code.

LOO-12's conversation conducts its children. It is told, and woken if idle,
when a child stops at an interactive step, a child's run fails or stops, a
child's PR merges, or a child is completed or abandoned. Steps passing inside
a child's run tell it nothing. A steer goes only to the Task it names:
`lf steer LOO-14 "…"` reaches LOO-14's agents, not LOO-12's conversation.

```text
loopflow: LOO-15 "Log each retry", which this conversation conducts, stopped
at ship-review. lf task status LOO-15
```

A merge is news once Loopflow has seen it: `lf land` and auto mode see their
own, and a PR merged by hand on GitHub is picked up fresh at `lf task complete`.

`lf wave show` lists a child under its parent. Any open child whose parent is
done or abandoned is listed on its own; its link stays.

## Finish

```bash
lf --task LOO-12 land                  # merge its PR, repairing CI until it lands
lf task complete LOO-12                # mark a leaf Task done (reads GitHub fresh if merged by hand)
lf task reopen LOO-15                  # reopen a done or abandoned Task
```

A Task whose Graph reaches `end` requests completion automatically (waiting
for its PR to merge if it has one). If you land or merge a PR outside its Graph,
`lf task complete` checks the PR fresh from GitHub and marks the Task done
(failing closed if GitHub is unreachable). See [Pull requests](ops.md#pull-requests)
for publishing, submitting, and CI repair.

A Task with open children stays open after its PR merges. It reads
`Merged · 3 children open`, nothing asks you to complete it, and auto
leaves it open, so its conversation is still there to conduct them. A Task
with no PR whose graph reached `end` stands the same way and reads
`Finished · 1 child open`; once nothing under it is open it reads
`Finished; complete the Task`.

Running bare `lf task complete` on a parent with open children refuses, writes
nothing, and lists the open descendant tree so grandchildren are not hidden:

```text
$ lf task complete LOO-12
Error: LOO-12 has 3 open children; say what happens to them:
  LOO-14    Retry budget per host  #1980 merged
    LOO-17  Retry metrics          unstarted
  LOO-15    Log each retry         #1981 open, at ship-review
  LOO-16    Document the budget    unstarted
  lf task complete LOO-12 --children rehome    # direct children move up to LOO-10 and stay open
  lf task complete LOO-12 --children abandon   # merged descendants done, the rest abandoned
```

Pass `--children rehome` to move direct open children up to the nearest open
ancestor in the visible tree. When a deleted ancestor ends the chain or no
ancestor is open, the children become top-level Tasks. Each child keeps its
subtree. Closed children stay linked to the completed parent.

```text
$ lf task complete LOO-12 --children rehome
LOO-12 done
  LOO-14 moved up to LOO-10
  LOO-15 moved up to LOO-10
  LOO-16 moved up to LOO-10
```

Pass `--children abandon` to settle every open descendant: descendants whose PR
merged are marked `done`, and the rest (unstarted or unmerged) are `abandoned`
(closing their PRs and deleting their branches):

```text
$ lf task complete LOO-12 --children abandon
LOO-12 done
  LOO-14 done: #1980 merged
    LOO-17 abandoned: no merged PR
  LOO-15 abandoned: #1981 open, at ship-review
  LOO-16 abandoned: no merged PR
```

If any descendant that `--children abandon` would abandon has live work — a
running Graph, headless run, or active turn — the command refuses without
writing, names each blocker, and suggests `lf task interrupt <child>` or
`--children rehome`. Idle Task conversations waiting at an interactive step are closed
cleanly and do not block.

In Loopflow Desktop and on iOS, completing a parent with open children opens a
confirmation dialog with the same choices ([Surfaces](surfaces.md#changes-show-at-once)).

`lf task reopen` works on both done and abandoned Tasks. It restores the Task
to `started` (or `unstarted` if it never ran) and turns auto off. The abandoned
attempt's closed PR stays in the Task's history. If its checkout
and local branch were deleted, the next `lf task run` starts a fresh checkout
from main. Any surviving checkout or local branch keeps its work. The next
publish opens a new PR linked to the same issue.

A done Task's conversation is still yours. `lf resume LOO-12` reopens it
after the checkout is gone, in the repository's main checkout, and it goes on
hearing about any child that is still open.

## Share the plan with your team

Your plan is on every Machine you use. Name one always-on Machine as the hub
and the others stay the same as it, through SSH. If the repository is in
Linear or Asana, the hub is also the one Machine that talks to it, so
coworkers see the same plan there. Until you name one, this Machine is its
own hub (`Hub this Machine.`).

```bash
lf repo tracker                    # how this repository's plan travels, and what's unsent
lf task sync                       # ask the local server to exchange now
lf task claim LOO-12               # claim ownership; previous owner's Sessions are notified
lf task unassign LOO-12            # clear ownership; history stays intact
```

### Through a hub Machine

Name an always-on Machine as your hub over SSH.

```text
laptop$ lf machine add mini        # once, if mini isn't saved yet
laptop$ lf machine hub mini        # this Machine exchanges its plan with mini
```

Task runs, chats, and Graph steps still start where they did before. The hub creates rentals.

On the first exchange, mini prepares a checkout from the repository's
`origin` under its `repo_root` (`~/src` by default) and binds it to the shared
repository ID. Mini uses its own Git credentials. Check `lf repo tracker` on
the laptop if the clone fails or the checkout already has a different ID.
If the checkouts have different IDs, run `lf config repo` in the checkout
holding the Tasks and `lf config repo --bind <id>` in the empty checkout.
When both already hold Tasks, reconcile the IDs before binding. Earlier Tasks
in a rebound checkout keep their old ID and disappear from `lf task list`
and the Desktop dashboard.
For a repository without an origin, read the ID with `lf config repo` on the
laptop and run `lf config repo --bind <id>` in the hub's checkout.

Waves, Projects, Tasks, their last published pull requests,
comments, ordering, and [work memory](#memory) created or edited on either
Machine appear on the other through the hub. In a fresh clone, create the
Wave before filing a Task in it:

```text
laptop$ lf wave create billing
laptop$ lf task create --wave billing "Meter usage events"
Meter usage events · 3e1c9a
laptop$ lf memory add --wave billing "Round line items before summing taxes."
laptop$ lf task sync
nothing unsent
laptop$ lf repo tracker
Hub mini.

mini$ lf task list --wave billing
3e1c9a · — · Meter usage events
mini$ lf memory list --wave billing
mem_4d8b10e7  local  billing  Round line items before summing taxes.
mini$ lf repo tracker
Hub this Machine.
```

`lf task list` shows a published PR's number and state, with its URL in JSON.
The hub carries that PR line for Tasks in the shared plan. The line stays
visible when new work starts and changes when the Task next publishes.

Planning records and work memory travel through the hub. Each Machine keeps
its own checkout, Sessions, transcripts, prompts, Graphs, processes, and
credentials. Claims follow your Git `user.email`. No Git refs are pushed or
fetched for the plan.

Set the hub once per Machine, not per repository; it serves every repository
whose clone is bound to the same repository ID on both Machines. The hub's
checkout selects Linear or Asana and the hub sends edits and reads tracker
changes. The hub sends those changes back with the rest of the plan.
`lf repo tracker` shows the hub's tracker queue alongside this Machine's
unsent plan edits. The Machine server saves the hub's tracker queue before
removing newly delivered Tasks from the unsent list. The CLI and Desktop
show the age of the saved queue during an outage, after a failed refresh, or
once it is a minute old. If the hub needs a tracker sign-in or its checkout
disagrees with yours about which tracker to use, the hub line tells you what to
run there. The hub is reached over SSH as you, and a teammate who can SSH to
the same Machine can name it as their hub too.
`lf machine hub` shows the current hub, any outage, and the unsent record count
across repositories. `lf machine list` marks the hub.
`lf machine hub --clear` makes this Machine its own hub again and keeps its
local plan. It reports tracker edits last seen queued on the previous hub.

**Local work continues while the hub is offline.** Local plan reads, saves,
hooks, and agent launches use this Machine's SQLite store. They can use the
plan while the hub is stopped. The Machine server exchanges on local saves,
on change notifications from the hub, and when it reconnects. It also polls
about every 15 seconds and backs off up to 60 seconds on errors.

Run `lf task sync` to ask the local server to exchange with a remote hub now.
On a repository without a tracker, `lf wave sync` also exchanges with the hub
before showing the Wave's status. A Machine that is its own hub already holds
the plan, so these commands need no server for hub exchange. If using a
remote hub and the local server is stopped, check `lf server status` or run
`lf install server`.

**Hub-ordered edits and first exchange.** The hub is the single sequencer for
shared fields:

- When two Machines edit the same field or memory note offline, both converge
  to the hub's arrival order. If the hub saves an edit and its reply is lost,
  the retry leaves any intervening edits in place.
- When two Machines edit different fields of the same record offline (for
  example, the title on your laptop and the description on the hub), both edits
  survive.
- When two people claim the same Task before seeing each other, the first claim
  holds by the writing Machine's claim time. The other's run stops and its work
  stays in its checkout.
- When you name a hub on a Machine that already holds records for a bound
  repository, the first exchange reads the hub first: for any record both hold,
  the hub's copy stands. The joining Machine sends records the hub lacks and
  fills in the last published PR on Tasks where the hub has yet to learn one.
  Waves registered separately at the same repository path use the hub's ID.
  The joining Machine moves its Tasks, notes, and child Waves under that ID.
  A Linear issue has the same Task ID on both Machines. From then on the
  joining Machine sends only what changes locally.

**Offline, unbound clones, and mismatches.** When the hub is unreachable, local
writes and launches keep working and unsent changes wait in SQLite until the
hub returns:

```text
$ lf repo tracker
Hub mini, failing since Nov 18 14:02, 2 unsent.
  3e1c9a
  wave billing
  machine "mini": unreachable: … ssh: connect to host mini port 22: Operation timed out
```

They drain automatically from the Machine server once the hub answers again.

A Task rental exchanges the repository plan with the Machine that rented it.
You can file a follow-up in another Wave or a Task without a Wave on the
rental. The renting Machine keeps exchanging while your laptop is offline.
Before giving the rental back, it copies Session history and drains unsent
plan records.

- **Unbound repository on the hub:** if the hub has no checkout bound to this
  repository ID, `lf repo tracker` shows the error on the hub line with the
  `lf config repo --bind <id>` command to run in the hub's clone, and only that
  repository backs off.
- **Protocol version mismatch:** if a Machine and its hub speak different plan
  protocol versions, the exchange fails with no partial writes and names which
  side to upgrade (`upgrade the hub` or `upgrade this Machine`).

A `tracker: { git: … }` key from earlier versions is read as no tracker.

### Linear or Asana (two-way sync)

Coworkers do not need to install `lf`: they keep working in Linear or Asana,
and changes stay synchronized both ways:

```bash
lf machine login linear                         # or: lf machine login asana
lf wave plan connect --all --team-key LOO       # Linear: one Team per repo; Tasks become LOO-12
```

For Asana, add your team to `.lf/config.yaml`:

```yaml
# .lf/config.yaml
tracker:
  asana:
    team: "<team-gid-or-url>"
```

| A coworker in Linear or Asana… | Loopflow… |
|---|---|
| Creates an issue | Adds it to `lf task list` |
| Edits the title or description | Updates the Task and notifies running agents |
| Leaves a comment | Delivers it to the Task's agents as a steer |
| Completes, cancels, or reopens it | Updates the Task to match |
| Makes it a sub-issue of another (Linear) | Lists it as that Task's child |

| You in Loopflow… | Coworkers see… |
|---|---|
| Create, edit, steer, complete, reorder, or delete | The same change |
| File a follow-up from a Task | A sub-issue of that Task's issue (Linear) or a subtask (Asana) |
| Start work on the Task | Issue moves to In Progress |
| Open, land, or abandon its PR | One linked PR on the issue, updated as its state changes |

In Linear, a Wave is one Linear Project and its Tasks are that Project's
issues. In Asana, it is a team project.

```bash
lf wave plan connect billing                       # make billing's Project in Linear
lf wave plan connect billing 'Refunds'             # or link the Linear Project named Refunds
lf wave plan connect billing https://linear.app/acme/project/refunds-1a2b3c4d5e6f
```

You can connect a new Wave directly to an existing Linear Project. A Linear
Project no Wave links stays out of Loopflow.

Loopflow registers Waves from an existing checkout's `.lf/wave/` files
without editing those files. When renting a Machine for a Linear Task,
Loopflow connects the Task's Wave to its linked Project on the rental.

### Offline tracker queue

Every tracker edit saves locally first and joins a per-repo outbound queue,
drained in short batches across commands so you don't burn rate limits. Offline
edits wait in the queue until you reconnect:

```text
$ lf repo tracker
Tracker: linear. 3 open · 1 recently retired.
  LOO-412  title · queued · Offline
  LOO-412  comment · queued · Offline
  LOO-398  complete · sent, waiting for linear to confirm
  LOO-377  title · retired · the tracker kept a different value
```

- **Queued.** The hub sends the edit even if someone changed the same field in
  the tracker while it was queued. When the tracker accepts it, Loopflow
  confirms the edit and adopts the tracker's canonical text (such as
  reformatted Markdown).
- **Waiting to confirm.** When a send's reply is unknown, the hub checks the
  tracker (at most once every 10 minutes). If the sent value is there, the edit
  is confirmed. If the tracker still holds the value the edit was based on,
  the hub retries. Run `lf task sync LOO-398` to check now.
- **Retired.** When the tracker shows a different value after an unconfirmed
  send, its value stands. The retirement appears for one day. A newer queued
  edit still goes out. This applies whether the hub is here or on another
  Machine.

- **Rate limited:** when Linear refuses a request with a 429, Loopflow holds
  back only what Linear limited. A limit on one mutation (Linear limits
  linking PRs more tightly than other writes) holds that mutation until
  Linear says it refills; new Tasks, comments and state changes keep going
  out. Only an exhausted hourly allowance holds every
  write until its reset. Turn on `logs: { linear_requests: true }` in
  `~/.lf/config.yaml` to see which operation was held:

  ```text
  $ lf history linear --since 1h
  COMMAND                   OPERATION                         SENT      HELD  COMPLEXITY
  lf                        LinkAttachment                       2         3          4
  lf task create            DeliverTaskCreation                  1         0         30
  ```

In a connected repository a new Wave's Project goes to Linear with it. If that
send fails, `lf wave status` shows `Project … (local)` and its Tasks wait in the
queue until `lf wave create <wave>` makes it. Linking another Linear Project
replaces the one Loopflow made while none of the Wave's Tasks is in Linear yet.
A Task in no Wave goes to Linear right away, as a team issue.

`lf repo tracker` also shows any unsent plan entries or exchange errors for
the [hub](#through-a-hub-machine).

## Waves

A Wave groups related Tasks under a lasting objective (`GOAL.md`), curated
[memory](#memory), its Project, and shared defaults. Every Task in the Wave
starts with that context.

### Goal and memory

```bash
lf wave create billing                          # registers it and commits .lf/wave/billing/ on main
$EDITOR .lf/wave/billing/GOAL.md                # who benefits and what improves
lf memory add --wave billing "Round line items to minor units before summing taxes."
lf task create --wave billing --title "Meter usage events"
```

```markdown
<!-- .lf/wave/billing/GOAL.md -->
## Objective

Replace legacy billing with metered usage so customers pay for what they run.

## Process

Make mechanical changes directly; write a scratch design first when the change
crosses storage, auth, or public APIs.
```

`GOAL.md` is ordinary Markdown in Git, reviewed in PRs. Decisions, dead ends,
and operational facts live in [work memory](#memory). Notes saved with
`lf memory` appear immediately across worktrees and sync to teammates without
touching `main`. In the Wave's conversation (`lf resume --wave billing`), you
can promote lessons from child Tasks and Waves, update stale notes, and
retire entries that no longer apply.

### Defaults per Wave

```yaml
# .lf/wave/billing/config.yaml (committed, inherited by every Task in the Wave)
graph: code
agent: claude
skills:
  implement:
    agent: claude:opus
context:
  budgets:
    memory_tokens: 20000
```

```bash
lf --wave billing set machine mini              # private override: your machine for this Wave
lf --wave billing set agent codex               # private override: your agent; team's stays claude
lf wave status billing                          # shows every effective setting and where it came from
```

Wave `config.yaml` overrides `.lf/config.yaml`, and your private
`.lf/config.local.yaml` (edited by `lf set`, shared across this clone's
worktrees) overrides both. Use `lf unset <key>` to remove a personal override.
See [Configuration](config.md) for the complete precedence rules.

### Operate a Wave

```bash
lf --wave billing wave-operate "invoices first"   # one finite pass over its Tasks
lf resume --wave billing                          # open the Wave's ongoing conversation
lf wave status billing                            # the Wave's Project, Tasks and runtime state
```

`wave-operate` reviews every started Task you own (leaving running Graphs alone
and continuing stopped ones), skips paused Tasks, lists unstarted backlog for
you to pick, and leaves teammates' Tasks untouched. Run it on a schedule with your OS scheduler:

```bash
# Linux crontab (or a macOS LaunchAgent when Keychain access is needed):
# 0 9 * * *  cd ~/src/product && lf -b --wave billing wave-operate
```

On macOS, scheduled commands that need Keychain credentials belong in a
LaunchAgent under `~/Library/LaunchAgents` rather than cron.

### Projects

```text
$ lf wave create billing ; lf wave create billing/refunds
$ lf task create --wave billing/refunds --title "Refund a mischarged invoice"
Refund a mischarged invoice · LOO-14
$ lf wave status billing/refunds
…
  Refund a mischarged invoice   LOO-14   unstarted
```

A Wave is one Project, made with the Wave: `lf wave create billing/refunds`
makes the Project `refunds`, and in a repository with Linear or Asana makes it
there too before it returns. Can't reach the tracker? The command fails and
says to run it again, which makes it. A Wave that arrived without one (from
an upgrade) gets its tracker Project from that command or the first Task sent
into it; `lf wave sync` and Desktop's refresh never make one. Until then `lf
wave status` and Desktop say the Project is not in the tracker yet and name
the command that makes it. Tasks reordered meanwhile keep that order in the
tracker. A Task
in a Wave is in its Project, and lists under that Wave only. A Task in no
Wave is in no Project.

The Project has a name, a summary and a status, and `lf wave status` and
`lf wave plan billing --json` show it. It starts and ends in the tracker:
rename it or mark it completed in Linear, and `lf wave sync` shows the same
here. An ended Project is still the Wave's, and new Tasks still join it.

In Linear, an issue in a linked Project appears under that Project's Wave on
other Machines. A Task with no Wave goes to Linear as a Team issue with no
Project. Other Machines syncing the Team import it as a Task with no Wave.
Issues in unlinked Linear Projects stay out of Loopflow.

`lf task move` puts a Task in the new Wave's Project. A started Task keeps its
worktree and PR wherever it is.

### Nested Waves

Create `.lf/wave/infrastructure/release/GOAL.md` and address it as
`infrastructure/release`. Agents read the parent's `GOAL.md`, then the child's
(siblings stay out), and inherit [work memory](#memory) up through parent Waves
to the repository.

### Rename or remove a Wave

```bash
lf wave rename billing payments          # moves files on main; keeps Tasks, ID, and memory; renames its Project
lf wave remove payments --preview        # preview what happens to Tasks, Sessions, and active memory
lf wave remove payments                  # moves open Tasks and carries active memory to the parent Wave or repository
lf wave remove payments --delete-backlog # delete unstarted Tasks instead; started ones always move
```

Removal retires the Wave and its children, carries active memory entries to the
surviving parent Wave (or repository), and keeps completed history readable via
`lf wave show payments`. Entries that arrive later from another Machine for the
removed Wave land on that same parent; retired entries stay in history, and an
entry already promoted elsewhere stays with its new owner. A new Wave later
created with the same name starts with its own empty memory. You can then
connect another Wave to the same Linear Project.

## Memory

Record decisions, constraints, and dead ends on any work node—a repository,
Wave, sub-Wave, or Task—with `lf memory`:

```bash
lf memory add --wave billing "Round line items to minor units before summing taxes."
lf memory add --task LOO-14 "Stripe webhook retries use the same idempotency key for 24h."
lf memory list --task LOO-14
```

```text
$ lf memory list --task LOO-14
mem_9a1c4f02  local  LOO-14  Stripe webhook retries use the same idempotency key for 24h.
mem_4d8b10e7  inherited  billing  Round line items to minor units before summing taxes.
mem_2f0e6b11  inherited  repository  Run payment fixtures against the local mock port.
```

Read, search, update, promote, or retire entries using their full `mem_…` ID or
any unique prefix:

```bash
lf memory show mem_4d8b                     # full text, owner, source, and timestamps
lf memory search "idempotency"             # search notes across the repository
lf memory edit mem_4d8b "Round each line item before summing taxes."
lf memory promote mem_9a1c                  # Task → Project billing (keeps ID and source)
lf memory promote mem_9a1c --repository     # jump straight to an ancestor scope
lf memory retire mem_9a1c                   # stop including in default reads and launches
lf memory list --wave billing --local       # only entries owned directly by billing
lf memory list --wave billing --retired     # include retired entries
```

`lf memory add` and `lf memory edit` also read from `--file <path>` or piped
stdin (with no text and an open terminal stdin, they exit with a usage error
instead of waiting). A note is its text; its first line reads as the heading.
Editing and promotion require active entries.
`lf memory show` also reads retired entries.

### Scopes and inheritance

`lf memory` picks its target in order: `--task <ID>`, `--wave <name>`,
`--repository`, the current checkout or Session owner, then the repository.

With no scope selected, `lf memory list` shows active notes across the
repository, including notes on Waves. `--local` in that context shows only
repository notes.

Memory inherits up the chain:
**Task → parent Tasks → Project → Wave → parent Waves → repository**.
For selected Work, `lf memory list` shows local and inherited active entries, one line each,
labelled with its owning Work (`--local` shows only the selected node). A
multi-line note ends in `…`; `lf memory show <id>` prints the whole note. At startup and
after compaction, agents receive active memory along the same chain. When the
notes outgrow the hook's 10,000-byte limit, the hook points to the context
manifest, which holds the full text and source for each entry
([Context budgets and assembly](config.md#context-budgets-and-assembly)).

With a scope flag, search reads the same local and inherited entries as
`lf memory list`. Use `--retired` to include retired matches.

Completing a Task leaves its memory on that Task until you promote what lasts.
`lf memory promote <id>` moves an entry one step up the chain (or directly to an
ancestor with `--task`, `--wave`, or `--repository`), keeping its
`mem_…` ID and original source. Promoting at repository scope or to a
non-ancestor returns an error.

Open **Memory** from a Repository, Wave, or Task in Loopflow Desktop to curate
the same notes. Use `lf memory list --subscribe --json` to watch that list from
a terminal or another client. The JSON reading identifies `selected` and each
entry's `owner` with a `WorkRef` (`{"kind": "repository" | "wave" | "project" | "task", "id": "…"}`),
and includes the repository's delivery status in `hub`, with its Machine ID
in `machine_id`. An unregistered repository returns an empty list with
`selected: null` and `hub: null`. [Loopflow Desktop](surfaces.md#loopflow-desktop)

### How memory travels

Entries live in `~/.lf/loopflow.db`, so an entry added in one worktree appears
immediately in sibling worktrees on the same Machine with no commit and no
network.

Across Machines, memory travels through your configured
[hub](#through-a-hub-machine)—on **both** trackerless and
Linear/Asana-connected repositories—without touching Git refs, `main`, your
working tree, or your tracker. A Machine that is its own hub keeps its memory
locally and serves it to Machines that select it as their hub. Renaming a
Wave keeps its memory attached.

- **Immediate local saves, background sync:** `lf memory` commands save to and
  read from the local store directly without waiting on the hub. Your Machine
  server exchanges changes in the background when either side saves them.
  Run `lf task sync` to exchange now.
- **Concurrent edits:** two Machines adding entries at the same time create
  distinct rows with no conflict. Concurrent edits to the same note converge
  to the hub's arrival order—never wall clocks—and keep the note's text
  together as one revision. An edit arriving after a retirement still leaves
  the entry retired.
- **Offline writes:** adding, editing, promoting, or retiring offline saves
  locally and waits in SQLite until the hub answers again. Check
  `lf repo tracker` for unsent entries and errors.
- **Entries arriving before their Work:** if another Machine writes memory for a
  Wave or Task your local store does not have yet, the entry stays stored and
  surfaces under that Work once it arrives.
- **Where entries go:** memory travels through your configured hub and enters
  descendant agents' prompts. Earlier text can remain on the hub and peer
  Machines; retiring an entry stops future inclusion without erasing history.
  Never write secrets into memory.

## Reference

**Task identifiers.** Ticket aliases (`LOO-12`, case-insensitive), full IDs, or
unique prefixes of four or more hex digits (`abcd`, `lf-abcd`, `task_abcd`).

**Parent.** `--parent <ID>` on `lf task create` or `lf task update` names the
parent; plain `lf task create` files top-level work, and `--parent none` on
`lf task update` clears the parent. An unknown ID is an error naming it, and so
is a parent that would be its own descendant. `lf task create --json`,
`lf task status --json` and `lf task show --json` carry `parent`, the
parent's row as `lf task list --json` prints it, or `null`, so
`.parent.identifier` reads the same from all three. The last two also carry
`children`, the same rows, `[]` when there are none. Each row carries
`parent_id`, the parent's `id` or `null`, so a list can nest. A child's own
`lf task status` prints `parent: LOO-12`.

**Graph selection.** A Task keeps the graph it took up. Before its first run:
the one named on `lf task run LOO-12 GRAPH`, then its Wave's default, then
`graph:` in `.lf/config.yaml`, then builtin `code`. `lf task run LOO-12 --from
demo` starts at any step; starting from an interactive step only puts the Task
there. See [Orchestration](orchestration.md#where-a-person-takes-part).

**Membership and lifecycle.** A [follow-up](#file-follow-ups-from-a-task) is
filed in its parent's Wave and Project, and stays there if the parent later
moves. `lf task move LOO-12 --wave billing` (or `--no-wave`) moves a Task while
keeping its Session, checkout, PR, and Graph. A Task keeps one worktree and one current PR at a time, with PRs over time:
once a PR merges on a Task that stays open (conducting children, or after
`lf task reopen`), `lf task run <ID> --from <step>` (or `lf submit`) starts
the next pass and opens the next PR linked to the same issue.

`lf task complete` updates status only on a leaf Task (or queues completion if
the leaf's PR is still open). On a parent with open children, bare
`lf task complete` refuses and writes nothing; pass `--children rehome` to move
direct open children up to the nearest open ancestor (or top level) or
`--children abandon` to mark merged descendants `done` and abandon the rest
(refusing without writing if any descendant it would abandon has a running
Graph, headless run, or active turn, or if the parent's own PR is unmerged).
`lf task complete --json` carries `children`: each affected child's row, its
`outcome` (`done`, `abandoned`, or `rehomed`), and its own `children` (`[]`
when none or when `rehomed`). `lf task reopen` works on both done and abandoned
Tasks, restoring started Tasks to `started` (or `unstarted` if never started)
and turning auto off; closed PRs and deleted branches are not restored.
`lf task abandon` cancels the Task, closes its PRs, and deletes its branches,
leaving any open children linked and open.

**Idempotent creation (`--request-id`).** Scripts and Desktop can pass
`--request-id <id>` to `lf task create` so a lost reply never creates a
duplicate Task. Inspect `lf server receipt <id> --json` (read-only; returns
`null` if absent), or repeat the exact command with the same ID. Creation JSON
returns `{task, graph, session_id, milestone}` (`filed` without `--run`,
`admitted` with `--run`, where setup finishes inside the Task's conversation;
if setup fails, `lf resume --task <ID>` retries it). See
[Recover a submitted creation](server.md#recover-a-submitted-creation).

**Tracker and hub sync notes.** `lf task sync` asks the local Machine server to
exchange the repository's plan and [work memory](#memory) with a remote hub
now. A Machine that is its own hub already holds its plan.
`lf task sync LOO-12` also asks the hub to exchange that Task with Linear or
Asana. The local server exchanges plan edits before the hub checks the Task.
`lf wave sync billing` reads tracker changes, gives billing's Project priority
among pending saves, and reads the full Linear Project and its issues right
away. Each tracker request has up to 15 seconds to finish. Background
refreshes (including Desktop) read Team changes and drain pending saves on each
tick, and scan a Project's full issue list on first link and once an hour.
Task edits, comments, completions, and moves arrive through the Team feed.
Manual reorders catch up on the hourly scan or right away on
`lf wave sync`. A save that stays queued shows in status with its last error
when available. `lf task sync` shows what is still unsent. If Linear updates an
issue or Project without bumping `updatedAt`, Loopflow adopts the fresh reading
and keeps your local edits queued. An issue moved into another Wave's Linear
Project moves to that Wave.

Every flag: [`lf task`](lf-reference.md#lf-task), [`lf wave`](lf-reference.md#lf-wave), [`lf memory`](lf-reference.md#lf-memory).

Next: [Sessions](sessions.md): persistent conversations, multi-view attach,
and crash recovery.
