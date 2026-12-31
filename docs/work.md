# Work

You've handed off a Task: `lf work create`, then `lf run`. This page picks up
from there: handing off several at once and stacking them, steering one while
it runs, seeing where everything stands, sharing the plan with teammates, and
grouping related work into named areas.

`lf work ls` lists the repository’s Work from a Git checkout and shows the
saved **My Work** plan outside Git. Use `lf work ls --all` for that plan from
a checkout, or `lf work show <ID>` to read a saved brief from anywhere.

## Run Tasks in parallel

```bash
pbpaste | lf work create                     # first line is the title, the rest its notes
lf run LOO-12                                # admits its Flow and returns immediately
lf run LOO-12 --open                         # admits its Flow and opens its conversation
lf run LOO-13 --stack-on LOO-12              # forks from LOO-12's branch before it lands
lf capture-tasks                             # talk through an idea; the agent files the Tasks
```

Each Task gets its own Workspace under `~/.lf/workspaces/<repo>/<slot>`
(override per Machine with [`workspaces_dir`](config.md#workspaces-directory)),
its own branch, and at most one open pull request. Existing worktrees stay at
their current paths. Every agent working on a Task starts from
the same shared context: the Task's title, notes, thread, Workspace, the scratch directory,
[work memory](#memory), and briefs inherited from parent Work.

A new Task branches from `origin/<default>` as of the
last background fetch (its first `lf sync` catches up). Loopflow keeps one
warm worktree at `.ready` in the repository's workspace directory. New Task
checkouts and `lf worktree create` can both reuse it when creating a branch. Loopflow
replenishes it in the background. `lf worktree prune` leaves it alone, and deleting it
is safe.

To stack a dependent Task, pass `--stack-on LOO-12` when starting it, or
run `lf sync LOO-12` inside an existing Task's Workspace to stack it on `LOO-12`.
`lf sync` carries the child through the parent's updates and squash merge, and
on to the parent's next PR when the stacked one closes unmerged; `lf sync main`
detaches it back onto the default branch.

`lf run` and `lf worktree create --work <ID>`
prepare the Task's primary conversation without starting a provider process.
Selecting a Task whose conversation has never started or is dormant shows its
brief, PR, Run status, and any saved transcript in **Chat** without starting a
provider. From Chat, send a message or switch to **TUI** to start the
conversation. To attach from the CLI, use `lf resume` or `lf open`. An in-place
`lf -i run` uses your current terminal instead. Pass `--open` to attach when
launch returns. A direct CLI call attaches in the current terminal, while an
agent tool call opens a sibling tab
([Workspaces](workspaces.md#choose-where-it-appears)). If opening fails, the Run
keeps running: fix the host issue and run `lf open LOO-12`.

When you attend a manual Task with `lf attend` (`lf work attend`), its opened
conversation stays open while the Run executes (shutting down its provider
process after 30 minutes idle with no attached terminal viewer, and waking on
checkpoints or steers) and comes back automatically after a kill, crash, or
reboot ([Sessions](sessions.md#idle-shutdown-and-resident-cap)).
If you quit it during a Run, the next checkpoint reopens it in a held terminal
when the Task is unpaused. On unattended or `auto` Tasks, checkpoints never
start or wake their own conversation. Unattending a Task (`lf unattend LOO-12`)
or turning on `auto` (`lf work update LOO-12 --auto on`) shuts down an idle, unviewed
Task conversation cleanly once its turn settles. Attach anytime with
`lf resume LOO-12`.

To investigate a failure, run `lf incident` inside any Task Workspace (even
after the Task is done) to run an independent investigation with that Task's
context without changing its Run position or completion state.

## Steer work in flight

```bash
lf steer LOO-12 "keep the retry budget at 3"   # delivered at the next step or turn
lf work show LOO-12 --json                     # saved brief, active run_id, and comments
lf run pause <RUN_ID> --stop                   # stop its running Flow; stay in Working
lf run pause <RUN_ID>                          # pause the Run and keep the conversation open
lf run LOO-12                                  # continue from the saved step
lf work unassign LOO-12                        # push branch, remove checkout, return to unstarted
```

`lf steer` names the running Flow step or batch first.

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

If the Run has stopped or has not started yet, `lf run` starts the next worker. Whether `lf steer LOO-12` also
starts a stopped Task conversation depends on whether you are attending the Task
manually:

- **Unattended Task** (such as a child under an attended parent, or a Task never
  attended with `lf attend`) or **`auto` on:** the steer saves on the Task for
  the next Run step without booting a conversation.

  ```console
  $ lf steer LOO-14 "keep the retry budget at 3"
  Saved 0199a2f6 · the code Graph's next step reads it when LOO-14 runs · Task conversation "LOO-14 retry budget" will read it the next time it runs
  ```

- **Attended manual Task** (`lf attend LOO-12`, `auto` off) with no live Run:
  the steer also reopens its primary conversation.

  ```console
  $ lf steer LOO-12 "keep the retry budget at 3"
  Saved 0199a2f7 · the code Graph's next step reads it when LOO-12 runs · Task conversation "LOO-12 retry budget" is set to reopen
  ```

To wake or start a specific conversation directly on any Task—including an
unattended child or an `auto` Task—address its Session ID (`lf steer <session> "…"`)
or send a message from Desktop **Chat**.

A Task steer sent from a shell outside a Session, Desktop, Mobile, or a
review page reaches every eligible Session on the Task. When a Session runs
`lf steer LOO-12 "…"`, Loopflow skips the sender. It receives no copy, stays
asleep if idle, and doesn't appear in the receipt. Other eligible Sessions
still receive the steer. If no worker has read it, the next worker can.

```console
$ lf steer LOO-12 "keep the retry budget at 3"   # run from the Task conversation while implement is running
Saved 0199a2f9 · running implement step "LOO-12 implement" will read it after a tool call or on its next turn
```

If the sending Session is the only Session on the Task, the receipt names only
the next Flow step (`the code Graph's next step reads it when LOO-12 runs`) or
reports `nothing reads it until LOO-12 runs`. Explicit Session steers
(`lf steer <session> "…"`) still reach the named Session even when sent from
the same Session.

Only an attended manual Task's idle conversation wakes for `lf steer <task>`. While a Run is live, a Task steer
doesn't start a stopped conversation.
Comments from teammates in Linear or Asana
arrive the same way. When the Task runs on another Machine, the steer goes to
that Machine ([Steer and read a Task another Machine runs](dev/machines.md#steer-and-read-a-task-another-machine-runs)).
SSH, Hub sync, Linear comments, and `lf work move` preserve the sender.
Asana strips hidden markers, so a steer arriving only through Asana reaches
every eligible Session on the Task.

`lf steer LOO-12 --json` returns the receipt: `delivery.reached` is `owner`
(the steer is in the store of the Machine running the Task), `shared` (it is
in Linear, Asana, or the hub, waiting for that Machine to sync) or
`here` (only this Machine has it so far); `delivery.runs_on` names the Machine
the Task runs on, or `null`. The CLI prints `delivery.sentence`. On a busy
Task it names the Run and Task conversation and can group other Sessions by
delivery state. Each reader still has its own ID and sentence in
`delivery.sessions`, the Run first. A future step appears only in the summary
until it has a Session.
Read the thread with `lf work show LOO-12 --json`.

`lf work claim LOO-12` takes ownership without starting a Run. `lf run`
claims an unowned Task or continues a Task you already hold. If a teammate
holds the Task, you need to
[take it over explicitly](#take-over-a-teammates-task). To jump into the
conversation directly, run `lf resume LOO-12` ([Sessions](sessions.md)).

### Pause a Task

Pause an open, started Task by its active `run_id` (printed by `lf work show`
or `lf run ls --work LOO-12 --current`) to keep its Workspace, claim, and Run
step for later.

```text
$ lf run pause run_0199a2f1
LOO-12 paused

$ lf work show LOO-12
LOO-12 · Retry budget
Paused in build at implement.
```

The worker and any subprocesses in its OS session stop. Other Tasks keep running.
Codex tool shells can create their own OS sessions, and processes in those
sessions can survive pause. A Flow command already in progress, such as `lf land`,
finishes at its current step. The pause receipt names the finishing Run.
If cleanup was interrupted, repeat `lf run pause <run-id>` to finish it.

An open primary conversation stays open. You can talk to it, send steers, or
attach with `lf resume LOO-12`. If a Run reaches a checkpoint while
paused, its review waits for your next turn in the primary conversation.
The Task keeps its branch, dirty files,
PR, and auto setting (any auto-merge Loopflow armed on GitHub is disarmed
without writing a hold mark). Worker retries stay quiet across Machine restarts.
Paused Tasks appear as **Stopped** (`Stopped · Held` in `lf work ls`, matching
`--state stopped`) and stay out of `lf ready` and **Waiting**.
`lf work ls --json` marks them with `lifecycle: "stopped"` and `held: true`.

Once cleanup settles, `lf run LOO-12` or ▶ continues from the saved
position. At a checkpoint it accepts the saved decision, or applies the
decision and reason you supply. A step that failed before the pause keeps
its history. To turn Auto on before continuing, run
`lf work update LOO-12 --auto on` and then `lf run LOO-12`.
At a landing stop with Auto off (when no checkpoint has been taken since Auto
was turned off), either turn on Auto (`lf work update LOO-12 --auto on`) and
run `lf run LOO-12` to land, or jump back to a checkpoint
(`lf run LOO-12 --from <checkpoint>`) and take it yourself. At the end, use
`lf work complete LOO-12`.

[Unassigning](#unassign-a-task) clears the pause and releases the checkout.
Complete, abandon, and reopen also clear it. A move carries the pause to the
destination, including a pause issued while the source is pushing the
Workspace. A pause issued after the payload was sent can need a retry when the
Workspace arrives.

Use `lf run pause <run-id> --stop` to stop the current Run and allow another to start.

### Unassign a Task

Run `lf work unassign LOO-12` from outside the Task's Session to return it to
the backlog as **Unstarted**. On the Machine holding your claim, Loopflow stops
the Flow, step processes, bound Sessions, Workspace shells, and landing watches.
It turns off Auto and disarms GitHub auto-merge.

Loopflow commits outstanding changes and pushes the branch to `origin` before
removing the local worktree and branch. Any open PR stays open. Working notes
in `.lf/scratch/` go to `refs/lf/pruned-scratch/<branch>` locally and, with
[`scratch.backup`](ops.md#working-notes), to `refs/lf/scratch/<branch>` on origin.

The Task loses its Flow position, pause, and attendance and leaves
`lf machine state`. Read its history with `lf session ls --finished --work LOO-12`
and `lf run ls --work LOO-12`. Linear and Asana clear the assignee. Linear also
moves started issues back to an unstarted state.

**If release fails**, fix the reported blocker and repeat `lf work unassign LOO-12`.
Finish any move or Git operation first. Use a linked worktree on a
non-default branch with an `origin` remote. Unrelated Sessions must leave the
checkout. If a process fails to stop or a commit or push fails, you keep the
claim and checkout. Running the command again also releases a checkout or Run
left behind by an older build.

**To pick it up again**, `lf work claim LOO-12` takes ownership without creating
a checkout. Use `lf worktree create --work LOO-12` or `lf run LOO-12` to fetch
the branch and reattach its open PR. The Flow starts at `start`. Pass
`--name fresh` to branch from the default branch.

Loopflow remembers the open PR's branch locally. Without local PR history it
asks GitHub for the head of an open PR in the same repository when online.
If a custom branch has no PR and differs from the tracker's suggestion,
unassign prints both names. The next checkout uses the suggestion and the
custom branch stays on `origin`.

## See where everything stands

```bash
lf work ls                                     # open Work in this repository
lf work ls --all                               # saved My Work tree across repositories (also works outside Git)
lf work show LOO-12                            # saved brief and live execution here (with active run_id and session_id)
lf work review flow                            # Review pages and landed PRs across the flow subtree
lf machine state --json                        # live, cached, or unreachable execution state across registered Machines
lf usage LOO-12                                # rollup tokens and cost across LOO-12 and its descendants
lf attend LOO-12                               # attend LOO-12 on its Machine (`lf work attend`; routes checkpoints to you; --json returns WorkExecution)
lf unattend LOO-12                             # stop attending LOO-12 (`lf work unattend`; routes checkpoints to an attended parent; shuts down idle unviewed conversation)
lf work diff LOO-12 --files                    # changed paths so far (`--stat` for diffstat)
lf work wait LOO-13                            # block until done or abandoned
```

To filter the Work inventory, enter any part of a title, short name, or
tracker identifier (`60` finds `LOO-60`). Work IDs match only from the start.
Search ignores case and, for IDs, dashes and an optional `task_`, `repo_`,
`proj_`, or `lf-` prefix. For example, `c537` and `lf-c537` match the ID
`c537a0…`, while `37a0` misses it.

```bash
lf work ls c537a0                              # match the start of a Work ID
lf work ls loo-60                              # match part of a tracker identifier
lf work ls --work platform --depth 2           # limit tree depth under platform
lf work ls --work platform --state working     # filter by Run state across descendants of platform
lf work ls --attended                          # Work attended on this Machine
lf work ls --all --work studio --depth 1       # My Work planning tree scoped to studio
lf work ls --closed --work platform --since 7d # closed in the last week
lf work ls --subscribe --json                  # stream a JSON line on every change
```

```text
$ lf work ls --work platform --state stopped
loopflow · open Work
LOO-12 · Stopped · Held · Retry budget
LOO-14 · Failed · code failed at gate. · Sync backoff
```

Inside a Git repository without `--all`, `lf work ls` prints the repository's
open Work under a `<repo>` heading (`--json` returns the inventory array or
closed page). `--state` filters local open Work by `waiting`, `working`,
`stopped`, `idle`, or `unstarted`. With `--closed`, it accepts `done` and
`abandoned`. Open Work owned by another Machine matches no local state filter.

`--state stopped` includes both `Failed` (a failed Run or active CI incident)
and `Stopped` (a hold or interrupted Run). Idle rows omit the label and can
still show details such as `Checked out at …`. Planning labels are
`Unstarted`, `Done`, and `Abandoned`.

For scripts, use `--state` or read `lifecycle` in `--json` for the filter value
(`null` for remote open Work). When `execution` is present, `execution.status_word`
gives the Run label.

With `--all`, or from outside Git, `lf work ls` prints a plain indented
`My Work · saved plan` tree (`--json` returns `WorkList`). Repo-only filters
(`--named`, `--attended`, `--project`, `--state`, `--since`, `--after`) require
a repository checkout.

`lf ready` shows Work with a checkpoint you can answer or
a blocked PR landing on one of its live Workspaces. Attended Work appears too.
Paused Work has `held` status until resumed. Active provider waits appear under
the Machine that reported them. Open the Task's conversation to read the
finished step's result and run the `lf run` command printed by `lf ready`.

`lf work show --json` returns the `work` record, its root-to-leaf `lineage`,
`brief`, inherited `memory` and `settings` (each with a typed `ConfigValue`:
`set`, `cleared`, or `inherited`), saved `comments`, `spend` (a flat
per-Machine list with `usage: TokenUsage`, `synced_at`, and `completeness`),
and local active `execution` (`null` when unstarted here, personal, or owned by
another Machine).

Plain `lf work show` puts the running step's agent before the auto setting,
as in `Running implement on code. · Codex · gpt-6.2-sol · auto: on`. It
distinguishes remote-owned Work (`Runs on <machine> (execution unobserved here;
run lf --machine <machine> work show <ID>)`) from unstarted local Work. For live
execution across all registered Machines, use `lf machine state --json`. Use
`lf run show <run-id> --json` for the frozen Flow's steps, `session_id`,
`exit_code`, and `error`.

Subtree spend (`lf usage <ID>`) rolls up across your Machines (laptop,
hub, and drained rentals) from `usage_hourly_rollups` over the Personal sync
channel, keeping `usage` (`input_tokens` including cache reads and cache writes,
`cached_input_tokens`, `output_tokens`, and `cost_usd`) and completeness
(`complete`, `partial`, or `unavailable`) per Machine. When no turn under a Work
or its descendants recorded a cost, cost stays omitted (`null` in JSON), never
`$0.00`.

Planning reads query this Machine's local store, so they answer instantly and
work offline. `lf machine state` and `lf ready` add live registered
peers (bounded to 3 seconds per unreachable peer).

`--subscribe --json` also works on `lf work show <id>`, `lf memory ls`, `lf session ls`,
and `lf repo tracker` reads. Each line is `{"answers", "unavailable", "body"}`,
where `body` matches `--json`. Write `{"id": 1, "args": {"query": "parser"}}`
to stdin to change parameters or `{"id": 2}` to request a refresh; close stdin
to stop.

Inspect a stopped Run with `lf work show LOO-12` and `lf run show <run-id>`.
Fix the cause, then run `lf run LOO-12` or `lf run <run-id>` to resume the
frozen Flow at the stopped step. The Task keeps its
Workspace, branch, and PR throughout.

### Review pages and landed work

```bash
lf work review flow --limit 20 --json | jq '{open: [.landed[] | select(.open) | .work_id], landed_next}'
lf --machine mini work review flow
lf work review LOO-42 --page .lf/scratch/qa.html --json
lf work review LOO-42 --pr --json
```

```text
$ lf work review flow
Review pages (3)
  Ship review · .lf/scratch/ship-review.html · Record the run · record-run
  Probe findings · .lf/scratch/probe.html · Record the run · probe
  .lf/scratch/notes.html · Record the run · record-run
Open merged (1)
  #44 Pair a second Mac · https://github.com/loopflowstudio/loopflow/pull/44 · 00000000-0000-4000-8000-000000000006
Landed (1)
  #42 Keep run history · https://github.com/loopflowstudio/loopflow/pull/42
    Page · QA checklist · .lf/scratch/qa.html
    Follow-up · Record the run · 00000000-0000-4000-8000-000000000004
```

`lf work review <WORK>` covers the selected Task, Wave or repository and its
descendants. `Open merged (n)` appears above `Landed (n)` only when the page
includes open Work. Use the ID at the end of each open row with
`lf work complete <ID>`. The
[JSON response](../tests/fixtures/dto/contract_work_review.json) combines synced
landings with details from the answering Machine without contacting GitHub.

- `pages` lists HTML in live Workspaces’ `.lf/scratch/` directories,
  newest first. Source files ending in `.page.html` stay out of the list.
  - A bound Workspace’s Work owns its pages. In the example, `probe` is
    unbound. Its pages appear under **Record the run** because a Session in
    `probe` is bound to that Task. A Wave Session works the same way.
    A repository’s primary Session (`lf session resume --repository`) brings
    pages to the selected Repository Work. Without a selection it contributes
    no pages, just like a plain unbound chat.
  - If several listed Sessions share an unbound Workspace, each page appears
    once under the most recently bound or started Session’s Work in the
    reviewed subtree. Pages stay visible while the Workspace is live and
    at least one Session remains listed in the subtree. A parked interactive
    Session can keep pages visible. A headless Session stops doing so when
    it exits.
  - Each row includes `title` from the page’s `<title>` tag, which `lf page build`
    writes from the first `<h1>`. Review reads only the first 4 KiB. If the title
    is missing, incomplete, empty, or equal to the file stem, the value is
    `null`. Plain output leads with the title when present and falls back to
    the path alone when untitled.
- `landed` lists Work with merged PRs, open rows first. Completed, canceled
  and abandoned Work and rows without a planning state have `open: false`.
  Each group sorts by synced `merged_at` or, if missing, completion time,
  newest first. Undated rows come last. Work ID breaks ties in descending
  order. For display, `landed_at` uses the first available time among synced
  merge, local merge, completion and last update. Without local PR data,
  `body` and `merge_commit` are null.
- `landed[].pages` lists retained copies once the Work’s last bound Workspace
  on that Machine closes. Each copy has the same required-nullable `title`.
  Pages from unbound Workspaces can still appear in top-level `pages`.
- `landed_next` gives the Work ID to pass to `--after`, or null at the end.
  `--limit` applies to landings only and defaults to 50, clamped to 1–200.
- `follow_ups` lists follow-ups and reverts filed for the returned landings,
  synced across Machines through the hub (ordered by arrival on the answering
  Machine).

To open a result, use the landed row’s `work_id` on the same Machine. Choose
one of these options and omit the list flags `--limit` and `--after`.

- `--page <PATH>` prints the retained HTML (with verified `#lf-page`
  screenshots already inlined as `data:` URIs for pages built with
  `lf page build`). Use the full path from `landed[].pages[].path`, including
  `.lf/scratch/`. With `--json` you get
  [the page and its metadata](../tests/fixtures/dto/contract_work_review_page.json).
- `--pr` prints the PR title, merge commit and time when known, and the body
  or its status. Merge time comes from the synced PR when known, even without
  local PR history; if the local body is missing or blank, Loopflow consults
  GitHub through cached `gh api` reads for `github.com` PRs. With `--json`,
  [`body.state`](../tests/fixtures/dto/contract_work_review_pr.json) is
  `available` with `text`, `empty`, or `unavailable` with a `reason`.

At merge, Loopflow copies `.lf/scratch/**/*.html` review pages (excluding
`.page.html` sources) from bound checkouts into `$LF_HOME/review/<work_id>/`,
and refreshes them before retirement or pruning removes the checkout. For pages
built with `lf page build`, Loopflow verifies each PNG or JPEG capture listed
in `#lf-page` (regular file under `.lf/scratch/`, matching image header and
SHA-256) and inlines it as a `data:` URI inside the retained HTML so landed
pages stay self-contained without the checkout.

Each retained page must stay within 8 MiB after inlining (about 6 MiB of raw
captures after base64 encoding), inside a 64 MiB total budget per Work. Each
use of a screenshot counts toward both limits. Loopflow processes captures in
stamp order and embeds all uses of a capture only if they fit together. Pages
whose HTML already exceeds the remaining budget are skipped. If an individual
capture is missing, changed since build, invalid, or would exceed the page or
Work budget, Loopflow logs a warning and leaves that capture un-inlined while
still retaining the page and any sibling captures that verify and fit. The
retained page reports unavailable stamped captures inline.
Hand-written `.lf/scratch/*.html` pages have no `#lf-page` stamp, so Loopflow
copies their HTML only and skips separate image files; embed screenshots as
`data:` URIs in hand-written pages to keep them readable after pruning.
