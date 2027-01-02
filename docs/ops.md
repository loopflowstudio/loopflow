# PRs, checkouts, machines and accounts

Your Task came back as a pull request. This page takes it the rest of the way:
landed, with failing CI repaired for you, then released. It also covers the
environment that work runs in: checkouts, other Machines, native provider logins
and service authentication.

## Pull requests

Run these commands on a branch with `gh` signed in. In a Task checkout,
publication includes the Task link and targets the stack parent when there is one.

```bash
lf publish          # push the current branch and create or update a ready PR
lf submit           # sync and publish the exact head for a person to merge
lf land             # arm exact-head auto-merge and repair CI until merged
lf land --no-wait   # arm the exact head and return
```

### Land and repair CI automatically

Run `lf --work LOO-12 land` from any directory to land that Task. To allow
its remaining Flow steps and merge to proceed automatically, run
`lf work update LOO-12 --auto on` and continue with `lf run LOO-12`.

```text
$ lf land
Updating PR...
Enabling auto-merge...

https://github.com/acme/app/pull/1972

Pull request merged; Task completion can proceed.
```

The watcher checks GitHub every 15 seconds. When a required check fails,
GitHub requires integration, or a merge request leaves the queue, the watcher
checks who holds the checkout.

- A Flow Run, batch Session, or unresolved Process makes repair wait, even
  with an idle chat open. The clock keeps counting across changes of blocker
  until repair starts, a Session takes over, or the failure clears.
- If only interactive Sessions remain, the watcher sends one `after_turn`
  steer per incident to the Task's primary conversation if present. Otherwise
  it chooses the most recently opened chat, including in unbound checkouts.
  The steer waits for the current turn to end. With no unsent terminal
  draft, `lf server` can wake an idle Session.
- If nobody holds the checkout, the watcher launches a detached `ci-fix`.
  This includes the next check after the last chat closes without a fix.

If the Session running `lf land` receives the repair, the command exits non-zero and prints
the failed head and checks. The landing stays in `Watching`. Fix and test,
then run `lf commit` and `lf land` again to resume watching. If a separate
watcher sent the steer, it keeps watching. Run `lf commit` and
`lf land --no-wait` to re-arm the same landing.

```text
$ lf work show LOO-12
PR #1972 repair waiting 4 min on Graph run 4a1bc152-6e3d-4cc7-8fdb-68a6aaf0b692.

$ lf land
PR #1972: handed repair to Session session_21fe…
```

To inspect the queued instructions, run
`lf session steers <session-id> --json` and read `items[].steer.text`.
The message names the failed head and checks and asks the conversation to
verify the failure still applies before editing. When the incident settles,
Loopflow retracts any unclaimed repair steer.

Handed-off and deferred landings also appear on `lf land` stderr,
`lf machine state` (including unbound checkouts), `lf worktree ls --json`,
Loopflow Desktop, and Loopflow Mobile, showing which Session owns the repair or
which Process it has waited on and for how long. The watch ends when the PR
merges and Task settlement finishes, or when the PR closes.

Press `Ctrl+C` to stop watching and keep the merge request. Run `lf land`
again from the same checkout to resume. If you push a different
head and run `lf land` again, the old watcher stops and the new attempt
watches the same PR. An admitted `ci-fix` or the holding conversation owning
an incident re-arms its existing landing.
A new Workspace at the same path cannot repair the old Workspace's landing.

With `--no-wait`, the last line identifies the armed head.

```text
PR #1972 armed for auto-merge at a1b2c3d. No new watcher started. Run `lf land` to watch and repair CI.
```

`lf land` records the cause, stops watching, and exits with code `3` when
three checks in one watch report the same problem.

- `ci-fix` cannot launch or exits before opening a Session.
- Someone removed the PR from the merge queue or disabled auto-merge.
  One removal is enough if all three checks see it.

```text
$ lf work show LOO-12
Landing blocked: landing watch stopped after 3 identical failures: ci-fix exited before opening a Session: unknown setting agents in [REDACTED_PATH]; run `lf land` to resume
```

The blocker also appears in `lf ready`, `lf machine state`, Loopflow Desktop
and Loopflow Mobile. In a Flow the Run waits at the `land` step. Stopping the
watch leaves the Task's pause and auto settings alone and keeps any existing
GitHub merge request in place.

**To resume**, fix the cause and run `lf land` in the checkout, or
`lf run LOO-12` for a Flow. A new watch starts at zero. During a watch, a
new head, passing or pending checks, or a repair that opens a Session clears
the count. A different failure starts a new count at one.

GitHub request errors, including timeouts, rate limits and server errors,
retry without changing the count. Waiting on live work in the checkout or a
holding conversation closing without pushing a fix never counts toward the
three-failure limit. After merge, the watcher keeps retrying
Task settlement. Elapsed time alone never ends the watch.

If a Task's Run dies unexpectedly, the Machine server starts it again within
a minute, up to five times. Exit code `3` leaves the Run waiting.
Failed repair attempts back off from 1 to 30 minutes. Set
`automation: {retries: 1}` in `.lf/config.yaml` to cap startup retries per
repair. To prevent new detached repairs on a Task, use
[`lf work unassign LOO-12`](work.md#unassign-a-task). Unassigning pushes the
branch, removes the local checkout, and returns the Task to unstarted.
Inspect past repairs with `lf repo ci --since 7d`.

Auto-merge uses the repository's allowed merge method (squash, then merge,
then rebase). Set `merge_method` in `.lf/config.yaml` to prefer one. GitHub
enforces branch protection and merge queues.

### Publish, submit, or use `gh`

`lf publish` leaves the branch on its current base and prints the PR URL. Before
creating a PR, it checks GitHub for an open PR on the same head branch, so
retrying after a lost reply does not open a duplicate; running `lf publish`
again updates the open PR's head and copy. If more than one open PR exists on
the same head branch (for example, opened by hand), `lf publish` and `lf land`
refuse and print every open PR URL so you can close the extra one before
retrying.
`lf submit` prepares it for a reviewer to merge and keeps its reviewers and
assignees.

```text
$ lf publish
created #1972 open https://github.com/acme/app/pull/1972

$ lf submit
Updating PR...

https://github.com/acme/app/pull/1972

Ready to merge — click merge on the PR once checks pass.
```

Use `gh` to work with the PR. To abandon the Task along with its PR,
worktree and branch, use `lf work abandon <ID>`.

```bash
gh pr view                                       # PR state, reviews, and URL
gh pr view --web                                 # open the PR in your browser
gh pr checks --required                          # required checks for this branch
gh run view --log-failed                         # failing CI logs
gh pr edit --add-reviewer alice,acme/platform    # request or re-request review
gh pr ready --undo                               # turn the published PR into a draft
gh pr close                                      # close the PR and keep the Task
```

### Keep open PRs mergeable

Every five minutes, `lf server` checks for changes to the checkout head or
the remote tip of `main` or the stack parent. For an open, unarmed Task PR
that GitHub marks `DIRTY`, Loopflow merges the base, resolves mechanical
conflicts, verifies the result, and pushes. Running
`lf machine resync LOO-12 --json` does the same check immediately and can
also push.

If GitHub reports a hand merge or closure, Loopflow records it and stops
polling the PR. In the report, `skipped` means no checkout sync was needed.

```text
$ lf machine resync LOO-12 --json
[{"work":"0199a2f1-7c2b-4a8e-9b10-3e4f5a6b7c8d","number":1972,"status":"skipped","reason":"merged"}]
```

- **Merged** PRs retain their review pages. If
  [`lf work complete LOO-12`](work.md#finish) was queued, Loopflow completes the
  Task, syncs the tracker and hub, and schedules checkout cleanup. It keeps the
  checkout if local commits differ from the merged head. Without a queued
  completion, the Task stays open.
- **Closed** PRs (`"reason":"closed"`) become abandoned and the Task stays open.
  Closing alone leaves the base tip unchanged, so the timer may miss it until
  the base tip or checkout head moves.

Loopflow checks GitHub only for an idle, unpaused, locally assigned Task with a
clean checkout (including untracked files). Any active Session or Run, uncertain
activity, or unresolved conflict handed back for review blocks the check.
After a hand merge, `lf work complete LOO-12` checks GitHub immediately.

Loopflow skips drafts and PRs that are only `BEHIND`. Syncing a `DIRTY` PR
requires all local commits to be pushed. Re-sync leaves arming unchanged and
creates no CI incidents. `lf land` handles armed PRs and active landings.

If a conflict needs a decision or the resolver fails, Loopflow aborts any
open merge and leaves an update for the next conversation turn. It waits
for a new PR head before trying again.

```text
$ lf session steers session_21fe…
pending (waits for next turn):
  Re-sync of PR #1972 onto origin/main needs judgment at a1b2c3d.
  Should manual dequeue block or re-arm auto-merge in pr_landing.rs?
  Run `lf sync --manual` in the checkout, resolve and stage the conflicts,
  then run `lf sync --continue` and `lf commit` to push.
```

To opt out while keeping your checkout, convert the PR to a draft
(`gh pr ready --undo`) or pause the Run (`lf run pause <RUN_ID>`). To hand the
Task back to unstarted (pushing its branch and removing the local checkout),
[unassign it](work.md#unassign-a-task) (`lf work unassign LOO-12`).

### Working notes

```bash
# After prune removes alice/notes, inspect the saved plan or restore the checkout
git show refs/lf/pruned-scratch/alice/notes:plan.md
lf worktree create notes

# In a Task checkout, optionally back up notes to origin for other Machines
lf set --local scratch.backup true
printf '# Plan\n' > .lf/scratch/plan.md
lf commit -m "retry budget"              # push source changes and back up notes
lf worktree create --work LOO-12         # restore notes into an empty .lf/scratch/
```

Loopflow adds `/.lf/scratch/` to the clone's `info/exclude`. The rule applies
to every linked worktree. Git keeps tracking existing files, and top-level
`scratch/` remains ordinary project content.

Agents, `lf page show`, and Desktop’s Open & Scratch
rail show the working notes. Recent edits postpone stale checkout pruning.

- **Local snapshot.** Before removing a named checkout, `lf worktree prune`
  and `lf work unassign` save untracked regular files under `.lf/scratch/` to
  `refs/lf/pruned-scratch/<branch>` in the local clone before removing the
  worktree. This requires no setting or push. Detached checkouts pruned with
  `--all` skip note saving. If saving fails (for example, a
  symlinked `.lf/scratch/`, an unreadable note, or more than 2,000 entries),
  Loopflow retains the worktree and reports the failure (`lf worktree rm --force
  <branch>` discards it).
- **Backup on `origin`.** Backup starts off. Use `lf set --local scratch.backup true`
  for a clone and its linked worktrees, or `lf set --global scratch.backup true`
  for all clones on this Machine. With backup enabled, publishing a feature or
  Task branch from its checkout snapshots untracked `.lf/scratch/` files to
  `refs/lf/scratch/<branch>` on `origin`.
  This covers a push through `lf commit`, `lf sync`, `lf publish`, `lf submit`,
  `lf land`, a Task move checkpoint, or `lf work unassign`. The backup leaves
  the index, working tree, and PR diff untouched.
- **Restore and cleanup.** `lf worktree create` (for a named branch or
  `--work <ID>`) restores notes into an empty `.lf/scratch/` and leaves
  existing notes and tracked files untouched. A new standalone branch uses
  only the local snapshot. Other checkouts prefer `refs/lf/scratch/<branch>`
  on `origin` and fall back to the local snapshot. Both kinds of backup skip
  unchanged notes and record an empty snapshot when you clear all notes.
  If the local copy is newer, list snapshots with
  `git for-each-ref refs/lf/pruned-scratch/` and read them with `git show` as above.
  Loopflow passes the refspec on its own fetches instead of editing
  `remote.origin.fetch`, so plain `git fetch` and `git branch -r` stay clean.
  Checkout retirement deletes both `refs/lf/pruned-scratch/<branch>` and any
  `refs/lf/scratch/<branch>` backup even if GitHub already removed the branch
  head. This includes `lf worktree rm` (pass the full `<branch>` name once the
  checkout is already gone) and checkout cleanup after Task completion or
  abandonment. A merge keeps the backup while the checkout stays open. To clear
  a remote backup after manual branch and checkout removal, run
  `git push origin --delete refs/lf/scratch/<branch>`.
- **Direct carry between Machines.** Task moves
  (`lf work move`), Session send and receive with a checkout, remote launches,
  and rented runs carry untracked notes directly, including binary files and
  deletions, replacing the destination checkout's `.lf/scratch/`. This also
  covers `main` and unpushed branches.

Backups are best-effort. A failed scratch push logs a warning in
`~/.lf/logs/lf.log` and never fails the branch push. Anyone who can read the
repository can fetch `refs/lf/scratch/<branch>`. See
[Security](security.md#stored-and-transmitted-data).

[Context budgets and assembly](config.md#context-budgets-and-assembly)

## Checkouts and stacked PRs

```bash
lf commit -m "retry budget"         # commit and push the branch (`lf ws commit`)
lf commit --no-push -m "draft"      # keep the commit local
lf sync --plan                      # preview what sync would do without touching git
lf sync                             # merge main (or stack parent) into this branch (`lf ws sync`)
lf sync LOO-12                      # stack this Task on LOO-12 and merge its branch
lf worktree create spike            # create a managed worktree under ~/.lf/workspaces/ (`lf wt create`)
lf worktree create spike --stack    # branch from this checkout's branch; sync and PRs follow it
lf worktree create --work LOO-12    # place a local checkout for existing Work
lf worktree ls --json               # inspect live managed worktrees and their IDs
lf worktree path spike              # print the worktree's path on disk
lf worktree rm spike                # remove a managed worktree
lf worktree prune --branches --dry-run  # preview cleanup of merged PRs and finished Tasks
```

`lf worktree` (alias `lf wt`) manages local Git worktrees; `lf ws` owns
current-checkout delivery (`commit`, `sync`, `publish`, `submit`, `land`), all
five of which elide to top level.

With the default settings, `lf worktree create spike` prints a path such as
`~/.lf/workspaces/app-30115cfb/spike`. To choose another directory on this
Machine, set [`workspaces_dir`](config.md#workspaces-directory).

Existing Workspaces keep their path and ID. `lf worktree ls --json` returns a
`workspaces` array for this Machine, including Work-owned and standalone
worktrees. The list shows registered placements, even if a checkout has
gone missing from disk. Linked Git worktrees stay out of the list until
Loopflow manages them. `lf worktree path` looks up a Git checkout path without
adopting it, fetching, or switching your shell.

Creation and publication require a branch in a working checkout. For a
detached HEAD, run `git switch -c <branch>`. For a bare repository, enter a
working checkout or clone one. If Loopflow detects a second clone, the error
names the selected checkout where you can run `lf worktree create <name>`.

The default branch and detached HEAD keep commits local. Pass paths after the
message to commit only those files. On a clean checkout, `lf commit` pushes
existing branch commits too.

Automatic sync checkpoints staged and unstaged edits before merging while
leaving generated `.lf/tmp/` telemetry local. Resolve merge conflicts normally,
then run `lf sync --continue` (or `lf sync --abort`). When automated conflict
resolution meets a policy or design conflict instead of a mechanical merge, it
aborts cleanly back to the original `HEAD` and reports the decision needed
before you retry. Run `lf sync --manual` to reopen the merge without the
resolver. Resolve and stage the files, run `lf sync --continue` to finish the
merge, then run `lf commit` to push.

In a checkout created with `--stack`, run `lf sync main` to follow the default
branch for future syncs and new PRs. The base changes when the sync completes.

### Stack dependent Tasks

Stack one Task on any other open Task that has a branch, before the parent
lands or even opens a PR:

```bash
lf run LOO-13 --stack-on LOO-12        # new Task forked from LOO-12's branch
lf sync LOO-12 --plan                  # preview the merge onto LOO-12
lf sync LOO-12                         # stack an existing Task on LOO-12 from its Workspace
lf sync main                           # detach LOO-13 and deliver it independently on main
```

```text
$ lf sync LOO-12
Stacked LOO-13 on LOO-12; PR #1972 now targets jack/loo-12-retry-budget
Merging origin/jack/loo-12-retry-budget...
Synced onto origin/jack/loo-12-retry-budget.
```

- From a Task Workspace, `lf sync <ID> --plan` previews the merge onto another
  open Task by tracker ID, Work ID, or branch. It reads local refs without
  fetching, pushing, recording a parent, or editing PRs. If sync would push
  the parent first, the plan uses its local branch.
- `lf sync` records the stack parent, retargets the child PR's base to the
  parent branch, and carries the child cleanly through the parent's updates and
  squash merge without replaying parent commits.
- Moving a stacked Task to a different parent (`lf sync LOO-14`) or detaching to
  `main` (`lf sync main`) removes inherited parent commits and keeps only the
  child's own work, preserving the Task, branch, and PR identity.
- A stack names a Task, not one of its PRs. When LOO-12's PR closes without
  merging and LOO-12 opens another, the next `lf sync` in LOO-13 follows it and
  records the new PR; landing and `lf publish` follow the same way, and a
  new PR that has already merged carries the child onto the default branch.
  When LOO-12 has no PR left to follow, sync stops and names both ways forward:

  ```text
  $ lf sync
  stack parent LOO-12's PR #1971 closed without merging; `lf sync LOO-12` restacks this Task on its branch, `lf sync main` detaches it
  ```
- Always record stacks with `lf run --stack-on`, `lf worktree create --work <ID> --stack-on`,
  or `lf sync <ID>`, not manual `git merge` or `gh pr edit --base`. If a PR's
  base disagrees with the recorded stack, `lf publish` leaves the base
  untouched and prints the command to align either side.
- If the parent has unpublished local commits, stacking bases on
  `origin/<branch>` and reports how many local commits were left out; run
  `lf commit` in the parent checkout to include them.
- While an open Task is stacked on an unpublished parent, `lf work complete`
  refuses to complete the parent. Run `lf sync main` in the dependent
  Workspace, restack or finish the dependent Task, or publish and merge
  the parent’s PR.

## Releases

Your repository's `release/README.md` and `.github/workflows/release*.yml`
define how to prepare, start, and publish a release.

```bash
lf release-run 'ship 0.17.0'          # run the release workflow end to end
lf release-notes 0.17.0               # draft notes in this checkout
lf release-notes 0.17.0 SHA           # draft notes through a specific commit
```

Release notes go in `release/vX.Y.Z/NOTES.md`.

## Machines

### Local server vs. execution Machines

`lf server status` inspects the local client server (used by Desktop and held
conversations); `lf install` updates it. Machine commands choose **where work
runs**: your laptop, an always-on SSH box, a pool of boxes, or an on-demand
rental. See [Connect clients](server.md) for server lifecycle and phone access.

### SSH machines, pools, and on-demand rentals

```bash
lf machine add mini                              # register an SSH host; offers to install this build
lf machine ls                                    # registered Machines, defaults, held Tasks, and this Machine
lf machine ls --check mini                       # check reachability and compare builds
lf machine update mini                           # update mini to this Machine's exact build
lf machine auth login codex mini                 # approve here; mini keeps its own login
lf --machine mini work ls                               # run any lf command on mini
lf --machine mini -b run API-12                         # run a Task on mini
lf work move LOO-12 --to mini                    # move a Task, its Session, and working notes to mini
lf --work product config set machine.tasks mini  # default new Tasks in `product` to mini
lf machine hub mini                              # exchange this Machine's plan with mini
lf machine hub sync                              # ask the local server to exchange with the hub now
lf machine hub --clear                           # use this Machine as its own hub
```

`lf --machine <machine> <cmd…>` runs the
command on the target host in its saved repository (list the Machine in `forward.agent`, or add it with `--forward-agent`, to forward this Machine's SSH agent). `lf resume` attaches where the Session lives (locally or over SSH) and never silently moves Work across Machines; move Work explicitly with `lf work move <ID> --to <machine>` (`--machine` is kept as an alias). Other Work commands for Work another Machine owns refuse and point to `lf work move`. To open a local tab attached to a Session
running on another Machine, use `lf open <session-id> --machine <machine>`
([Open a Task that runs on another Machine](workspaces.md#open-a-task-that-runs-on-another-machine)).
A Task that runs on mini needs no `--machine` to inspect its changes:
`lf work diff` reads mini's checkout, and Desktop and the phone read its files,
changes, shells and Sessions from mini through your local server. `lf work show` reads
the saved plan and execution on the Machine answering. `lf machine state` and
`lf ready` read this Machine and every live registered Machine together
(including mini's Runs, Sessions, and checkpoints), and `lf attend` and
`lf run` forward straight to the Machine running the Work. `lf machine rm mini` forgets the connection without stopping work running there.

`lf machine ls` shows each registered Machine and this Machine alongside its hub
marker, held Tasks, and configured `machine.tasks` / `machine.session` defaults
(merging stored Work settings with `.lf/config.local.yaml` and resolving Machine
labels as well as IDs). When a default names a Machine not registered here, text
output lists it under `Unregistered defaults` (`lf machine ls --json` returns
only registered and local Machines):

```text
$ lf machine ls
mini  mini  home_11111111111111111111111111111111
  hub
  Wave product Tasks
  LOO-12 since Nov 18 14:02
laptop (this machine)  local  home_22222222222222222222222222222222
  repository app Session
Unregistered defaults
  Wave billing Tasks  home_99999999999999999999999999999999
```

```text
$ lf work move LOO-12 --to mini
Checked mini: it can take LOO-12
Stopped LOO-12 at `implement`
Committed and pushed LOO-12 on loo-12
Arrived on mini (Graph at `implement`); its Session moved with it
Running on mini as Run run_a1b2c3
  follow: lf run show run_a1b2c3

$ lf work move LOO-12 --to mini                  # retry after an interrupted transfer or lost reply
Carrying on LOO-12's move to mini
Arrived on mini (Graph at `implement`); its Session moved with it
```

Moving a Task (`lf work move LOO-12 --to mini`) fences source writers
before transfer and carries its Workspace branch, checked `.lf/scratch/` notes
(up to 2,000 entries, rejecting symlinks),
[unread Task, Wave and repository steers](sessions.md#wave-and-repository-direction-across-tasks-and-machines),
`attended`/pause state, and the frozen Run with its waiting checkpoint while
leaving `git status` clean. Across non-portable harnesses such as Antigravity (`agy`),
the destination seeds a fresh provider conversation from the conversation log
instead of failing on missing transcript files.

If the destination doesn’t know the Task yet, it asks its Machine server to
sync with its hub. The move carries the Task’s ownership history, so you can
retry after a failed push without waiting for the next plan sync. When the
carried claim is not the Task’s standing claim on the destination, arrival
refuses without changing destination state and says whether retrying can work:

```text
# Destination lacks an ownership entry the move builds on (for example, an older sender sent only the final claim)
Task task_a1b2c3's move did not arrive: this Machine has not received ownership entry own_9f8e7d, which the move builds on. Ada on mini holds it now. Nothing changed here. The move can arrive once this Machine's plan has that history.

# Another Machine claimed the Task first on a hub-synced plan
Task task_a1b2c3's move did not arrive: Ada on mini claimed it first. Nothing changed here. Running the move again cannot arrive.
```

When the refusal names a missing ownership entry, sync the destination’s plan
(`lf --machine mini machine hub sync`) and retry `lf work move LOO-12 --to mini`.
When another Machine claimed the Task first, retrying the move cannot arrive;
leave the Task with the current holder or take it over explicitly with
`lf work claim LOO-12`. An earlier claim superseded by a newer standing claim
refuses with `Task <id>'s move did not arrive. <holder> holds it now. Nothing changed here.`

The destination stages the checkout and conversation before committing
ownership, Workspace placement, Run, steers, pause/`auto` state, and its arrival
receipt together, so an interruption mid-receive (such as a failed transcript
import) leaves no half-placed Task on the destination; retrying
`lf work move LOO-12 --to mini` reuses the staged worktree and completes once.

If the destination removed the repository from **Repositories**, arrival restores
the checkout at the saved path or clones from the supplied origin and reattaches
it. If a registered checkout is missing, the move stops and shows the relocation
command so you can reconnect a moved folder. If the owning Machine is unregistered here,
`lf work move` stops and names that Machine. Register it with `lf machine add`
and retry the move to transfer its checkout, or run `lf work claim <ID>` to
take ownership locally without transferring the old checkout.

The source settles only after receiving that exact arrival receipt: if the reply
is lost after send, the source stays fenced (`sent, arrival unknown`), and
retrying the same move settles the source from the stored receipt without
duplicating the Workspace, Run, Session, or steers. If the destination already
resumed, advanced, paused, finished, or moved the Run, retrying leaves it
untouched with no rewind; if the reply dropped before the stopped Run resumed
and nothing on the destination has touched it yet, retrying resumes it once from
its saved step (otherwise it rests at that step until `lf run LOO-12` runs).

This Machine is its own hub by default. Name an always-on Machine as your hub
(`lf machine hub mini`) to share plans and work memory across Machines. The hub
automatically prepares checkouts for repositories with an origin. See
[Share the plan](work.md#share-the-plan-with-your-team).

Group owned machines into a pool and fall back to on-demand rentals when none
have a free slot:

```bash
lf pool add lab && lf machine add jack@mini --pool lab --slots 2
lf pool slots mini 3                                  # resize capacity without an SSH probe
lf ondemand add code --provider daytona --vcpus 4 --memory-gb 8 --max 2 --max-usd-per-hour 0.40
lf ondemand add modal --provider modal --vcpus 8 --memory-gb 16 --max 2 --max-usd-per-hour 1
lf ondemand add gpu --provider runpod --vcpus 8 --memory-gb 32 --gpu A40 --max 1 --max-usd-per-hour 1
lf run LOO-570 --pool lab --rent modal --quote   # preview placement, burst ceiling, and max cost
lf run LOO-570 --pool lab --rent modal           # use the least-loaded lab box, else rent one
lf --work infrastructure config set machine.capacity modal   # Wave Tasks rent from `modal`
lf machine ondemand end modal-1                       # copy records home and return early
```

```text
$ lf pool ls
lab
  mini · $0.00 · never expires · 1/3 slots · holds task_a1b2c3

$ lf run LOO-570 --rent modal --quote
would rent 8 vCPU 16 GB burst on modal at $0.95184/h ceiling, ≤ $3.80736 until 18:40; runs nothing

$ lf machine ondemand end modal-1
Returned modal-1 (2 sessions copied; ceiling estimate $0.24)
```

- Each pool machine has one slot by default. A Task holds its slot while paused
  or waiting for review and frees it on completion, abandonment, or unassignment.
  The placing Machine selects the least-loaded unexpired member with a free slot.
  If none has room, it uses `--rent` when supplied. Each placer enforces capacity
  in its own store.
- Re-running `lf machine add` updates only the ownership flags you pass.
  `lf pool slots <machine> <N>` accepts any positive capacity and preserves
  held Tasks. For multi-slot machines, `lf pool ls` shows used and total
  slots. Its JSON includes `ownership.slots` for every member.
- When `lf run` takes up a Flow, an existing checkout
  supplies its Flow, Skills, and config, including `auto: on`. Before the
  checkout exists, the same definitions come from the commit it will hold
  (the existing Task branch, the stack parent's branch, or the base revision).
- **Supported rental providers:** Daytona (`DAYTONA_API_KEY`), Modal
  (`MODAL_TOKEN_ID`/`MODAL_TOKEN_SECRET` or `~/.modal.toml`), RunPod
  (`RUNPOD_API_KEY`), and AWS (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`,
  `AWS_REGION`). The Machine that rents checks its environment first and
  then the Doppler project configured for its Loopflow home (normally `~/.lf`).
  A local shell can also pass keys with `doppler run -- lf …`.
- With a remote hub, run `lf ondemand` commands, `lf run --rent`,
  `lf machine auth login <provider> <rental>` and `lf machine ondemand end <rental>` from
  your current Machine. They use the hub's templates and rentals. Give the
  hub's Machine server access to the provider credentials. The hub signs the
  rental in with its own logins, clones its checkout there, and starts the Task
  with what the hub's checkout forwards. It records the deadline and spending
  cap, collects Session history, and gives the rental back once its work is
  done. `lf run --rent` returns once the Task starts. It honors the
  selected Flow, `--from`, and `--agent` on the rental.
- Open the Task's conversation with `lf resume <task>`. SSH jumps
  through the hub, which supplies the rental's host key. The laptop needs its
  usual SSH access to the hub. Rentals that run their own SSH server use the
  laptop's default public key.
- **Options:** `--gpu` requests a GPU (RunPod, AWS, Modal); `--spot` rents
  interruptible capacity (AWS, RunPod); `--reserved` (Modal only) pins the CPU
  and memory floor to `--vcpus` and `--memory-gb` instead of bursting.
- **Modal burst sizing and cost estimates:** By default, Modal sandboxes start
  at Modal's minimum floor (`0.125` physical core, `128 MiB`) and burst up to
  `--vcpus` and `--memory-gb`, so charges follow usage above that floor.
  Pass `--reserved` to pin floor equal to ceiling. Quotes, hourly limits,
  dollar caps, and timeouts still price the full ceiling; uptime-derived cost
  in `lf machine ondemand ls` and `lf machine ondemand end` is labeled as a ceiling estimate.
  In rental JSON, `ceiling_estimate_usd` gives that estimate. Rentals created
  before Modal limits were recorded keep their original `cost_usd`.
- The first Modal rental creates a **shared build cache** on Modal Volume v2
  `loopflow-build-cache`. Every Modal rental mounts it at `/cache/build`.
  If a v1 Volume already has that name, rename or delete it before renting.
  Modal bills storage separately from `--max-usd` and `--max-usd-per-hour`.
  The 20 GB cache limit applies to each sandbox's view of the Volume.

  Rust builds reuse registry dependencies and proc macros through `sccache`.
  Expect workspace crates and binaries to rebuild. Crate downloads,
  `CARGO_HOME`, and `target/` stay local. If the write probe fails at boot,
  SSH still starts and builds use plain `rustc`. The same compiler fallback
  applies if the cache server is unreachable.

  To check for hits, build the same project in a second rental and run
  `sccache --show-stats`. Look for `Cache hits` and the cache location
  `/cache/build/sccache`. All rentals in the account can write to this cache.
  See [Security](security.md#stored-and-transmitted-data) before running untrusted code.
- A rental receives the repository plan before it runs the Task. It can file
  follow-ups in other Waves and Tasks with no Wave.
- If a remote launch fails, Loopflow asks the destination whether a Flow
  started. When it confirms nothing started, Loopflow frees the slot and
  restores the previous ownership. A started Flow or an unreachable
  destination keeps the claim. Repeat the placement command to check the
  recorded Machine, or use `lf run` to advance its Flow.
- A rental runs the Linux build matching the caller. Your Machine fetches the
  release or dev package before signing in. For a local build or an
  expired CI artifact, set `LF_RENT_LINUX_BIN` to the Linux executable.
- From the first SSH shell, `lf config show` reports the caller’s global agent
  preferences. Use `lf config show --skill <name>` to see a skill’s route.
  The rental keeps its own installation stream.
- **Rental credentials.** Task placement signs the rental in to the
  template's `--logins` or the supported providers signed in here, plus GitHub
  for a GitHub origin and Linear for a Linear-backed repository. Command
  approvers let sign-in run unattended. Claude uses a forwarded setup token.
  Linear receives a short-lived access token refreshed from your laptop.
  Use `lf machine auth forward <label>` to refresh named files on a live rental.
  See [Rentals](subscriptions.md#rentals) and [Per-run secrets](subscriptions.md#per-run-secrets).
- Your Machine collects rental Session history while its server runs. After a
  sandbox disappears, `lf session ls` names the origin (`from modal-1`) and
  says why the rental could not start a Session, when it could not.
  Search the collected text with `lf session search <text> --work <id>`.
  Read the last collected transcript with `lf session transcript <id>`
  and its token and cost totals with `lf usage <id>`.
- A Task sent directly to a rental brings its checkout notes. A rental
  requested through a hub starts from the hub's checkout of the repository.
  Task rentals return automatically 15 minutes after their last Task finishes,
  or 15 minutes before their hard deadline (the soft deadline). Give-back
  copies Session history and checkout notes to the Machine that rented it
  and drains unsent plan records.
- **Give-back protection.** Before deleting a rental — on either
  `lf machine ondemand end <label>` or automatic return — Loopflow inspects
  every registered repository, live Workspace, and linked Git worktree on
  the sandbox. Unforced return is refused when any checkout holds uncommitted
  edits, untracked files, local-only commits (including on a linked checkout,
  detached `HEAD`, unchecked-out local branch, or `refs/lf/pruned/*`), or Git
  stashes; when the rental's checkout inventory cannot be verified (for
  example, an unreachable sandbox, broken `.git` directory, or missing/prunable
  worktree); or when the final copy fails:

  ```text
  $ lf machine ondemand end modal-1
  modal-1 holds the only copy of: /home/ubuntu/.lf/workspaces/app/loo-570 1 commit(s) not on a remote; push it, or `lf machine ondemand end modal-1 --force` discards it

  $ lf machine ondemand end modal-2
  modal-2 could not verify clean inventory: /home/ubuntu/.lf/workspaces/app/loo-571 prunable worktree; check it, or `lf machine ondemand end modal-2 --force` discards it
  ```

  Gitignored working notes under `.lf/scratch/` (which are copied home from
  every inspected checkout before deletion) and internal `refs/lf/scratch/*`,
  `refs/lf/pruned-scratch/*`, and `refs/lf/turns/*` refs do not block give-back. Pass `--force` to discard
  listed unpushed or unverified work and delete the sandbox anyway. Refusal
  keeps the sandbox running only until its provider hard deadline or spending
  cap; a provider deadline or preemption still ends the sandbox and can lose
  unpushed work or uncopied notes.
- If the provider already ended the sandbox, `lf machine ondemand end modal-1` settles it
  without `--force` and brings its Tasks back to your Machine. Ended rentals
  leave `lf machine ls` and `lf machine ls --check`; `lf machine ls --check modal-1`
  and `lf machine ondemand ls` still show them.

### Keep remote Machines on the same build

In a terminal, `lf machine add <target>` offers to install this Machine's
exact build if the SSH host lacks `lf`. With `-b`, `--json`, or no terminal,
it prints manual installation instructions instead.

On first install, Loopflow schedules updates and leaves the server off until
the first peer connection. If scheduling fails, the host still registers.
Retry with `lf --machine <name> install schedule`.

Run `lf machine ls --check <name>` to compare builds. If they differ or
protocol negotiation fails, Loopflow suggests how to update each Machine.
For a peer without a name, a protocol error shows only the local repair.
Use the ID from `lf machine ls` with `lf machine update <id>` to update the peer.

```text
$ lf machine ls --check mini
mini  reachable  remote lf 0.17.0+0c85961b1 / local lf 0.17.0+e7966415a
lf versions differ: remote 0.17.0+0c85961b1, local 0.17.0+e7966415a.
  Update mini: lf machine update mini
  Or install mini's build here: lf install --revision 0c85961b1

$ lf machine update mini
mini: 0.17.0+0c85961b1 → 0.17.0+e7966415a

$ lf machine ls --check mini
mini  reachable  remote lf 0.17.0+e7966415a / local lf 0.17.0+e7966415a
```

`lf machine update <name>` installs this build on an added Mac, Linux host,
or live rental over SSH, even if the remote runs a newer build.
Both `add` and `update` run `lf install promote` on the host to refresh any
active server.
If this build cannot read the remote store, promotion leaves the installation
unchanged.

To match the remote here, use the suggested `lf install --version <tag>` or
`lf install --revision <sha>`. Neither direction changes the recorded update
stream. If the remote build cannot be identified, the hint suggests plain
`lf install`, which follows your stream and may select a different build.

A Mac installs `Loopflow.app` (into `/Applications`, or `$LF_APPLICATIONS_DIR`
if set), which needs a signed `Loopflow.dmg` from a release or a
`Packages (main)` run. Use the Mac's main Home. If the matching disk image is
unavailable, run `lf install --dev` here first. On Linux and CLI-only Machines
with the same OS and architecture, Loopflow can copy this Machine's own `lf`
when the development package is unavailable.

## Updates and scheduling

```bash
lf schedule hourly             # change update cadence: 5min, hourly, daily (default), weekly
tail ~/.lf/logs/refresh.log    # inspect recent scheduled updates
```

`lf install` registers one update schedule (`com.loopflow.refresh` LaunchAgent
on macOS, crontab on Linux). Disable it on macOS with:

```bash
launchctl disable gui/$(id -u)/com.loopflow.refresh
launchctl bootout gui/$(id -u)/com.loopflow.refresh
```

Re-enable with `launchctl enable gui/$(id -u)/com.loopflow.refresh && lf schedule`.
On Linux, remove the `# loopflow install schedule` crontab line. When
`crontab` is missing, `lf install` finishes and reports that automatic
updates and cleanup are unscheduled. An explicit `lf install schedule`
reports the missing command. On a container without a systemd user manager,
the first connection starts a detached server and logs to `~/.lf/logs/server.log`.

For any other recurring job, such as running a daily `wave-operate` or release,
use your OS scheduler. On Linux, crontab works directly; on macOS, use a
LaunchAgent in `~/Library/LaunchAgents` whenever the job needs Keychain
credentials or runs an agent.

## Authentication

```bash
lf machine auth login codex mini     # Codex's own sign-in, on mini (shortcut: `lf login`)
lf machine auth login linear --chrome-profile Work
lf machine auth ls mini
```

Claude Code and Codex own their native logins and credential refresh;
`lf machine auth login` runs them where they are used and signs in GitHub, Linear,
Asana, Doppler and OpenCode. See [Native authentication](subscriptions.md).

## Reference

| Command | What it does |
|---|---|
| `lf publish` | Push, create or update a ready PR with Task copy, targeting the stack parent (no sync) |
| `lf submit` | Sync with base, publish the exact head, and mark ready for a person to merge |
| `lf land [--no-wait]` | Sync, arm exact-head auto-merge, watch CI and repair failures until merged (`--no-wait` arms and returns) |
| `lf work update <WORK> --auto on\|off [--reason TEXT]` | Turn [auto](orchestration.md#auto) on or off on a Work (`off` requires taking a checkpoint before merge and disarms auto-merge; `lf run` starts the Run) |
| `lf repo ci [--since 7d]` | Report CI failures and automated repairs |
| `lf repo survival [--since D] [--ref REF]` | Report merged-PR [source line survival](telemetry.md#pr-line-survival) at 7, 30, and 90 days by Flow |
| `lf release-run`, `lf release-notes <version>` | Run your repository's release workflow or draft `release/v<version>/NOTES.md` |
| `lf commit`, `lf sync [TASK\|BRANCH]`, `lf ws …`, `lf worktree …` | Local Git worktrees (`lf wt`) and current-checkout delivery with Task and stack awareness |
| `lf machine …`, `lf pool …`, `lf ondemand …` | SSH machines, remote updates, pools, and cloud rentals |
| `lf machine auth [login\|logout\|ls\|forward]` | Manage provider logins and refresh `forward.files` on a Machine |
| `lf server status [--diagnostics]`, `lf install` | Local client server, runtime counters, and updates |

Full flags: [`lf publish`](lf-reference.md#lf-ws-publish), [`lf submit`](lf-reference.md#lf-ws-submit),
[`lf land`](lf-reference.md#lf-ws-land), [`lf repo`](lf-reference.md#lf-repo),
[`lf worktree` / `lf ws`](workspaces.md), [`lf machine`](lf-reference.md#lf-machine).

Next: [Surfaces](surfaces.md): Loopflow Desktop, Rex, cmux, Herdr, tmux, and
building your own UI.
