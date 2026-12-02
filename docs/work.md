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
the same shared context: the Task's title, notes, thread, checkout, `scratch/`,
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

`lf steer` says who will read it:

```console
$ lf steer LOO-12 "keep the retry budget at 3"
Saved 0199a2f1 · session_675c… will read it after a tool call or on its next turn
```

A steer reaches every Session working on the Task before its next Graph step,
after a tool call or on its next turn. An idle Task conversation wakes for it.
Comments from teammates in Linear or Asana
arrive the same way. When the Task runs on another Machine, the steer goes to
that Machine ([Steer and read a Task another Machine runs](dev/machines.md#steer-and-read-a-task-another-machine-runs)).

`lf steer LOO-12 --json` returns the receipt: `delivery.reached` is `owner`
(the steer is in the store of the Machine running the Task), `shared` (it is
in Linear, Asana or the plan carrier, waiting for that Machine to sync) or
`here` (only this Machine has it so far); `delivery.runs_on` names the Machine
the Task runs on, or `null`. The CLI prints `delivery.sentence`, which gives
individual lines for one or two Sessions and counts for three or more.
`delivery.sessions` contains every Session the answering Machine can see.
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
own, and a PR merged by hand on GitHub shows at the next `lf pr reconcile`.

`lf wave show` lists a child under its parent. Any open child whose parent is
done or abandoned is listed on its own; its link stays.

## Finish

```bash
lf --task LOO-12 land --wait-and-fix   # merge its PR, repairing CI until it lands
lf task complete LOO-12                # mark a leaf Task done
lf task reopen LOO-15                  # reopen a done or abandoned Task
```

A Task whose Graph reaches `end` requests completion automatically (waiting
for its PR to merge if it has one). If you land a PR outside its Graph, mark
the Task done with `lf task complete`. See [Pull requests](ops.md#pull-requests)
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

```bash
lf repo tracker                    # how this repository's plan travels, and what's unsent
lf task claim LOO-12               # claim ownership; previous owner's Sessions are notified
lf task unassign LOO-12            # clear ownership; history stays intact
```

### Through Git (default, zero accounts)

Without Linear or Asana, the plan travels with the repository. Clone it on a
second Machine and the plan is there, with nothing to set up:

```text
laptop$ lf task create 'plan smoke'
plan smoke · 3e1c9a
laptop$ lf repo tracker
Plan: Git origin.

mini$ lf task create 'from mini'
from mini · 8b4d2e
mini$ lf task list
3e1c9a · — · plan smoke
8b4d2e · — · from mini
```

The Task is on the remote in seconds. In a fresh clone, the first command that
reads the plan (`lf task list`, `lf wave list`, `lf wave show`, `lf wave status`,
`lf wave plan`, `lf plan list`, `lf plan board`, or `lf repo tracker`) reads the
remote before it answers, even if you already ran `lf task create` there first.
Later reads answer from this Machine's local store without fetching. If that
first read fails or takes more than five seconds, the command still answers from
the local store and waits a minute before trying again on a later read. A
teammate who clones the repository sees the same plan, and their Tasks appear
in yours: no account and no server, only push access to the repository.

Every Task, Project, Wave, comment, order, and [memory entry](#memory) you
change travels: renaming a Wave on the laptop renames it on the mini, and
reordering the backlog reorders it for everyone. Only planning and work memory
travel: checkouts, Sessions, Graphs and processes stay on the Machine that ran
them. Claims follow your Git `user.email`.

Every command saves on this Machine first, so nothing waits on the network.
Each Machine pushes its plan to a ref of its own on `origin`
(`refs/loopflow/plan/<machine id>`) as part of the save, for five seconds at
most. Its server fetches the others’ refs about every 30 seconds while it owns
open Tasks in the repository, and once a minute while the repository has open
Tasks or Waves here. A running Graph step
keeps checking its repository if the server exits. `lf task sync <issue>` does
both now. The refs stay out of
`git branch`, `git status` and a plain clone. A repository without `origin`
or a hub reads `Plan: this Machine.` and sends nothing.

When two Machines change the same field, the later change wins on every
Machine. Nothing is marked lost and nothing asks you to choose; the earlier
value is in its Machine's ref history. When two people claim the same Task
before either has seen the other, the first claim holds: the other's run stops
and its work stays in its checkout.

Offline, commands still save, read what this Machine last saw, and the changes
wait:

```text
$ lf repo tracker
Plan: Git origin, failing since Nov 18 14:02, 3 unsent.
  3e1c9a
  5b20c4
  wave billing
  fatal: unable to access 'https://github.com/acme/product/': Could not resolve host: github.com
```

They go when the remote answers again.

A Wave has one name in a repository. `lf wave create` and
`lf task create --wave` read the plan first, so a Wave a teammate just made
is the one you join. When two Machines each made one offline, neither
overwrites the other, and the line says what is waiting:

```text
$ lf repo tracker
Plan: Git origin, 3 not taken.
  wave design from mini has the name of a Wave here; `lf wave rename design <new name>` on either Machine lets both arrive
```

```bash
lf wave rename design design-site     # on either Machine
lf task sync 3e1c9a                   # on the other: each now holds both Waves, their Projects and Tasks
```

The plan is as private as the repository. Anyone who can fetch it can read the
plan, and anyone who can push to it can change any Task.

### Seconds, not a minute: a hub

```bash
lf machine add mini        # once, if mini isn't saved yet
lf machine hub mini        # this Machine also exchanges its plan with mini, live
```

```text
$ lf repo tracker
Plan: Git origin.
Hub mini.
```

Name an always-on Machine as the hub and a change on one Machine reaches the
others in seconds; an open list on the laptop changes when you retitle a Task
on the mini. The hub is a faster way for the same plan to travel, not its home.
Git keeps carrying every change, so a hub that is off costs only the speed:

```text
$ lf repo tracker
Plan: Git origin.
Hub mini, failing since Nov 18 14:02, 2 unsent.
  3e1c9a
  wave billing
  machine "mini": unreachable: … ssh: connect to host mini port 22: Operation timed out
```

Set the hub once per Machine, not per repository; it serves every repository
on that Machine (the full plan on repositories without Linear or Asana, and
[work memory](#memory) on repositories connected to Linear or Asana), and needs
its own clone of each.
It is reached over SSH as you, and a teammate who can SSH to it can name it
too. A hub running a different `lf` says which side to update and how
(`ssh -- 'mini' 'lf install'`). `lf machine hub --clear` stops using it and
loses nothing; `lf machine list` marks the hub.

A repository without `origin` can still use a hub. With no ref to tell its
clones they are the same repository, say so once: `lf config repo` prints the
repository id on the first Machine and `lf config repo --bind <id>` sets it in
each other clone, the hub's included. The first plan read after binding pulls
the plan from the hub before it answers:

```text
mini$ lf config repo --bind 6f9a2c40-…
6f9a2c40-…
mini$ lf task list
3e1c9a · — · plan smoke
```

A Machine still running an earlier `lf` keeps reading the old
`refs/loopflow/planning/*` and sees none of these changes until it updates. A
`tracker: { git: … }` key from earlier versions is read as no tracker.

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

### Offline queue and conflict resolution

Every tracker edit saves locally first and joins a per-repo outbound queue,
drained in short batches across commands so you don't burn rate limits. Offline
edits wait in the queue until you reconnect:

```text
$ lf repo tracker
Tracker: linear. 3 open · 1 lost.
  LOO-412            title · queued · Offline
  LOO-412            comment · queued · Offline
  LOO-398            complete · sent, waiting for linear to confirm
  LOO-377  9f2c41d0  title · conflicted · lost: "Offline rename" · linear: "Renamed in Linear"
Answer a lost line: lf repo tracker answer <id> --keep-theirs, or --use-mine.
```

- **Waiting to confirm:** sent, reply not yet observed. Loopflow reads the
  tracker before sending more edits for that Task (at most once every 10
  minutes; run `lf task sync LOO-398` to check now).
- **Conflicted (lost):** a coworker edited the same field before yours arrived,
  so the tracker's value won. Both values stay visible until you run
  `lf repo tracker answer 9f2c41d0 --keep-theirs` or `--use-mine` (or click
  **Keep** / **Use mine** in Desktop, or run `lf task sync LOO-377 --keep-theirs`).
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

`lf repo tracker` also shows the repository's Git and hub carrier status for
[work memory](#memory) (including unsent entries or remote errors), since
memory travels over `refs/loopflow/plan/<machine id>` even when Linear or Asana
carries Tasks and Projects.

## Waves

A Wave groups related Tasks under a lasting objective (`GOAL.md`), curated
[memory](#memory), its Project, and shared defaults. Every Task in the Wave
starts with that context.

### Goal and memory

```bash
lf wave create billing                          # registers it and commits .lf/wave/billing/ on main
$EDITOR .lf/wave/billing/GOAL.md                # who benefits and what improves
lf memory add --wave billing --title "Rounding" "Round line items to minor units before summing taxes."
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
and operational facts live in [work memory](#memory) (`lf memory`) instead of a
committed `MEMORY.md` file: new entries appear immediately across worktrees and
sync to teammates without touching `main`. The Wave's conversation
(`wave-session`, opened with `lf resume --wave billing`) curates it—promoting
lessons from child Tasks and Waves, updating stale notes, and retiring entries
that no longer apply.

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
lf memory add --wave billing --title "Invoice rounding" \
  "Round line items to minor units before summing taxes."
lf memory add --task LOO-14 "Stripe webhook retries use the same idempotency key for 24h."
lf memory list --task LOO-14
```

```text
$ lf memory list --task LOO-14
Memory for LOO-14
mem_9a1c4f02  local      LOO-14      —                 Stripe webhook retries use the same idempotency key for 24h.
mem_4d8b10e7  inherited  billing     Invoice rounding  Round line items to minor units before summing taxes.
mem_2f0e6b11  inherited  repository  Test isolation    Run payment fixtures against the local mock port.
Plan: Git origin.
```

Read, search, update, promote, or retire entries using their full `mem_…` ID or
any unique prefix:

```bash
lf memory show mem_4d8b                     # full text, owner, source, and timestamps
lf memory search "idempotency"             # search note titles and bodies
lf memory edit mem_4d8b --title "Tax rounding" "Round each line item before summing taxes."
lf memory promote mem_9a1c --to-wave billing # Task -> Wave billing (keeps ID and original source)
lf memory promote mem_9a1c --to-repository  # jump straight to an ancestor scope
lf memory retire mem_9a1c                   # stop including in default reads and launches
lf memory list --wave billing --local       # only entries owned directly by billing
lf memory list --wave billing --retired     # include retired entries
```

`lf memory add` and `lf memory edit` also read from `--file <path>` or piped
stdin (with no text and an open terminal stdin, they exit with a usage error
instead of waiting). Omit `--title` when editing to keep the current title, or
pass `--title ""` to clear it. Editing and promotion require active entries.
`lf memory show` also reads retired entries.

### Scopes and inheritance

Use `--task <ID>`, `--wave <name>`, or `--repository` to set the scope.
Inside a recorded Session's checkout, `lf memory add` and `lf memory list`
default to the Session's current Work. For example, after you bind a Session on
`main` to a Task, an unqualified save belongs to the Task. In a bare terminal
or another checkout, the commands use the checkout's Work or the repository.

Memory inherits up the chain:
**Task → parent Tasks → Wave → parent Waves → repository**.
`lf memory list` shows both local and inherited active entries, each labelled
with its owning Work (`--local` shows only the selected node). At startup and
after compaction, agents receive active memory along the same chain. When the
Wave address changes, later refreshes follow its ID to the new goal and the
same notes, even if the old name is reused. When the notes outgrow the hook's
10,000-byte limit, the hook points to the context
manifest, which holds the full text and source for each entry
([Context budgets and assembly](config.md#context-budgets-and-assembly)).

Search reads the same local and inherited entries as list when you use a scope
flag or run it in the calling Session's checkout. Otherwise it searches across
the repository. Use `--retired` to include retired matches. Show looks up the
note by ID in the repository and reports its owner.

Completing a Task leaves its memory on that Task until you promote what lasts.
Name the receiving ancestor with `--to-task`, `--to-wave`, or
`--to-repository`. Promotion keeps the `mem_…` ID and original source.
Repeating a promotion after the note reaches the destination or moves farther
up reports its current owner without another edit. A destination on a different
branch of the Work hierarchy returns an error.

Open **Memory** from a Repository, Wave, or Task in Loopflow Desktop to curate
the same notes. Use `lf memory list --subscribe --json` to watch that list from
a terminal or another client. While the list stays open, it checks Git and any
configured hub each minute, even in an empty clone. The text and JSON lists show
the selected Work and the repository's carrier status. The JSON reading includes
owner names by ID and each active note's promotion destination, when it has one.
JSON save replies include the note ID and its effective owner.
[Loopflow Desktop](surfaces.md#loopflow-desktop)

### How memory travels

Entries live in `~/.lf/loopflow.db`, so an entry added in one worktree appears
immediately in sibling worktrees on the same Machine with no commit and no
network.

Across Machines, memory travels over `refs/loopflow/plan/<machine id>` on
`origin` and any configured [hub](#seconds-not-a-minute-a-hub) in both
trackerless and Linear/Asana-connected repositories. Sharing leaves `main`,
your working tree, and your tracker alone. Git reads and writes plan refs
using `origin`'s fetch URL, even when code has a separate push URL.
Removing `origin` pauses Git sharing while local saves and hub sharing continue.
On a Linear- or Asana-connected repository,
the plan ref carries memory entries, Wave registrations and Task issue links.
The tracker carries Projects, Tasks and comments. The Machine that creates a
Wave publishes its ID and address, and the follower uses that same ID.
Renaming the Wave keeps its memory attached.

- **Immediate visibility and sync.** Desktop saves locally and runs the
  five-second sharing attempt in the background. CLI saves wait up to five
  seconds for the same attempt. `lf memory list`, `lf memory show`, and
  `lf memory search` can discover the first note in an empty clone, even if
  the clone has already synced. These reads wait up to five seconds for the
  exchange and share the minute poll's attempt window. A new Session checks
  for shared notes before selecting Work and passes any new notes to the first
  turn. It can reuse a recent check or wait up to five seconds for incoming
  records. The Session opens once the incoming checks have applied the records
  they can, while any outgoing publication continues. If an incoming check
  fails, is still running at the deadline, or leaves records waiting to be
  applied, the first turn reports that alongside the notes available locally.
  Desktop Memory updates as the exchange finishes. Run `lf memory sync` to exchange now,
  bypassing the automatic retry timers.
  `lf task sync` and `lf wave sync` exchange memory alongside tracker changes.
- **Concurrent edits:** two Machines adding entries at the same time create
  distinct rows with no merge conflict. Concurrent edits converge on one whole
  `(title, body)` revision so one edit's title never mixes with another's body.
  An edit arriving after a retirement still leaves the entry retired.
- **Offline writes.** Adding, editing, promoting, or retiring offline saves
  locally and queues until the remote or hub answers again. The Machine
  retries queued Git and hub changes after Memory closes, even after the last
  note retires or before the checkout has made its first send. Opening other
  screens leaves queued Git changes on their retry schedule.
  If you remove or change `origin` or the hub while a send is waiting to start,
  the notes stay local for the next exchange with the configured destination.
  A transfer already underway finishes with the destination it started with.
  Check `lf memory list` for unsent records and carrier errors. An unsent count
  of zero means the carrier took all local changes for transport. A follower
  applies them on its own exchange. A new fetch URL for `origin` gets the
  plan on the next eligible background check and reports `checking` until it
  answers. Removing `origin` clears its notices from Memory and Session
  context. After a failed Git exchange, the next save fetches and applies
  peer notes as well as pushing local changes.
  Memory and `lf memory sync` report publication failures. Incoming checks
  continue while a rejected publication waits to retry. The CLI and server
  share the Git retry and hub publication schedules, including after a restart.
  Memory, provider hooks and `lf context` show when an incoming check failed,
  has yet to finish, or left records waiting to be applied. Context inspection
  reads the saved status immediately. List, search, show and context include
  these notices in `incoming_notices` with `--json`, including an empty search
  or missing entry.
- **Entries arriving before their Work:** if another Machine writes memory for a
  Wave or Task your local store does not have yet, the entry stays stored and
  the Memory panel, `lf memory list`, and provider hooks report how many
  notes in the repository are waiting for their Work. Once that Wave or Task
  arrives, the entry surfaces under it automatically.
- **Where entries go:** memory travels through the repository's `origin` and
  configured hub and enters descendant agents' prompts. Earlier revisions can
  remain in Git ref history and on peer Machines; retiring an entry stops future
  inclusion without erasing history. Never write secrets into memory.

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
`lf task reopen`), `lf task run <ID> --from <step>` (or `lf pr submit`) starts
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

**Tracker sync notes.** `lf task sync LOO-12` exchanges one Task now;
`lf wave sync billing` reads tracker changes, then gives billing’s Project
priority among pending saves. A save that stays queued shows in status with
its last error when available. A linked Linear Wave also reads its Project and issues. Without a
tracker, both commands exchange the repository’s plan through Git and its
configured hub. `lf task sync`, `lf wave status --sync`, and `lf memory sync`
also exchange [work memory](#memory) through Git and any configured hub on
Linear- and Asana-connected repositories. `lf task sync` also shows what each still has unsent. If Linear updates an issue or
Project without bumping `updatedAt`, Loopflow adopts the fresh reading and
keeps your local edits queued. An issue moved into another Wave's Linear
Project moves to that Wave.

Every flag: [`lf task`](lf-reference.md#lf-task), [`lf wave`](lf-reference.md#lf-wave), [`lf memory`](lf-reference.md#lf-memory).

Next: [Sessions](sessions.md): persistent conversations, multi-view attach,
and crash recovery.
