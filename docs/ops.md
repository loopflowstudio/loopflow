# PRs, checkouts, machines and accounts

Your Task came back as a pull request. This page takes it the rest of the way:
landed, with failing CI repaired for you, then released. It also covers the
environment that work runs in: checkouts, other Machines, native provider logins
and service authentication.

Land, publish, CI repair and release are Loopflow's own verbs, so Skills and
Graphs that use them don't care which code host is behind them. GitHub is the
code host today; you need [`gh`](https://cli.github.com) signed in.

## Pull requests

### Land and repair CI automatically

```bash
lf land --wait-and-fix                 # sync, mark ready, enable auto-merge, repair CI until merged
lf --task LOO-12 land --wait-and-fix   # same, from any directory
lf task auto on LOO-12                 # auto on, then remaining Graph steps: reflect → land --wait-and-fix
```

`lf land --wait-and-fix` polls the PR every 15 seconds and launches a `ci-fix`
agent whenever a required check fails or GitHub drops auto-merge. It stays
until the PR merges, closes, hits a blocker `ci-fix` cannot clear, or you press
`Ctrl+C` (which leaves the landing intent recorded so a later waited landing
picks it up). Bare `lf land` requests auto-merge and returns immediately with
no repair watcher.

If a Task's run dies, auto on or not, the Machine server starts it again as
`lf task run` within a minute, up to five times before it waits for you. Repeated failed repairs back off from 1 to 30 minutes; cap startup
retries per repair with `automation: {retries: 1}` in `.lf/config.yaml`, or
stop repair on one Task with `lf task unassign LOO-12`. Inspect past repairs
with `lf repo ci --since 7d`.

Auto-merge uses the repository's allowed merge method (squash, then merge, then
rebase); set `merge_method` in `.lf/config.yaml` to prefer one. Branch
protection and merge queues remain GitHub's job.

### Stop short of landing

Pick the commitment level you want (all work on ordinary branches without a
Task too):

```bash
lf pr open                          # draft PR, opened in your browser (keeps a ready PR ready)
lf pr publish                       # draft PR, prints state + URL; keeps a ready PR ready
lf pr submit                        # sync, mark ready for human merge
lf pr arm                           # submit, then enable auto-merge (no CI repair)
lf pr abandon                       # close the PR, remove the worktree, delete the branch
```

Teammates review on GitHub without installing `lf`:

```bash
lf request-review -r alice -r acme/platform   # request or re-request review
lf reviews                                    # each review and the exact commit it approved
lf checks --required                          # required checks only (exits 8 while pending; --logs for failures)
```

### Working notes (`scratch/`) and CI

```bash
lf task checkout LOO-12
printf '# Plan\n' > scratch/plan.md
git add -A && git commit -m "retry budget"  # scratch/plan.md stays out of the commit
lf task files LOO-12 scratch                # still lists scratch/plan.md
lf pr publish                               # draft PR; no notes in the diff, full CI deferred
lf pr submit                                # syncs, marks ready for review, starts full CI
```

```text
$ lf task files LOO-12 scratch
scratch/plan.md

$ lf pr publish
created #1984 draft https://github.com/acme/repo/pull/1984

$ lf pr submit
Ready to land — click merge on the PR once checks pass.
```

Loopflow puts `/scratch/` in the repository's common `.git/info/exclude` (covering the main checkout and every linked worktree) without touching `.gitignore`. New working notes under top-level `scratch/` — plans, `questions.md`, review pages, screenshots — never enter branch commits or PR diffs, even under raw `git add -A`.

- **What stays tracked:** files already tracked under `scratch/` on the base branch (and edits to them) and nested directories such as `sub/scratch/` remain ordinary tracked files.
- **What still sees your notes:** `lf task files`, `lf task find`, `lf task grep`, Desktop's file browser, `lf page open`, `lf sync`, and `lf wt prune` all read and keep `scratch/` notes even though Git ignores them.
- **Notes travel with the conversation:** neither is part of the PR diff, and both move together. `lf task move LOO-12 --machine mini`, `lf session send`/`receive`, and rented runs carry untracked `scratch/` files (including nested folders, binary files, and deletions) alongside the Session, without writing side refs to `origin`.
- **Checkpoint vs. ready PRs:** `lf pr publish` and `lf pr open` create a draft PR (or keep an already-ready PR ready), so repositories that defer full CI on draft PRs stay quiet during `ship-review`. `lf pr submit`, `lf pr arm`, and `lf land` sync with the base branch, push once, and mark the PR ready so full CI starts immediately.
- **Older branches with committed notes:** if a branch already committed files under `scratch/` before `/scratch/` was excluded, `lf pr submit`, `lf pr arm`, `lf land`, and `lf scratch clear` untrack those branch-added files from the branch while leaving them on disk; pre-existing tracked files, edits to them, and `.gitkeep` stay tracked. If untracking leaves no authored changes, delivery stops before pushing. During a merge conflict, `scratch/` stays on disk for `sync-conflicts`, and `lf sync --abort` leaves the branch and notes untouched.

## Checkouts and stacked PRs

```bash
lf commit -m "retry budget"         # commit and push the branch
lf commit --no-push -m "draft"      # keep the commit local
lf sync --plan                      # preview what sync would do without touching git
lf sync                             # merge main (or stack parent) into this branch
lf sync LOO-12                      # stack this Task on LOO-12 and merge its branch
lf wt create spike                  # create a sibling worktree
lf wt create spike --stack          # branch from this checkout's branch; sync and PRs follow it
lf wt prune --branches --dry-run    # preview cleanup of merged PRs and finished Tasks
```

The default branch and detached HEAD keep commits local. Pass paths after the
message to commit only those files. On a clean checkout, `lf commit` pushes
existing branch commits too.

Automatic sync checkpoints staged and unstaged edits before merging while
leaving generated `.lf/tmp/` telemetry local. Resolve merge conflicts normally,
then run `lf sync --continue` (or `lf sync --abort`).

In a checkout created with `--stack`, run `lf sync main` to follow the default
branch for future syncs and new PRs. The base changes when the sync completes.

### Stack dependent Tasks

Stack one Task on any other open Task that has a branch, before the parent
lands or even opens a PR:

```bash
lf task run LOO-13 --stack-on LOO-12   # new Task forked from LOO-12's branch
lf sync LOO-12                         # stack an existing Task on LOO-12 from its worktree
lf sync main                           # detach LOO-13 and deliver it independently on main
```

```text
$ lf sync LOO-12
Stacked LOO-13 on LOO-12; PR #1972 now targets jack/loo-12-retry-budget
Merging origin/jack/loo-12-retry-budget...
Synced onto origin/jack/loo-12-retry-budget.
```

- `lf sync` records the stack parent, retargets the child PR's base to the
  parent branch, and carries the child cleanly through the parent's updates and
  squash merge without replaying parent commits.
- Moving a stacked Task to a different parent (`lf sync LOO-14`) or detaching to
  `main` (`lf sync main`) removes inherited parent commits and keeps only the
  child's own work, preserving the Task, branch, and PR identity.
- A stack names a Task, not one of its PRs. When LOO-12's PR closes without
  merging and LOO-12 opens another, the next `lf sync` in LOO-13 follows it and
  records the new PR; landing and `lf pr publish` follow the same way, and a
  new PR that has already merged carries the child onto the default branch.
  When LOO-12 has no PR left to follow, sync stops and names both ways forward:

  ```text
  $ lf sync
  stack parent LOO-12's PR #1971 closed without merging; `lf sync LOO-12` restacks this Task on its branch, `lf sync main` detaches it
  ```
- Always record stacks with `lf task run --stack-on`, `lf task checkout --stack-on`,
  or `lf sync <ID>`, not manual `git merge` or `gh pr edit --base`. If a PR's
  base disagrees with the recorded stack, `lf pr publish` leaves the base
  untouched and prints the command to reconcile either side.
- If the parent has unpublished local commits, stacking bases on
  `origin/<branch>` and reports how many local commits were left out; run
  `lf commit` in the parent checkout to include them.

## Releases

```bash
lf repo release check                     # has anything merged since the last tag?
lf repo release run patch                 # bump, release notes, PR, build, tag, publish
lf repo release run minor --target cli    # scoped to one target's area and tag prefix
lf repo release status                    # where the current release stands
```

`lf repo release run` bumps version manifests, writes release notes, lands a
release PR, builds the exact merged commit, and tags it only after the build
and publisher succeed. If interrupted, rerunning resumes the same version
instead of bumping again.

Manage regressions and the `stable` release marker:

```bash
lf repo release regress v0.15.3 "Sessions lose their name"  # holds stable below v0.15.3
lf repo release issues                                      # open regressions
lf repo release promote --dry-run                           # preview moving stable
lf repo release promote                                     # move stable now
```

Declare per-target build and publish commands in `.lf/config.yaml` (see
[Releases](config.md#releases) for all fields):

```yaml
# .lf/config.yaml
release:
  targets:
    cli:
      area: [packages/cli/]
      tag_prefix: cli/
      verify: [scripts/check-release cli]
      prepare: [scripts/prepare-release cli {version}]
      workflow: .github/workflows/release-cli.yml
      completion: github-release
```

## Machines

### Local server vs. execution Machines

`lf server status` inspects the local client server (used by Desktop and held
conversations); `lf install` updates it. Machine commands choose **where work
runs**: your laptop, an always-on SSH box, a pool of boxes, or an on-demand
rental. See [Connect clients](server.md) for server lifecycle and phone access.

### SSH machines, pools, and on-demand rentals

```bash
lf machine add mini                              # register an SSH host; offers to install lf
lf machine login codex mini                      # approve here; mini keeps its own login
lf --machine mini task list                      # run any lf command on mini
lf task move LOO-12 --machine mini               # move a Task, its Session, and scratch/ notes to mini
lf --wave product set machine mini               # default new Tasks in `product` to mini
lf machine hub mini                              # exchange this Machine's plan with mini, live
```

`--machine` runs the entire command on the target host in its saved repository.
`lf open` is the exception: it always opens here and attaches to the
conversation on the other Machine
([Open a Task that runs on another Machine](workspaces.md#open-a-task-that-runs-on-another-machine)).
A Task that runs on mini needs no `--machine` to inspect or edit:
`lf task status`, `lf task files`, `file`, `changes`, `diff` and `save` read
and write mini's checkout, and Desktop and the phone read its files, changes,
shells and Sessions from mini through your local server. Moving a Task carries
its untracked `scratch/` notes into the target worktree alongside its Session
(leaving `git status` clean and nothing extra on `origin`); a fresh checkout on
a Machine the Task never moved to does not have those notes. `lf machine remove mini` forgets the connection without stopping work running
there. Machines that clone the same repository share its plan through Git; a
hub makes that take seconds. See
[Share the plan](work.md#share-the-plan-with-your-team).

Group owned machines into a pool and fall back to on-demand rentals when none
are free:

```bash
lf pool add lab && lf machine add jack@mini --pool lab
lf ondemand add code --provider daytona --vcpus 4 --memory-gb 8 --max 2 --max-usd-per-hour 0.40
lf ondemand add modal --provider modal --vcpus 8 --memory-gb 16 --max 2 --max-usd-per-hour 1
lf ondemand add gpu --provider runpod --vcpus 8 --memory-gb 32 --gpu A40 --max 1 --max-usd-per-hour 1
lf task run LOO-570 --pool lab --rent modal --quote   # preview placement, burst ceiling, and max cost
lf task run LOO-570 --pool lab --rent modal           # use a free lab machine, else rent one
lf --wave infrastructure set machine.capacity modal   # Wave Tasks rent from `modal`
lf machine end modal-1                                # copy records home and return early
```

```text
$ lf task run LOO-570 --rent modal --quote
would rent 8 vCPU 16 GB burst on modal at $0.95184/h ceiling, ≤ $3.80736 until 18:40; runs nothing

$ lf machine end modal-1
Returned modal-1 (2 sessions copied; ceiling estimate $0.24)
```

- **Supported rental providers:** Daytona (`DAYTONA_API_KEY`), Modal
  (`MODAL_TOKEN_ID`/`MODAL_TOKEN_SECRET` or `~/.modal.toml`), RunPod
  (`RUNPOD_API_KEY`), and AWS (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`,
  `AWS_REGION`). Pass keys via `doppler run -- lf …`.
- **Options:** `--gpu` requests a GPU (RunPod, AWS, Modal); `--spot` rents
  interruptible capacity (AWS, RunPod); `--reserved` (Modal only) pins the CPU
  and memory floor to `--vcpus` and `--memory-gb` instead of bursting.
- **Modal burst sizing and cost estimates:** By default, Modal sandboxes start
  at Modal's minimum floor (`0.125` physical core, `128 MiB`) and burst up to
  `--vcpus` and `--memory-gb`, so charges follow usage above that floor.
  Pass `--reserved` to pin floor equal to ceiling. Quotes, hourly limits,
  dollar caps, and timeouts still price the full ceiling; uptime-derived cost
  in `lf ondemand list` and `lf machine end` is labeled as a ceiling estimate.
  In rental JSON, `ceiling_estimate_usd` gives that estimate. Rentals created
  before Modal limits were recorded keep their original `cost_usd`.
- A rental claims the Task once its repository is ready. If the launch connection
  drops, repeat the placement command. It checks the recorded Machine and reports
  a Graph that already started. Plain `lf task run` advances that Graph.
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
  Use `lf machine forward <label>` to refresh named files on a live rental.
  See [Rentals](subscriptions.md#rentals) and [Per-run secrets](subscriptions.md#per-run-secrets).
- Your Machine collects rental Session history while its server runs. After a
  sandbox disappears, `lf session list` names the origin (`from modal-1`) and
  says why the rental could not start a Session, when it could not.
  Search the collected text with `lf session history search <text> --task <id>`.
  Read the last collected transcript with `lf session history show <id> --transcript`
  and its token and cost totals with `lf session usage --session <id>`.
- Task rentals start with the Task's local `scratch/` notes and return 15
  minutes after their last Task finishes. Give-back makes a final copy of
  Session history and `scratch/` notes back into your local worktree. Unpushed
  work or uncopied notes block return unless you pass `--force`, including when
  SSH cannot reach a sandbox that is still running. If a preempted rental ends
  before copying back, notes written since the last copy are lost and the step
  reruns.
- If the provider already ended the sandbox, `lf machine end modal-1` settles it
  without `--force` and brings its Tasks back to your Machine. Ended rentals
  leave `lf machine list` and `lf machine status`; `lf machine status modal-1`
  and `lf ondemand list` still show them.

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

For any other recurring job, such as settling landings with Desktop closed
(`lf pr reconcile`) or running a daily `wave-operate` or release, use your OS
scheduler. On Linux, crontab works directly; on macOS, use a LaunchAgent in
`~/Library/LaunchAgents` whenever the job needs Keychain credentials or runs an
agent.

## Authentication

```bash
lf machine login codex mini          # Codex's own sign-in, on mini
lf machine login linear --chrome-profile Work
lf machine logins mini
```

Claude Code and Codex own their native logins and credential refresh;
`lf machine login` runs them where they are used and signs in GitHub, Linear,
Asana, Doppler and OpenCode. See [Native authentication](subscriptions.md).

## Reference

| Command | What it does |
|---|---|
| `lf land [--wait-and-fix]` | Enable auto-merge; with `--wait-and-fix`, watch and repair CI until merged |
| `lf pr publish` / `open` / `submit` / `arm` / `abandon` | PR lifecycle at each commitment level |
| `lf scratch clear` | Untrack branch-added files under `scratch/` from an older branch while keeping them on disk |
| `lf pr reconcile` | Settle recorded landings once; recover a Task's missing PR |
| `lf task auto on\|off [ISSUE]` | Turn [auto](orchestration.md#auto) on and run the Task to merge / off: wait at the next interactive or merging step |
| `lf repo ci [--since 7d]` | Report CI failures and automated repairs |
| `lf repo release run\|check\|status\|regress\|promote` | End-to-end releases and stable promotion |
| `lf commit`, `lf sync [TASK\|BRANCH]`, `lf wt …` | Git operations with Task and stack awareness |
| `lf machine …`, `lf pool …`, `lf ondemand …` | SSH machines, pools, and cloud rentals |
| `lf machine login\|logins\|logout` | What each Machine is signed in to |
| `lf server status`, `lf server diagnostics`, `lf install` | Local client server, runtime counters, and updates |

Full flags: [`lf pr`](lf-reference.md#lf-pr), [`lf repo`](lf-reference.md#lf-repo),
[`lf wt`](lf-reference.md#lf-wt), [`lf machine`](lf-reference.md#lf-machine).

Next: [Surfaces](surfaces.md): Loopflow Desktop, Rex, cmux, Herdr, tmux, and
building your own UI.
