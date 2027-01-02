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

Use `lf steer <ID> -` to read multiline direction or Review page replies from
stdin without advancing a checkpoint. To answer Review page controls and
continue a waiting checkpoint in one command, pass `--reason -` to
[`lf run`](orchestration.md#answer-review-page-controls).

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
Finishing or deleting a Task clears the pause, even through sync. Reopening
a Task with `lf work reopen` also clears it. If local completion or abandonment
fails because Sessions are still stopping, retry once they stop.

A move carries the pause to the destination, including a pause
issued while the source is pushing the Workspace. A pause issued after the
payload was sent can need a retry when the Workspace arrives.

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
After `lf repo --bind`, [earlier Tasks](#earlier-tasks-after-rebinding) appear
under their original repository ID.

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

`lf ready` shows Work with a checkpoint you can answer, a blocked PR landing
on a live Workspace, or a [failed queued completion](#finish).
Attended Work appears too.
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
as in `Running implement on code. · Codex · gpt-6.2-sol · auto: on`. At a
checkpoint it prints the `lf run` command, the Review page path if present,
and reply lines for open controls. It distinguishes remote-owned Work
(`Runs on <machine> (execution unobserved here;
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

- `--page <PATH>` prints the retained HTML. Use the full path from
  `landed[].pages[].path`, including `.lf/scratch/`. For example,
  `lf work review LOO-42 --page .lf/scratch/qa.html > /tmp/qa.html` saves a
  copy you can open in a browser. With `--json` you get
  [the page and its metadata](../tests/fixtures/dto/contract_work_review_page.json).
- `--pr` prints the PR title, merge commit and time when known, and the body
  or its status. Merge time comes from the synced PR when known, even without
  local PR history; if the local body is missing or blank, Loopflow consults
  GitHub through cached `gh api` reads for `github.com` PRs. With `--json`,
  [`body.state`](../tests/fixtures/dto/contract_work_review_pr.json) is
  `available` with `text`, `empty`, or `unavailable` with a `reason`.

At merge, Loopflow copies review pages from bound checkouts into
`$LF_HOME/review/<work_id>/`. It skips `.page.html` sources and pages built
with `lf page build --no-retain`, and refreshes the copies before retirement or
pruning removes the checkout.

Retained copies of pages built with `lf page build` open read-only in
Loopflow Desktop, Loopflow Mobile, and a browser. You can still switch panels,
explore maps, zoom images, follow hash links, and toggle diff notes. Reply
tools and shortcuts disappear, and action buttons stay visible but disabled.

The page shows each control’s latest answer from the browser dock, Desktop
**Chat** or **Steer**, Mobile **Chat**, `lf steer`, or `lf run --reason`
(inline or `--reason -`). Selected buttons stay highlighted and disabled.
Questions show answers as plain text under the label.

A prose comment or a reply pasted into a terminal with **Insert** leaves the
card unanswered. Loopflow ignores retracted replies and skips controls that
share a label on the same page. Replies sent through `lf run --reason` survive
on the owning Machine and across hub or Linear sync; Asana strips hidden
markers, so an Asana-only round trip without hub does not preserve them. Older
pages keep their original scripts and may omit answers or still offer to reply
or rebuild.

Loopflow embeds PNG and JPEG captures as `data:` URIs. Each must be a regular
file under `.lf/scratch/` whose format, dimensions, and SHA-256 match the
`#lf-page` stamp. Loopflow processes captures in stamp order, counting every
use. If a file is missing, fails verification, or cannot fit all its uses,
Loopflow logs a warning and tries the next capture. The page names the skipped
image and explains why, for example `QA screenshot: Its file was gone when this page was kept.`

For hand-written pages, Loopflow copies only the HTML. Embed screenshots as
`data:` URIs to keep them visible after pruning. If a sibling file fails to
load, Desktop and Mobile show **Files beside this page were not kept.**

Loopflow retains up to 64 MiB per Work and 8 MiB per page (about 6 MiB of raw
captures before base64 encoding). It skips pages whose HTML alone exceeds
either limit. When space is tight, Loopflow reserves room for the read-only
marker and capture skip reasons first, then answers, then captures. If the
marker and skip reasons alone won’t fit, Loopflow keeps the original HTML.

Pages built with `--no-retain` stay interactive in the checkout. Loopflow
skips pages stamped `"retain": false` in `#lf-page` before counting bytes.
Rebuilding a page with this flag leaves any earlier retained copy intact.

[History retention](config.md#loopflow-history-retention) expires the page
and its images together based on the page’s original modification time.

[Loopflow Desktop](surfaces.md#loopflow-desktop) and
[Loopflow Mobile](surfaces.md#loopflow-mobile) combine these responses across
live Machines in **Companion → Review** (**⌥⌘5** on Mac).

## Adopt work already in progress

Already have a dirty checkout or an active conversation? Turn it into a Task
without losing anything:

```bash
lf work create --worktree . --title "Finish the prototype"
lf session ls --json                           # find an existing Session ID
lf work create --session SESSION --title "Finish the prototype"
lf session bind SESSION --work LOO-12          # make SESSION this Task's primary conversation
```

Binding and creation change what a conversation belongs to, never where it runs.
The conversation keeps its directory, uncommitted files, provider history, and
live terminal attachment:

```text
$ lf session bind session_0123456789abcdef0123456789abcdef --work LOO-12
Session session_0123456789abcdef0123456789abcdef belongs to LOO-12.
Conversation stays in /src/repo.research; LOO-12's checkout is /src/repo.loo-12.
```

In an unowned worktree like `/src/repo.research`, `lf resume` and
`lf resume -a <agent>` keep finding the bound conversation there. From anywhere
(including a shared `main` or Wave checkout), `lf resume LOO-12` opens it in
that same directory.

- Plain `lf work create` always files new top-level work, even inside an
  existing Task checkout or Session. Pass `--parent <ID>` to file a
  [child Task](#file-follow-ups-from-a-task), or `--worktree` / `--session`
  explicitly to adopt.
- `--worktree` without `--run` adopts the checkout only; adding `--run` also
  starts the Task's conversation and Flow. When choosing a conversation from
  that checkout, creation skips Sessions already assigned to another Task.
- An open Task with no checkout adopts an unowned linked worktree on
  `lf work create --session` or `lf session bind`. Main and Wave checkouts stay
  shared, and done Tasks stay done without adopting a checkout.
- When a Task already has a different checkout, `lf session bind` notes both
  paths and leaves the conversation where it is. Flow workers,
  `lf work diff --files`, PR delivery, and `lf work move` still act on the Task's
  checkout. Closed or headless Sessions cannot become primary, and binding a
  Session to a Work is bind-once: once bound, it cannot be rebound to another
  Work.
- In Loopflow Desktop, use **Bind to Work…** on a local unbound Session from
  **Companion → Brief**. The conversation and its files stay in their
  current directory.

## File follow-ups from a Task

In LOO-12's conversation, say "file the follow-ups", or run it yourself:

```bash
lf work create --title "Retry budget per host" --parent LOO-12  # child of LOO-12
lf work create --title "Unrelated cleanup"                      # top-level work
lf work update LOO-30 --parent LOO-12                           # adopt existing Task
lf work update LOO-30 --parent none                             # clear parent
lf work ls --work LOO-12                                       # LOO-12 and its children
```

The receipt of a child names its parent:

```text
$ lf work create --title "Retry budget per host" --parent LOO-12
Retry budget per host · LOO-14
  parent: LOO-12
```

Passing `--parent <ID>` on `lf work create` (or `lf work update <ID> --parent
<parent|none>`) links a child Task under its parent. Plain `lf work create`
always files top-level work, even inside an existing Task's conversation or
worktree. Each child is an ordinary Task with its own worktree, branch, and pull
request; it lives under its parent Task in the Work tree, inheriting its
parent's settings, memory, and tracker links. A Task keeps its ID, checkout, PR, Flow, Sessions, and memory
when it acquires children. Tasks can nest at any depth within a repository.
Loopflow refuses cycles. A parent says who conducts the
work, a stack says which branch it starts from, and neither sets the other: add
`--stack-on LOO-12` when a child needs LOO-12's unmerged code.

LOO-12's conversation conducts its children. A child with `attended: false`
routes its checkpoints to the nearest attended ancestor with an unfinished
primary Session on the same Machine. That parent Session receives a one-time
notice steer, and the child's own conversation is never started or woken for
checkpoints, Run failures, or completions. Running `lf attend LOO-15`
redirects any waiting checkpoint to you immediately.
A late reply from the parent Session receives `conflict`. The parent is also
told, and woken if idle, when a child's run fails or stops, a child's PR merges,
or a child is completed or abandoned. Steps
passing inside a child's run tell it nothing. A steer goes only to the Task it
names: `lf steer LOO-14 "…"` queues for LOO-14's running or next Run step
without starting LOO-14's conversation or waking LOO-12's.

```text
loopflow: LOO-15 "Log each retry", which this conversation conducts, stopped
after ship-review. lf work show LOO-15
```

The parent hears about a hand merge when Loopflow [observes the merge](#finish),
which can be several minutes after it happens on GitHub.

`lf work ls` lists children under their parent, with an ended parent shown above its open children.

## Finish

```bash
lf --work LOO-12 land                  # merge its PR, repairing CI until it lands
lf work complete LOO-12                # complete a leaf Task, or queue completion until its PR merges
lf work reopen LOO-15                  # reopen a done or abandoned Task, or cancel a queued completion
```

At `end`, a named primary Flow requests Work completion if it includes
`land` or ends at a checkpoint. Other Flows, including `pursue` and
`redesign`, leave the Work open.

A Task that never published a PR can complete directly and keeps its
checkout, including local commits and edits. If another open Task is
[stacked on its branch](ops.md#stack-dependent-tasks), detach that Task
with `lf sync main` in its Workspace, restack it, or finish it first.

Once you request [publication](ops.md#pull-requests), `lf work complete` checks
GitHub if the merge hasn’t been recorded yet. On a leaf Task whose PR is still
open or being published, it queues completion, leaves the Task open, and exits 0.

```text
$ lf work complete LOO-12
LOO-12: Completes when PR #1979 merges
```

`lf work show LOO-12` lists `Completes when PR #1979 merges` under `completion:`
and stays offline. Loopflow Desktop keeps a
[completion label](surfaces.md#changes-show-at-once) on the Task after the
Notice expires. Hover the sidebar title for the full sentence. At Run end,
**Brief → Workflow** shows that sentence once.

Loopflow completes the Task when it sees the merge through `lf land`, `auto`,
`lf publish`, `lf submit`, `lf sync` in a stacked child, or the five-minute
background [PR re-sync](ops.md#keep-open-prs-mergeable) for eligible idle
checkouts. Run `lf work complete LOO-12` to check immediately.

If Loopflow observes that the PR closed without merging or records a
settlement error, the label changes to **Completion failed**. If no hold
applies and the Run has ended or never started, the Task counts as **Waiting**
in `lf ready`, `lf work ls`, Loopflow Desktop, and Loopflow Mobile.

```text
$ lf ready
Laptop
  LOO-12: PR #1979 was closed without merging; publish again or abandon the Task
  LOO-14: Could not complete: tracker offline. Retry: lf work complete LOO-14
```

Starting a Run keeps the **Completion failed** label but clears the wait.
If completion still fails at Run end, the Task returns to **Waiting**.
**Completes on merge** and **Completion queued** leave Work status unchanged.

If the PR is already closed without merging or GitHub is unreachable when
you first request completion, `lf work complete` returns an error and queues
nothing. If you reopen and merge the same PR on GitHub, run
`lf work complete LOO-12` again to record the merge and finish the Task.

Use `lf work reopen LOO-12` to cancel the request and clear both the label
and the Waiting item, or `lf work wait LOO-12` to wait for the Task to end.

A parent with open children stays open after its PR merges
(`Merged · 3 children open`) or it reaches `end` without a published PR
(`Finished · 1 child open`). Its conversation stays available to conduct
the children. Once the last child closes, the unpublished parent reads
`Finished; complete the Task`.

For a parent with open children, `lf work complete` reports any PR or
stack blocker first and queues no completion.

```text
$ lf work complete LOO-12
Error: PR #1979 has not merged; merge it or abandon the Task
```

With those blockers cleared, bare `lf work complete` lists the open
descendant tree and both choices, then exits. The parent and its children
stay open.

```text
$ lf work complete LOO-12
Error: LOO-12 has 3 open children; say what happens to them:
  LOO-14    Retry budget per host  #1980 merged
    LOO-17  Retry metrics          unstarted
  LOO-15    Log each retry         #1981 open, after ship-review
  LOO-16    Document the budget    unstarted
  lf work complete LOO-12 --children rehome    # direct children move up to LOO-10 and stay open
  lf work complete LOO-12 --children abandon   # merged descendants done, the rest abandoned
```

Pass `--children rehome` to move direct open children up to the nearest open
ancestor in the visible tree. When a deleted ancestor ends the chain or no
ancestor is open, the children become top-level Tasks. Each child keeps its
subtree. Closed children stay linked to the completed parent.

```text
$ lf work complete LOO-12 --children rehome
LOO-12 done
  LOO-14 moved up to LOO-10
  LOO-15 moved up to LOO-10
  LOO-16 moved up to LOO-10
```

Pass `--children abandon` to settle every open descendant: descendants whose PR
merged are marked `done`, and the rest (unstarted or unmerged) are `abandoned`
(closing their PRs and deleting their branches):

```text
$ lf work complete LOO-12 --children abandon
LOO-12 done
  LOO-14 done: #1980 merged
    LOO-17 abandoned: no merged PR
  LOO-15 abandoned: #1981 open, after ship-review
  LOO-16 abandoned: no merged PR
```

If a descendant that would be abandoned has a running Flow, headless run,
or active turn, the command leaves the tree open. It names each blocker and
suggests `lf work interrupt <WORK>` or `--children rehome`. Idle Task
conversations waiting at a checkpoint close cleanly and do not block.

Loopflow Desktop and Loopflow Mobile
[ask about open children](surfaces.md#changes-show-at-once) once the parent’s
PR allows completion, and always ask before abandoning Work—including parents
whose PR is still open.

Completing, abandoning, or deleting a Task ends its live primary Run, closes
any waiting stop, and removes its checkpoints from `lf ready`. Each Machine
clears `attended`, any pause, and any queued completion and its error when it
records the change locally or syncs it from the hub or a tracker. A Workspace
or Session can still keep the Task in `lf machine state`.
See [Execution reads and writes](server.md#execution-reads-and-writes).

`lf work reopen` reopens done or abandoned Tasks and cancels queued completion
requests. It turns auto off and restores owned Tasks to `started` and unowned
Tasks to `unstarted`. If the Task ended mid-Flow, reopening restores its
parked Run unless it was released or a newer primary Run exists. The restored
checkpoint has a fresh step ID and the Work's next generation. A late reply
to the old checkpoint cannot advance it. The abandoned attempt's closed PR
stays in the Task's history. `Workspace.pull_request`, `landing`, and `ci_incident`
are scoped to one Workspace. A fresh Workspace never inherits an active PR from
a retired predecessor. If another Workspace holds an active PR for the same
Work, publishing stops and names the blocking PR.
If its Workspace and local branch were deleted, the next `lf run` starts a fresh
Workspace from main. Any surviving Workspace or local branch keeps its work. The
next publish opens a new PR linked to the same issue once no blocking PR remains.

A done Task's conversation is still yours. `lf resume LOO-12` reopens it
after the Workspace is gone, in the repository's main checkout, and it goes on
hearing about any child that is still open.

## Share the plan with your team

Your plan is on every Machine you use. Name one always-on Machine as the hub
and the others stay the same as it, through SSH. If the repository is in
Linear or Asana, the hub is also the one Machine that talks to it, so
coworkers see the same plan there. Until you name one, this Machine is its
own hub (`Hub this Machine.`).

```bash
lf repo tracker                    # how this repository's plan travels, and what's unsent
lf machine hub sync                # ask the local server to exchange the plan with its hub now
lf work claim LOO-12               # claim ownership; previous owner's Sessions are notified
lf work unassign LOO-12            # push branch, remove checkout, clear ownership; history stays intact
```

### Take over a teammate's Task

If a teammate has claimed the Task in Loopflow, `lf run` stops before
creating a checkout, enabling Auto, or allocating a pool or rental Machine.
To take over, claim the Task and retry.

```console
$ lf run LOO-12
Error: LOO-12 is held by Ada on mini; run `lf work claim LOO-12` to take it over
$ lf work claim LOO-12
$ lf run LOO-12
```

The previous owner's Sessions receive a steer. Their live Run continues
and their work stays in their checkout. They can move or unassign their
local claim, but must reclaim the Task before starting or continuing a Run.
If you later run `lf work unassign LOO-12` and the previous owner's claim
is still open, their Machine reclaims the Task on the next sync.

Checkout, `lf session bind`, and `lf work update --auto on` also require
an explicit takeover. You can still read and steer the Task. Work you hold
on another Machine still routes there over SSH. A Linear or Asana assignment
alone doesn't count as a Loopflow claim.

### Through a hub Machine

Name an always-on Machine as your hub over SSH.

```text
laptop$ lf machine add mini        # once, if mini isn't saved yet
laptop$ lf machine hub mini        # this Machine exchanges its plan with mini
```

Task runs, chats, and Flow steps still start where they did before. The hub creates rentals.

On the first exchange, mini prepares a checkout from the repository's
`origin` under its `repo_root` (`~/src` by default) and binds it to the shared
repository ID. Mini uses its own Git credentials. Check `lf repo tracker` on
the laptop if the clone fails or the checkout already has a different ID.
If the checkouts have different IDs, run `lf repo` in the checkout
holding the Tasks and `lf repo --bind <id>` in the empty checkout.
If the same Work IDs appear under different repository IDs, first
[repair the copies offline](#reconcile-diverged-repository-ids).
Independent plans share no Work IDs. Choose which plan to sync before binding.
Rebinding starts hub exchange from the beginning for the new repository.
[Earlier Tasks stay visible in the checkout](#earlier-tasks-after-rebinding).
For a repository without an origin, read the ID with `lf repo` on the
laptop and run `lf repo --bind <id>` in the hub's checkout.

Work, tracker links, follow-up and revert links, key-level settings, last
published pull requests, comments, order, and [memory](#memory) created or
edited on either Machine appear on the other through the hub. The hub exchanges a **Personal channel** first —
carrying your root `My Work` node, optional Org Areas above repositories,
portable `--global` settings, personal/org memory, and hourly usage rollups — and
then each bound repository's channel. Create a named area before filing Work
under it.

```text
laptop$ lf work create --name billing
laptop$ lf work create --parent billing "Meter usage events"
Meter usage events · 3e1c9a
laptop$ lf memory add --work billing "Round line items before summing taxes."
laptop$ lf machine hub sync
nothing unsent
laptop$ lf repo tracker
Hub mini.

mini$ lf work ls --work billing
3e1c9a · Meter usage events
mini$ lf memory ls --work billing
mem_4d8b10e7  local  billing  Round line items before summing taxes.
mini$ lf repo tracker
Hub this Machine.
```

`lf work ls` shows a published PR's number and state, with its URL in JSON.
The hub carries that PR line (including its merge time once merged) and any
follow-up or revert links for Tasks in the shared plan. The PR line stays
visible when new work starts and changes when the Task next publishes.

Use `lf work ls --all` (or plain `lf work ls` outside Git) to inspect the saved
planning tree from `My Work` down. The tree prunes ended subtrees by default
and includes an explicitly requested `--work` root even if it has ended. Use
`--work <selector>` and `--depth <n>` to limit scope and depth (default and
maximum depth are 64).

The plain listing moves repositories the fleet has set aside to a closing
`Set aside (N)` section. Each line gives the repository selector and the
reporting Machines' reasons. Pass that selector to `--work` to see the
repository and its children, even when the checkout is missing.

```text
$ lf work ls --all --depth 2
My Work · saved plan
  studio · Studio
    loopflow · Loopflow
    website · Website

Set aside (1)
  repo_0a62204b9a1846c6b45a747c4e96431b — Temporary checkout at /tmp/probe. (Laptop)

$ lf work ls --all --work repo_0a62204b9a1846c6b45a747c4e96431b
probe · saved plan
  133e99 · Retained child
```

The CLI asks peers in parallel with a three-second deadline per peer.
If a peer is offline, its [last saved reading](server.md#machine-routing) keeps
stale repositories set aside across server restarts. If any Machine has no usable
reading, including after an SSH identity mismatch, the CLI prints the full
tree followed by `Nothing set aside. No reading from <machine> (unreachable: …)`.
The CLI shows one unnamed peer as `another Machine`. It groups several as
`<n> other Machines` when they share a set-aside reason or are all unread.
If the fleet read itself fails, the tree ends with
`Set-aside standing unavailable: <error>`.

#### Work list JSON

Add `--json` or `--subscribe` for the planning tree (`WorkList`) with all
repositories in scope, without waiting on peers. The `work.ls` server RPC
also supports `include_ended` for Desktop and Mobile clients.

```bash
lf work ls --all --work <selector> --depth 1 --json    # one Work and its open direct children
lf work ls --all --json | jq '.works[] | {id, kind, short_name, title}'
lf work ls --all --json | jq '.routes'                 # default route Machine ID per listed Work
```

Each entry carries a planning `kind` (`personal_root`, `repository`, `area`, or
`task`), optional bindings (`repository`, `tracker`, `doc`, `chat`), and `ended`,
`rank`, and `owner`. Use `kind` to distinguish Areas from Tasks. A Task can
have both a short name and a tracker Project link.

`routes` maps Work IDs to the Machines that would handle `lf attend`.
For a Task, the answering Machine uses the Machine holding your claim,
then your `machine.tasks` preference, then itself. A teammate’s claim does
not override your preference. Work outside a repository and repository
roots stay on the answering Machine.

Routes depend on local settings and can differ across Machines. If the
server cannot resolve a route, for example because it cannot read the
config file, the Work stays in `works` without an entry in `routes`.

#### Sync status

`lf work sync-status --json` shows each channel’s pending records, frozen
upload sequence (if any), and last delivery error or refusal. Like the Work
list JSON, it reads this Machine’s store without contacting the hub.

Planning records, portable settings, work memory, and hourly usage rollups travel
through the hub. Each Machine keeps its own Machine-local settings (`hub`,
`repo_root`, `chrome`, `context.paste`, `scratch.backup`, `machine.jobs`,
`logs.*`), pins, checkouts, Sessions, transcripts, prompts, Flows, processes,
and credentials — none of those serialize onto either sync channel. Claims
follow your Git `user.email`. No Git refs are pushed or fetched for the plan.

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
across repositories. `lf machine ls` marks the hub.
`lf machine hub --clear` makes this Machine its own hub again and keeps its
local plan. It reports tracker edits last seen queued on the previous hub.

**Local work continues while the hub is offline.** Local plan reads, saves,
hooks, and agent launches use this Machine's SQLite store. They return without
waiting on the hub and keep working while the hub is stopped. The Machine server
exchanges on local saves, on change notifications from the hub, and when it
reconnects. It also polls about every 15 seconds and backs off up to 60 seconds
on errors.

Run `lf machine hub sync` to ask the local server to exchange with a remote hub now.
The local server waits up to 5 seconds for the hub's first answer, including
time queued behind a background exchange. If the hub stays silent, the command
reports it unavailable. Once the hub answers, multi-page exchanges continue
as long as each request answers within 5 seconds.
A Machine that is its own hub already holds the plan. If using a
remote hub and the local server is stopped, check `lf server status` or run
`lf install server`.

**Hub-ordered edits and first exchange.** The hub is the single sequencer for
shared fields:

- When two Machines edit the same field or memory note offline, both converge
  to the hub's arrival order. If the hub saves an edit and its reply is lost,
  the retry leaves any intervening edits in place.
- When two Machines edit different fields of the same record offline (for
  example, the title on your laptop and the description on the hub), or
  different leaf setting keys on the same Work (for example,
  `skill.implement.agent` on your laptop and `skill.review.agent` on the hub),
  both edits survive. Clearing a setting (`lf config unset`) syncs as a
  tombstone so the removal reaches offline Machines.
- If a repository is reparented under an Org Area, the Personal channel delivers
  the Org Area first; a repository page that arrives before its Org Area retries
  after Personal sync.
- When two people claim the same Task before seeing each other, the first claim
  holds by the writing Machine's claim time. The other's run stops and its work
  stays in its checkout.
- When you name a hub on a Machine that already holds records for a bound
  repository, the first exchange reads the hub first: for any record both hold,
  the hub's copy stands. The joining Machine sends records the hub lacks and
  fills in the last published PR (or its merge time) and follow-up links on
  Tasks where the hub has yet to learn them.
  Areas created separately at the same path use the hub's ID.
  The joining Machine places their children and notes under that ID.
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
You can file a follow-up anywhere in the repository Work tree on the rental. The renting Machine keeps exchanging while your laptop is offline.
Before giving the rental back, it copies Session history and drains unsent
plan records.

- **Unreadable tracker settings.** You rename LOO-412 on your laptop, but
  mini can't read the tracker settings. The new title and any other edits in
  that upload wait on your laptop. Run `lf repo tracker` there to see
  `Hub mini`, the error, and `1 unsent`.

  On mini, check the tracker entry in `.lf/config.local.yaml`, `.lf/config.yaml`
  and `~/.lf/config.yaml` (or `$LF_HOME/config.yaml`). The laptop retries
  automatically. Run `lf machine hub sync` on the laptop to retry now.
  Repositories without a tracker still sync.
- **Unbound repository on the hub:** if the hub has no checkout bound to this
  repository ID, `lf repo tracker` shows the error on the hub line with the
  `lf repo --bind <id>` command to run in the hub's clone, and only that
  repository backs off.
- **Protocol version mismatch.** Plan Sync stops if a Machine and its hub
  speak different plan protocols or if the local build and store disagree.
  Local reads still work. `lf repo tracker` names the side that needs attention.

  ```text
  $ lf repo tracker
  Hub mini.
    this store's plan is at protocol v4; this lf speaks v3; upgrade this Machine
  ```

  [Finish pending uploads before upgrading](#before-upgrading-a-shared-plan).
  Exchange resumes automatically once the versions match.
- **Malformed record.** Plan Sync refuses the whole page and keeps its cursor.
  `lf repo tracker` identifies the record, for example `Work task_… carries a
  field of another kind`. Sync can retry once the peer corrects the record.
  Conflicts such as an unknown parent or a name collision still appear as
  `not taken` for the affected record.

A `tracker: { git: … }` key from earlier versions is read as no tracker.

#### Before upgrading a shared plan

**Pause edits on all Machines.** The hub cannot tell which senders missed
a reply. On plan protocol v1 or v2, an unacknowledged upload stops the
sender's upgrade before its store changes. The error names the repository,
hub and upload sequence. Retrying on the original builds lets the hub
recognize a saved edit, keep newer edits and avoid a duplicate tracker update.

On v2, pending Work settings also block a spoke's upgrade, even after the
hub replies. The old format saves all settings together. An addition or
change can hide a removed key, so finish syncing every edit.

If either side already upgraded with edits outstanding, the upload is
unreadable or you cannot verify the pairing or finish syncing, stop.
Preserve both stores and backups together. Never clear the queue, switch
hubs or open an upgraded store with an older `lf`.

On compatible old builds, check each shared repository on every spoke.

1. Confirm the original repository ID with `lf repo` and the remote hub ID
   with `lf repo tracker --json` (`hub.machine_id`). A Machine showing
   `Hub this Machine.` can report `nothing unsent` without contacting a peer.
2. Run `lf task sync` on v0.16.1 or `lf work sync` on v2 without an issue ID.
   Resolve errors and `not taken` refusals. Repeat until you see
   `nothing unsent` and `lf repo tracker` confirms the expected hub with
   no pending edits, errors or refusals.
3. Let the original hub finish syncing rentals. Verify each rental has
   no unsent edits.
4. Upgrade the hub and spokes together once every sender has finished.
   If the upgrade repairs placeholder Work records, run `lf machine hub sync`
   **after** upgrading to replay the hub's plan.

#### Earlier Tasks after rebinding

`lf repo --bind <id>` selects the repository plan where new work starts and
syncs with the hub. Earlier Tasks stay under their original repository IDs,
grouped after the selected plan in `lf work ls` (including `--closed` pages)
and still shown in `lf open`.

You can still read earlier Work by name or ID. If names overlap, the selected
plan wins. Use the Work ID to choose an earlier match. For example, if
`billing` belongs to an earlier plan, `--explain` shows its original ID and
how to start a Run there.

```text
$ lf run billing --explain
…
Repository: repo_0199a2f1000070008000000000000001 (earlier_id)
…
Impediment: billing belongs to earlier ID repo_0199a2f1000070008000000000000001. Run `lf repo --bind repo_0199a2f1000070008000000000000001` to work on it here.
```

Bind that plan before editing Work, adding children or memory, syncing
tracker links, or starting a Run, Workspace, or Session. Binding also switches
hub sync. You can resume an existing conversation, steer or pause a live Run,
and let it finish without rebinding.

`lf work complete`, `lf work reopen`, and `lf work abandon` work on earlier
Tasks without rebinding. This includes `--children abandon` and the same
actions in Desktop and Mobile. If this Machine uses a hub, these changes,
steers, and Run updates wait locally under the earlier plan. They stay out
of the selected plan's unsent count.

To share the change with other Machines and any tracker the hub carries,
bind the earlier plan and sync with the same hub.

```sh
lf work complete LOO-12
lf repo --bind repo_0199a2f1000070008000000000000001
lf machine hub sync
```

The sync keeps your queued changes and pulls unrelated edits from the hub.
Switching hubs (`lf machine hub <other>`) or clearing the hub
(`lf machine hub --clear`) discards queued changes across plans. When you
first join a hub, its copy wins for shared Tasks.

In `lf work ls --all`, Desktop, and Mobile, an earlier repository stays visible
while it has active or attended Work. Once idle, it moves to `Set aside` or
**All records**.

#### Reconcile diverged repository IDs

Use `lf repo reconcile` when two Machines hold the same plan under different
IDs. Run `lf repo` in each checkout. In this example the hub (mini) selected
a second ID (`--from`) and the spoke (laptop) still selects the canonical
ID (`--to`). The hub must know both IDs at the same checkout. At least one
non-root Work ID from the source must appear under the target on the spoke.
No source Work ID may appear under another repository or Personal there.
A matching path or remote alone cannot establish identity. When both Machines
already select the target, inspect the historical IDs on the copies as well.
An idle channel can skip Work under an unselected ID. Check each proposed
mapping against shared Work, parent roots, tracker IDs and authored content.
Decide on each mapping separately.

**Make private copies.** Stop writers on both Machines and keep them stopped
through replacement. Use the current schema and plan protocol on both copies.
The command refuses the current Machine's store and runs without the Machine
server, SSH or trackers. Substitute your store paths if you set `LF_HOME`.

```console
mini$ repair=$(mktemp -d)
mini$ sqlite3 ~/.lf/loopflow.db ".backup '$repair/mini.db'"
laptop$ repair=$(mktemp -d)
laptop$ sqlite3 ~/.lf/loopflow.db ".backup '$repair/laptop.db'"
```

**Inventory both copies.** Transfer only closed SQLite backups, for example on
encrypted removable storage. Put both in one private offline directory
(`$repair`). Keep the originals separate. To find unselected IDs with Work,
run this query on each copy, substituting the filename.

```sh
sqlite3 -readonly "$repair/mini.db" '
  SELECT r.id, r.selected, count(*) FROM repository_plans r
  JOIN tasks t ON t.sync_channel=r.id AND t.id<>r.id
  GROUP BY r.id, r.selected'
```

Compare **all** shared Work and links on the target, including idle siblings.
An unrelated title edit can later pull a full record and erase history.
Open the hub copy read-only in SQLite and attach the spoke copy as `spoke`.
Bind `:source` and `:target` to the verified hub IDs and `:spoke_alias` to
the spoke’s historical ID if it has one. An unbound alias matches nothing.
Compare each listed record and its pending edits privately on both copies
before choosing what to keep.

```sql
SELECT h.id,
       h.planning_state IS NOT s.planning_state AS status_diff,
       h.abandoned_at IS NOT s.abandoned_at AS abandonment_diff,
       unixepoch(h.planning_completed_at) IS NOT unixepoch(s.planning_completed_at) AS completion_diff,
       h.abandon_reason IS NOT s.abandon_reason AS reason_diff
FROM tasks h JOIN spoke.tasks s USING(id)
WHERE h.sync_channel IN (:source,:target) AND s.sync_channel IN (:target,:spoke_alias)
  AND (status_diff OR abandonment_diff OR completion_diff OR reason_diff);
SELECT h.id FROM work_links h JOIN spoke.work_links s USING(id)
WHERE h.repo_id IN (:source,:target) AND s.repo_id IN (:target,:spoke_alias)
  AND h.external_url IS NOT s.external_url;
```

**Repair the hub.** Preview the move using your verified IDs.

```sh
source_id=repo_019a4f2c110070008000000000000002
target_id=repo_0199a2f1000070008000000000000001
lf repo reconcile --from "$source_id" --to "$target_id" \
  --db "$repair/mini.db" --peer-db "$repair/laptop.db" --dry-run
```

If both copies record the same completion but the spoke also records an
abandonment, sync can carry only one end time. To keep both timestamps and
the spoke reason, add `--preserve-spoke-abandonment <full-work-id>` to the
hub preview and apply commands for each reviewed target record. Both copies
must mark it completed with identical completion text. This choice requires
an empty hub abandonment, no conflicting reason, no pending spoke edit on
that Work and no frozen upload on the channel. A pending retirement, open
marker or active primary Run on the hub blocks the change. Check the count.
If a choice is unclear, keep both snapshots and stop.

Check the shared and local-only counts. Resolve any conflicts before continuing.
The move stops if a spoke still selects the source, the source has receipts
or a pending upload, or its root holds authored state. Active sibling names,
external link keys and live Workspaces must also be free of conflicts.

Repeat without `--dry-run` to apply. Each repair saves a verified backup before
writing, then commits in one exclusive transaction or rolls back. The default
backup appends `.pre-reconcile` to the resolved filename. Use `--backup` to
choose another unused path. Existing files and SQLite sidecars are protected.

The move keeps Work IDs, history, checkout and tracker bindings, and canonical
receipts. It republishes moved records and verifies the empty source locator,
foreign keys and restored triggers. Repeating the move checks the locator
without needing a peer or writing another backup.

**Check the spoke before the first exchange.** Migration may have filed
children under the hub root while their Wave had the other ID. The first pull
can overwrite correct spoke parents even if sync later reports zero unsent.
Keep the ID direction and switch `--db` to the spoke. Supply the repaired
hub and its backup, substituting your `--backup` path if you chose one.

```sh
lf repo reconcile --from "$source_id" --to "$target_id" \
  --db "$repair/laptop.db" --peer-db "$repair/mini.db" \
  --reoffer-spoke-fields "$repair/mini.db.pre-reconcile" --dry-run
```

Check the counts for parents, ends, reasons, statuses and link URLs.
Repeat without `--dry-run` **only if the spoke should supply all these
missing fields**. An absent value could be an intentional clear. Both hub
files stay read-only. A repeat queues zero.

- A root child follows the root ID change. A corrected parent must match
  the original hub Project's Wave.
- A link URL requires the same link ID, owner and provider binding, with
  no URL on either hub copy.
- If the hub has planned Work without an end and the spoke records a
  cancellation with an abandonment time, add
  `--confirm-spoke-cancellation <full-work-id>` for each reviewed Work to
  both commands. This also applies to idle siblings.
- Conflicting ends, reasons, statuses or URLs stop recovery. If you missed
  a dual timestamp, restart from the original copies and review the hub
  choice. Never proceed to exchange after a failed check.

Recovery preserves frozen uploads, receipts and cursors. Check the frozen
page as well as newer pending edits before deciding. A queued clear can
reopen Work and cancel a pending checkout retirement even when the next
edit closes it again. Review affected Runs and Workspaces before proceeding.
Never replay a backup over a later clear.

**Additional aliases.** Finish each hub move and its spoke check using the
backup made immediately before that move. For example, use
`--backup "$repair/mini-2.db"` on the second hub move, then
`--reoffer-spoke-fields "$repair/mini-2.db" --backup "$repair/laptop-2.db"`
on the spoke. Keep all copies offline until every mapping has been checked.

If the spoke also has an alias and already selects the target, verify the
**whole records** before uploading. A spoke move queues every field, including
any ends absent on the hub. It stops on a state mismatch or if the upload
would erase or replace a hub end, reason or link URL. Resolve or queue any
remaining target differences first. Use the spoke's historical ID and the
same target. Preview, then repeat without `--dry-run` after review.

```sh
lf repo reconcile --from "$spoke_alias" --to "$target_id" \
  --db "$repair/laptop.db" --peer-db "$repair/mini.db" \
  --backup "$repair/laptop-alias.db" --dry-run
```

Compare both copies with the original snapshots. Account for every Work ID,
parent, status, completion, abandonment, reason, link URL and pending edit.
Check for non-root Work still under unselected IDs. Review disagreements
outside the mappings separately. On a **separate disposable pair**, repeat
the inventory after sync, then edit an idle sibling’s title on the hub and
sync again. Verify delivery and retained history on both sides. A zero
backlog alone cannot establish agreement. Discard that test pair.

**Replace or roll back the pair.** If either Machine has written or exchanged
since the snapshots, start again with fresh copies. Make a fresh SQLite
`.backup` of each repaired file and return it offline to its Machine. With
both servers stopped, move each original store and its `-wal` and `-shm`
files together into a private rollback directory.
Use SQLite `.backup` on each repaired copy to create a fresh `loopflow.db` in
its original location. Verify both replacements before restarting. To undo
before resuming writes, restore both originals with their sidecars or restore
the first verified backup of each Machine to an empty destination. Later
backups may already contain earlier repairs.

After restarting, run `lf repo --bind <target>` in the repaired checkout to
refresh its Git locator and `lf machine hub sync` on each spoke. A lost reply
can replay a refusal once. The next exchange retries the pending edit.

### Linear or Asana (two-way sync)

Coworkers can keep working in Linear or Asana without installing `lf`.
On the repository's plan hub, sign in and connect one team.

```bash
# Linear Team key or ID
lf machine auth login linear
lf repo tracker connect linear LOO

# Or an Asana team URL or numeric GID
lf machine auth login asana
lf repo tracker connect asana https://app.asana.com/0/team/1200123/overview
```

Merge the printed `repo.tracker.<provider>.team` block into `.lf/config.yaml`
and commit it to start sync. `lf` leaves the file untouched. Existing
`tracker.<provider>.team` and `planning: {provider: …, team: …}` entries
still work. To switch teams or trackers, change the binding in Git.

Run `lf repo tracker connect` without arguments to check the configured team.
Add `--json` for the team ID, name, and YAML snippet.

**Linear** claims the Team for your Git `origin` by writing
`<!-- loopflow-repository: owner/repo -->` in its description. Repeating
the claim is a no-op. If another repository owns the Team, `lf` names it.
To transfer ownership after renaming `origin`, update the marker in Linear.

A mistyped key or ID fails. To create a Team, run
`lf repo tracker connect linear --create "App" --key APP`. This requires
an unbound repository and an unused name and key.

**Asana** checks the team with one read. A team URL and its GID identify
the same team. Create the team in Asana first. No marker or Git `origin`
is required. On first sync, `lf` finds or creates the team project named
after the repository.

| A coworker in Linear or Asana… | Loopflow… |
|---|---|
| Creates an issue | Adds it to `lf work ls` |
| Edits the title or description | Updates the Task and notifies running agents |
| Leaves a comment | Delivers it to the Task's agents as a steer |
| Completes, cancels, or reopens it | Updates the Task to match |
| Makes it a sub-issue of another (Linear) | Lists it as that Task's child |
| Clears or changes the assignee on an open Linear Task you hold | Restores your assignment on sync if Loopflow knows your Linear identity |

| You in Loopflow… | Coworkers see… |
|---|---|
| Create, edit, steer, complete, reorder, or delete | The same change |
| File a follow-up from a Task | A sub-issue of that Task's issue (Linear) or a subtask (Asana) |
| Claim an open Linear Task (`lf work claim`, `lf run`) | Issue assigned to you in Linear (for claims made on, or moved from, the hub) |
| Start work on the Task | Issue moves to In Progress |
| Unassign the Task (`lf work unassign`) | Assignee clears; issue moves to unstarted (Linear) while keeping its branch and PR |
| Open, land, or abandon its PR | One linked PR on the issue, updated as its state changes |

To let someone else assign the issue in Linear, first [release your claim](#unassign-a-task)
with `lf work unassign LOO-12`. This stops the Run and removes the local
checkout. Loopflow also stops restoring your Linear assignment when someone
takes over or the Task is completed, abandoned, or deleted.

The hub learns your Linear identity when it connects to Linear. A claim moved
from the hub to a spoke keeps that identity. The spoke queues the correction
when it receives the change and uploads it on the next `lf machine hub sync`
or background exchange. A claim made directly on a spoke with only a local
identity leaves the Linear assignee alone.

Link a [tracker Project](#tracker-links) to place descendant Work there. A
Work's own issue belongs to the closest Project linked on a strict ancestor,
never to a Project linked on the Work itself. A remote parent issue takes
precedence over Project membership when both are present. Child Work linked
to the same tracker as its parent can appear as a Linear sub-issue or an
Asana subtask.

### Offline tracker queue

Short planning commands (`create` without `--run`, `update`, `claim`,
`unassign`, `complete`, `abandon`, `reopen`, `link`, `steer`) write to SQLite
first. When this Machine handles the tracker, the command makes one exchange
attempt from the CLI process with a 5-second total budget across the whole
command, including filing a Task in a new Wave, looking up an assignee on
`claim`, or settling `--children`. If the saved item is still unconfirmed when
the 5 seconds expire — or when filing a new Task from a spoke before the hub
assigns a tracker ID — the command still exits 0 and prints one pending line:

```text
$ lf work create --parent billing "Meter usage events"
Saved locally; pending Linear sync. Retry with `lf work link sync 3e1c9a`.
3e1c9a · Meter usage events
  parent: billing
```

Project and unscoped saves print ``Saved locally; planning synchronization
pending. See `lf repo tracker`.`` instead. If the saved item confirms within
5 seconds, nothing prints even when older backlog remains queued.

On a hub with a tracker, `lf work create --run` asks the local Machine server
to sync the claim within 5 seconds. If the server is unavailable, the CLI logs
a warning and the save stays queued until the server resumes. Explicit syncs
(`lf work link sync`) and background polling allow 15 seconds per request.

When the hub accepts a new title for LOO-412, it saves the title and queues
the Linear update together. Your laptop can show `nothing unsent` while
Linear is still offline. Check the tracker queue in `lf repo tracker` to see
which edits still need confirmation. The hub sends them in short batches.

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
- **Waiting to confirm a field edit.** If the reply is lost, the hub checks
  the tracker at most once every 10 minutes. If the sent value is there, the edit
  is confirmed. If the tracker still holds the value the edit was based on,
  the hub retries. Run `lf work link sync LOO-398` to check now. Advancing an
  action — a new attempt, a successful lost-reply check, a rebase onto newer
  tracker state, or confirmation — clears its prior error.

  To confirm a Linear edit after a lost reply, the hub needs the
  [Linear Team ID](#linear-or-asana-two-way-sync) in the repository's
  `.lf/config.yaml`. A personal setting alone can't establish which Team
  owns the repository.
- **Comments.** Posting “retry” twice queues two comments. Linear uses the ID
  Loopflow sends for each one. Asana returns a story ID in its reply. If that
  reply is lost, the comment stays pending even after a manual sync. Check
  the Asana thread before posting again.

  Without a story ID, Loopflow can't tell an identical comment on that Task
  from an echo of yours. It won't resend, confirm by text, or forward the
  matching comment as a steer. This also affects older comments confirmed
  without a story ID.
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
  $ lf repo tracker --requests --since 1h
  COMMAND                   OPERATION                         SENT      HELD  COMPLEXITY
  lf                        LinkAttachment                       2         3          4
  lf work create            DeliverTaskCreation                  1         0         30
  ```

## Named areas

All Work sits in one recursive tree rooted at `My Work` (your Personal Root),
above optional Org Areas and your repositories. Any Work — including `My Work`,
an Org Area, a repository, or a Task — can have a name, a brief, children,
settings, and memory. Run `lf worktree create --work <address>` or `lf run <address>`
on a named area inside a repository to give it a Workspace or Flow under the
same ID.

```bash
lf work create --name billing --description "Replace legacy billing with metered usage."
lf config set --work billing agent claude:opus
lf memory add --work billing "Round line items to minor units before summing taxes."
lf work create --parent billing "Meter usage events"
lf resume billing                            # open the area's ongoing conversation
lf --work billing wave-operate               # review work in the billing subtree
```

Loopflow imports existing `.lf/wave/<path>/GOAL.md` briefs,
`config.yaml` settings, and Linear initiative links. It still reads legacy
files during the upgrade window. The files and fallback are scheduled for
removal together after this release. Save edits with `lf work update` and
`lf config set --work`.

### Paths and inheritance

Give Work with no tracker issue link a flat name such as `sync` to make it an
area (Work linked as a Linear issue or Asana task stays a Task even when named).
Open siblings have unique names, ignoring ASCII case. A bare name looks for a
direct child of the current Work first, then checks each ancestor up to the
repository root.
From the repository, `sync` selects a top-level `sync` before a nested one. If no
scope has a matching child, a bare name can select a unique match anywhere in
the repository. A path like `platform/sync` starts at the repository. If the
path is missing there, the current checkout's Work and its parents are also
searched.

A printed path includes every parent. For example, `platform/sync/c537a0/deep`
passes through the unnamed Work `c537a0`. Each segment accepts a child name or
an ID prefix, with open names taking precedence over prefixes. A full ID
selects that child directly. Printed paths use full IDs for ended names and
when a shorter segment would be ambiguous. You can also select any Work by its
ID or tracker identifier. Ambiguous name errors offer paths you can use to
select a match.

```bash
lf work create --name platform
lf --work platform config set agent codex
lf memory add --work platform "Sync transport stays independent of SSH."
lf work create --name sync --parent platform
lf --work platform/sync config explain agent --json
lf memory ls --work platform/sync
lf work create "Unify Work tree" --parent platform/sync
lf work ls --work platform
```

Settings and memory inherit through every parent up through the repository, any
Org Area, and `My Work`. Set an
area's brief with `lf work update platform --description -` for piped Markdown
or `lf work update platform --edit` to use your Git editor. The update keeps
the Work's ID and children.

Place a local checkout for Work with `lf worktree create --work <address>`. Give existing
Work a name with `lf work update <address> --name work-tree`. Clear it with
`--name none` to free the name for a sibling. Paths through that Work then use
its ID segment. Both edits keep the Workspace, Flow, PR, and tracker links on
the same Work. Use `lf work show <address>` for the brief and local execution,
and `lf work link ls <address>` for effective links. Each link's `work_id` names
the Work that owns it. In `lf work show --json`, `work.parent_id` identifies
the direct parent.

Outside a checkout, `lf work show` also reads the title and brief of an Org
Area such as `studio`, or looks up repository Work by its exact ID or a
unique tracker identifier or prefix.

`lf work ls --json` marks named backlog Work with `section: "area"`.
Checked-out Work stays in Working. The list shows children under their parent,
including open children of ended Work. Combine `--named`, `--attended`, `--state`, and
`--work` to narrow the list. Use `--closed` to page ended Work.

Use `lf work ls --named` for areas, and `lf work link ls platform/sync` to see
the nearest tracker link of each kind (printing `No links on <work>.` in text
mode and `[]` in `--json` when unlinked). When a matching named area sits
under an unnamed or ended parent, `lf work ls --named` prints that parent as
`<label> · <title>` (with ` (ended)` when ended) for tree context while
`--json` returns only matching rows:

```text
$ lf work ls --named
loopflow · open Work
LOO-40 · Q4 cleanup (ended)
  platform/sync · Unstarted · Sync delivery
```

Attending Work pins it on this Machine
and routes its checkpoints to you: use `lf attend platform/sync`,
`lf work ls --attended`, and `lf unattend platform/sync`.

### Tracker links

A Project is an external Linear or Asana object linked to any Work — a named
area or a Task that already carries a tracker issue. Create a Project with
`lf work create --name platform --project` or link one afterward:

```bash
lf work link add platform linear:project
lf work link add platform/sync linear:project "Sync delivery"
lf work link add platform/sync asana:project 1200000000000099
lf work link add LOO-12 linear:project "Retry rollout"
lf work link ls LOO-12
lf work link sync LOO-12
lf work link rm platform/sync linear:project
```

```text
$ lf work link ls LOO-12
linear:issue https://linear.app/acme/issue/LOO-12
linear:project https://linear.app/acme/project/retry-rollout-…
```

Run link changes on the repository's plan hub using its configured tracker.
Omit the Project selector to create a new Project. If a create loses its reply,
repeat `lf work link add` for the same Work.

Linking a Project to LOO-12 keeps its issue link and moves its descendants
into the Project. Each issue inherits the closest Project linked above it.
If a child links its own Project, its issue stays in the outer Project and
its descendants use the child's Project. With no Project above it, a new issue
goes to the Linear Team or the Asana repository team project.

Delta sync keeps Work under its current parent while the remote Project
matches the inherited one. To move Work, run
`lf work update <item> --parent <destination>`. Descendants whose inherited
Project changes move too. The Work keeps its checkout, Sessions, Flow, and PR.

Linear syncs Project renames, title, description, status, and child board order.
Clearing the Work's short name leaves the Project name intact. Asana copies
Project details at creation and continues to sync membership.

`lf work link sync <WORK>` syncs both links and scans the linked Linear Project.
On a hub with a tracker, the local Machine server runs the exchange. If sync
reports `Loopflow server unavailable`, check `lf server status` or run
`lf install server` to bring it up. Repositories without a tracker resolve
locally even when the server is stopped.

On a fresh Machine, sync tells you how to sign in to the configured tracker.
Without a tracker, it reports that the Task was not found. Neither case creates
`~/.lf/loopflow.db` or requires a running server.

Once you sign in to Linear, sync can fetch an issue before you save any Work
locally. If no Work links its Project, sync shows the `lf work link add`
command to run first. Asana Tasks must already be saved on this Machine.

`lf work link rm <WORK> <provider>:project` removes the link and retires queued
Project edits. The remote Project and its issues stay intact.

### End Work

```text
$ lf abandon LOO-18
LOO-18: canceled
```

`lf abandon <WORK>` (also `lf work abandon <WORK>`) cancels Work and closes
any open PRs. Even without a PR, it removes the checkout, local and remote
branches, local `refs/lf/pruned-scratch/<branch>`, and
`refs/lf/scratch/<branch>` locally and on `origin`. Successful
cleanup retires the Workspace immediately. Unstarted Work with no checkout,
branch, or PR skips Git and GitHub and prints the same `<label>: canceled` line.

**Save commits you want to keep on another branch first.** A clean checkout
can be removed even if its commits were never pushed.

`lf abandon` runs on the Machine holding your claim. It checks for stopping
Sessions and live work on descendants before canceling the Work and starting
cleanup. Abandon runs locally for unclaimed Work, Areas, Work returned from
a rental, and Work claimed by a teammate, even if `machine.tasks` names a
remote hub. A teammate’s Machine learns of the cancellation on sync.

If the holding Machine is unreachable, neither Machine writes anything.

```text
$ lf abandon LOO-20
Error: machine "mini": unreachable: run ssh -o ControlPath=none -- 'mini' to check the address, network and SSH service…
```

Bring the Machine online and retry. If a personal Machine is gone for good,
run `lf machine rm <machine>` and retry. Removal doesn’t release a claim your
hub recorded, so where to run those two commands depends on the hub:

- **This Mac is the hub, or you use none:** run them here.
- **Another Machine is the hub:** run them on the hub.
- **The dead Machine was the hub:** run `lf machine hub --clear` here first.

Cancellation still takes effect if cleanup is blocked. The CLI explains why
it kept the checkout.

```text
$ lf abandon LOO-19
LOO-19 is canceled. Checkout has uncommitted changes. Discard them: lf work abandon 9c4e12 --force
```

Save the changes or run the printed command to discard them. `--force`
only bypasses the dirty checkout check. Running Sessions and held terminals
still keep the checkout. If only a branch or PR remains, the CLI prints a
generic warning and writes the cause to stderr.

Use `lf machine state` to [check pending cleanup](workspaces.md#failure-and-worktree-cleanup),
including checkouts of descendants canceled with `--children abandon`.

```bash
lf abandon platform/sync --children rehome --reason "Fold into platform"
lf abandon platform/sync --children abandon --reason "Superseded"
lf work complete platform/sync --children rehome
```

Bare `lf abandon` on Work with open children refuses without writing and lists
the open descendants, just like `lf work complete`. Pass `--children rehome`
to move direct open children up to the nearest open ancestor (closed children
keep their place in history), or `--children abandon` to settle every open
descendant (merged descendants mark `done`, the rest abandon). Abandoning the
repository root is always refused.

In [Loopflow Desktop](surfaces.md#changes-show-at-once), right-click a row in
the sidebar or the **All Work** / **All repositories** table and choose
**Abandon Work…**. On the Work page, press **⌘K** and search for `abandon`.
For a batch, mark sidebar rows with **⌘-click**, **⇧-click**, or `Space` and
click **Abandon…** in the triage bar.
In Loopflow Mobile, choose **Abandon Work…** in `···`. Both apps always ask
for confirmation and offer the same choices for open children.

If cleanup is blocked for one selected Work, both apps show the CLI warning
in a Notice. In Desktop, click **Show** to inspect a retained checkout or
open Machine health after the Notice fades.

## Memory

Record decisions, constraints, and dead ends on any Work with `lf memory`.

```bash
lf memory add --work billing "Round line items to minor units before summing taxes."
lf memory add --work LOO-14 "Stripe webhook retries use the same idempotency key for 24h."
lf memory ls --work LOO-14
```

```text
$ lf memory ls --work LOO-14
mem_9a1c4f02  local  LOO-14  Stripe webhook retries use the same idempotency key for 24h.
mem_4d8b10e7  inherited  billing  Round line items to minor units before summing taxes.
mem_2f0e6b11  inherited  repository  Run payment fixtures against the local mock port.
```

Show, edit, promote, or retire a note by its full `mem_…` ID or a unique prefix:

```bash
lf memory show mem_4d8b                     # full text, owner, source, and timestamps
lf memory search "idempotency"             # search notes across the repository
lf memory edit mem_4d8b "Round each line item before summing taxes."
lf memory promote mem_9a1c                  # move one level up, keeping ID and source
lf memory promote mem_9a1c --repository     # jump straight to an ancestor scope
lf memory retire mem_9a1c                   # stop including in default reads and launches
lf memory ls --work billing --local       # only entries owned directly by billing
lf memory ls --work billing --retired     # include retired entries
```

`lf memory add` and `lf memory edit` also read from `--file <path>` or piped
stdin (with no text and an open terminal stdin, they exit with a usage error
instead of waiting). A note is its text; its first line reads as the heading.
Editing and promotion require active entries.
`lf memory show` also reads retired entries.
Edits, promotions, and retirements look up IDs in the current repository first,
then in Personal Work. They never look up a note in another repository.

### Scopes and inheritance

Select a note's scope with `--work <selector>` or `--repository`. Without a flag, `lf memory` uses the current checkout, Session owner, or repository.

With no scope selected, `lf memory ls` shows active notes across the
repository. `--local` in that context shows only
repository notes.

Memory reads walk from the selected Work through each parent to the repository.
For selected Work, `lf memory ls` shows local and inherited active entries, one line each,
labelled with its owning Work (`--local` shows only the selected node). A
multi-line note ends in `…`; `lf memory show <id>` prints the whole note. At startup and
after compaction, agents receive the same active notes ordered root to leaf
(`repository → Areas → Work`). When the
notes outgrow the hook's 10,000-byte limit, the hook points to the context
manifest, which holds the full text and source for each entry
([Context budgets and assembly](config.md#context-budgets-and-assembly)).

With a scope flag, search reads the same local and inherited entries as
`lf memory ls`. Use `--retired` to include retired matches.

Completing a Task leaves its memory on that Task until you promote what lasts.
`lf memory promote <id>` moves an entry one step up the chain (or directly to an
ancestor with `--work` or `--repository`), keeping its
`mem_…` ID and original source. Promoting at repository scope or to a
non-ancestor returns an error.

Open **Memory** from a Repository, Wave, or Task in Loopflow Desktop to curate
the same notes. Use `lf memory ls --subscribe --json` to watch that list from
a terminal or another client. The JSON reading identifies `selected` and each
entry's `owner` as a Work ID string (a UUID or an existing `"repo_…"` or
`"task_…"` ID),
and includes the repository's delivery status in `hub`, with its Machine ID
in `machine_id`. An unregistered repository returns an empty list with
`selected: null` and `hub: null`. [Loopflow Desktop](surfaces.md#loopflow-desktop)

### How memory travels

Entries live in `~/.lf/loopflow.db`, so an entry added in one worktree appears
immediately in other worktrees on the same Machine with no commit and no
network.

Across Machines, memory travels through your configured
[hub](#through-a-hub-machine)—on **both** trackerless and
Linear/Asana-connected repositories—without touching Git refs, `main`, your
working tree, or your tracker. A Machine that is its own hub keeps its memory
locally and serves it to Machines that select it as their hub. Renaming Work keeps its memory attached.

- **Immediate local saves, background sync:** `lf memory` commands save to and
  read from the local store directly without waiting on the hub. Your Machine
  server exchanges changes in the background when either side saves them.
  Run `lf machine hub sync` to exchange now.
- **Concurrent edits:** two Machines adding entries at the same time create
  distinct rows with no conflict. Concurrent edits to the same note converge
  to the hub's arrival order—never wall clocks—and keep the note's text
  together as one revision. An edit arriving after a retirement still leaves
  the entry retired.
- **Offline writes:** adding, editing, promoting, or retiring offline saves
  locally and waits in SQLite until the hub answers again. Check
  `lf repo tracker` for unsent entries and errors.
- **Entries arriving before their Work:** if another Machine writes memory for
  Work your local store does not have yet, the entry stays stored and
  surfaces under that Work once it arrives.
- **Where entries go:** memory travels through your configured hub and enters
  descendant agents' prompts. Earlier text can remain on the hub and peer
  Machines; retiring an entry stops future inclusion without erasing history.
  Never write secrets into memory.

## Reference

**Work identifiers.** Select Work by name, path, tracker identifier, full ID, or
a unique hex prefix of at least four digits.

**Parent.** Pass `--parent <selector>` to `lf work create` or
`lf work update`. Plain creation files under the repository root.
`lf work update <selector> --parent none` moves Work to the root.
Create and status JSON carry the direct tree parent in `task.parent_id`
and its row in `parent`. A repository's parent is its Org Area or `My Work`.
Named Work carries its flat segment in `task.short_name`. Status also includes
`children`, tracker `links`, and recorded `spend_usd`.

**Flow selection.** A Task keeps the Flow it took up. Before its first Run:
the one named on `lf run LOO-12 FLOW`, then its parent area's default, then
repository config (`.lf/config.yaml`), then builtin `code`. `lf run LOO-12 --from
demo` runs the `demo` Skill again. Starting from a named checkpoint
puts the Task at that marker. See [Orchestration](orchestration.md#where-a-person-takes-part).

**Membership and lifecycle.** A [follow-up](#file-follow-ups-from-a-task) lives
under its parent Task, inheriting its parent's settings, memory, and
tracker links. A parent's children move with it. Use `lf work update LOO-14 --parent billing` to place Work under `billing` or `--parent none` to place it under the repository. Use `lf work move LOO-14 --to mini` (`--machine` is an alias) to transfer its Workspace and execution to another Machine, or `lf work unassign LOO-14` to release ownership and its local checkout ([Unassign a Task](#unassign-a-task)). A Task keeps one Workspace and one current PR at a time, with PRs over time:
once a PR merges on a Task that stays open (conducting children, or after
`lf work reopen`), `lf run <ID> --from <step>` (or `lf submit`) starts
the next pass and opens the next PR linked to the same issue.

[`lf work complete`](#finish) can queue completion for a leaf or ask how to
handle open children. Plain output prints `<label>: <sentence>` while queued.
Its `--json` result always includes `pending` and `children`.
While queued, `pending` holds the wait sentence alone (such as
`"Completes when PR #1979 merges"`), matching `execution.completion.sentence`,
and `children` is empty.
Once completed, `pending` is `null`. To check a queued request later, read
`execution.completion` in `lf work show <ID> --json` or `runtime.completion`
in `lf work status <ID> --json` (also `lf task status`). Each Work execution
in `lf machine state --json` carries the same [completion field](server.md#work-and-agent-fields)
(`{ status, word, sentence }` or `null`).
Each entry in `children` includes the
child's row, its `outcome` (`done`, `abandoned`, or `rehomed`), and its own
`children` (empty for rehomed children). `lf work abandon <WORK>` accepts the same
`--children rehome|abandon` and `--reason` flags. See [End Work](#end-work)
for checkout cleanup and `--force`.

**Idempotent creation (`--request-id`).** Scripts and Desktop can pass
`--request-id <id>` to `lf work create` so a lost reply never creates a
duplicate Task. Inspect `lf server receipt <id> --json` (read-only; returns
`null` if absent), or repeat the exact command with the same ID. Creation JSON
includes `task`, `graph`, `session_id`, `milestone` (`filed` without `--run`,
`admitted` with `--run`, where setup finishes inside the Task's conversation;
if setup fails, `lf resume <ID>` retries it), and `launch_error` (`null` on
success, or the launch error when `--run` saved the Task but could not start
its conversation). On a post-filing launch failure, `lf work create --run`
prints the saved receipt alongside the error and `lf resume --work <ID>` so you
reopen the saved Task instead of filing twice. See
[Recover a submitted creation](server.md#recover-a-submitted-creation).

**Tracker and hub sync notes.** `lf machine hub sync` asks the local Machine
server to exchange the repository's plan and [work memory](#memory) with a
remote hub now. A Machine that is its own hub already holds its plan.
On a fresh Machine with no store, this command prints `nothing unsent` and
leaves the store absent.

`lf work link sync <WORK>` asks the hub's Machine server to exchange that Work's
issue and Project actions with Linear or Asana. On a spoke, the CLI exchanges
plan edits through the local server, forwards the sync to the hub over SSH,
then pulls the hub's updates back.

Background refreshes, including Desktop, read Linear Team changes and drain
pending saves on each tick. Task edits, comments, completions, and moves arrive
through the Team feed. Manual reorders catch up on a Project scan. A tracker
event or a direct issue read confirms issue removal.

A save that stays queued shows in status with its last error when available;
advancing the action clears that error. `lf machine hub sync` shows what is
still unsent. If Linear updates an issue or Project without bumping `updatedAt`,
Loopflow adopts the fresh reading and keeps your local edits queued.

Run `lf work --help` (or `lf help work`) for the public commands grouped under
**Inspect**, **Create & edit**, **Lifecycle**, and **Ownership & Machines**, or
see the [command reference](lf-reference.md) for all flags.

Next: [Sessions](sessions.md): persistent conversations, multi-view attach,
and crash recovery.
