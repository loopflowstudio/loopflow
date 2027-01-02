# lf command reference

```bash
lf help --all                                  # complete public command tree
lf help --docs                                 # list embedded guides (`lf help <topic>` reads one)
lf help land                                   # help for one command, Skill, Flow, or guide
lf work ls                                     # open Work in this repo (`--all` or outside Git shows My Work)
lf session show <session-id>                   # concise summary for a live, dormant, or finished Session
lf --machine mini work ls --json               # run any lf command on a saved remote Machine
```

The command tree below is generated from the released `lf` binary when the
website builds; run `lf help --all` for the exact same tree locally (or
`lf help --all --json` for the machine-readable schema). The CLI is organized
around core nouns — `lf work`, `lf worktree` (`wt`), `lf ws` (current-checkout
delivery), `lf flow` / `lf run`, and `lf session` — alongside `lf skill`,
`lf usage`, `lf memory`, `lf page`, `lf config`, `lf machine`, `lf repo`,
`lf server`, `lf self`, and unique top-level shortcuts (`lf ready`,
`lf attend`, `lf unattend`, `lf abandon`, `lf complete`, `lf commit`, `lf sync`,
`lf publish`, `lf submit`, `lf land`, `lf resume`, `lf restart`,
`lf steer`, `lf open`, `lf login`, `lf logout`, `lf doctor`, `lf prune`).
Every collection noun uses `ls` with `--work <selector>` to filter by Work.
Internal plumbing commands stay hidden from `lf help` output. See
[Get started](getting-started.md) for walkthrough examples.

## Root flags, output, and exit codes

`lf` accepts 13 root flags across three groups:

- **Select:**
  - `--work <selector>` selects Work by name, path, ID, or tracker identifier.
  - `--ws <name>` selects a managed Git worktree by name.
  - `--cwd <path>` runs from the given directory.
  - `--machine <machine>` runs the command on a saved Machine (label or ID).
- **Launch:**
  - `-a, --agent <harness[:model]>` selects an explicit harness/model for the command.
    Inside Git, headless launches without an explicit pin follow configured `agents`
    failover. Outside Git, the selected harness runs directly and returns its own
    exit status.
  - `-b, --batch` runs headless and exits when finished; `-i, --interactive` runs interactively.
  - `--yolo` skips vendor permission prompts for this launch.
  - `--docs <paths>` attaches extra files, globs, or directories to a launch.
  - `-c, --clipboard` appends clipboard contents to a launch.
- **Inspect:**
  - `--json` can go before or after the command and emits one JSON document
    matching the facts in plain text. Commands without JSON output reject it
    unless `--explain` is set.
    `--subscribe --json` streams NDJSON lines until stdin closes. Diagnostics print to stderr.
  - `--explain` previews the resolved Machine, repository, checkout, Work area,
    Work, and Session without launching.
  - `-v, --verbose` prints context accounting and diagnostic logs.

Exit codes: `0` success, `1` operational failure, `2` syntax/lookup error,
`3` held or blocked (waiting on a person), `130` interrupted.
`lf land --no-wait` exits `0` once auto-merge is armed, before the PR merges.
`lf land` exits `3` when [three checks report the same repair startup failure
or manual removal](ops.md#land-and-repair-ci-automatically).

## Remote execution (`--machine`)

```bash
lf --machine mini work ls                                   # run in mini's saved repository
lf --machine mini -b run API-12                             # run a Task on mini
lf machine add mini --forward-agent                         # opt in at add time: mini gets this Machine's SSH agent
lf config set --global forward.agent '[mini]'               # or list an existing Machine
lf --machine mini session show session_675c                 # inspect a Session resident on mini
```

`lf --machine <machine> <cmd…>` is the boundary for running a command on a
saved Machine; the root flag selects the Machine and the command keeps its own
flags. SSH agent forwarding is off unless `forward.agent` lists the Machine
(by label or ID; `lf machine add --forward-agent` records its durable ID).
Work-addressed commands (such as `lf run`, `lf steer`,
and `lf open`) still route to their owning Machine automatically without
`--machine`. `lf work move --to` (with `--machine` as an alias) and
`lf open --machine` name a destination or Session Machine, not where the
command runs. `lf work show` reads the synced plan and local execution on
the answering Machine. For remote-owned Work the plain output points to
`lf --machine <machine> work show <id>`. Targeting the local Machine executes locally.
`lf resume` attaches where the Session lives (locally or over SSH) and never
silently moves Work across Machines; move Work explicitly with
`lf work move <id> --to <machine>`. Any other Work command aimed at a
Machine that does not own the Work refuses and points to `lf work move`.

## Discovery, Skills, and Flows

```bash
lf help --docs                                       # list embedded guides
lf help orchestration                                # read an embedded guide (use --docs to disambiguate)
lf help work --docs                                  # read the Work guide instead of `lf work` command help
lf skill ls                                          # list repository, personal, and builtin Skills
lf skill show qa                                     # inspect resolved source and instructions
lf skill customize qa [--full]                       # extend (or copy with --full) into .lf/skills/
lf skill run qa "focus on retries"                   # run a Skill explicitly (bare `lf qa` also works)
lf flow ls                                           # list Flows with delivery tags (`publishes`, `lands`)
lf flow show code                                    # inspect a Flow definition
lf flow customize feature                            # copy builtin into .lf/flows/feature.yaml
lf flow run code                                     # run a Flow explicitly (bare `lf code` also works)
```

`lf skill` and `lf flow` share the exact same four verbs (`ls`, `show`,
`customize`, `run`); bare `lf <name> [message]` still runs any Skill or Flow
directly. `lf flow ls` marks Flows that publish or land (`workflow.delivery` is
`"publish"`, `"land"`, or `null` in `--json`).

## Unified `[TARGET]` and cross-cutting commands

```bash
lf open LOO-12 --tab                                 # Work selector, Session ID, or loopflow:// URL
lf open session_4ab --machine code-1 --tab           # Session on another Machine
lf open --host rex --scope loopflow/platform         # one named session for `all`, `<repo>`, or `<repo>/<wave>`
lf resume LOO-12                                     # attach where the Session lives (no silent moves)
lf steer session_675c "keep the retry budget at 3"   # direct a Work or Session
lf steer LOO-12 -                                    # read direction or Review page replies from stdin
lf usage LOO-12                                      # cross-Machine Hub spend rollup for LOO-12
lf usage LOO-12 --context                            # step context breakdown by source
lf usage session_675c                                # native turns for one Session
lf memory budget --work LOO-12                       # active memory and scratch against authoring budgets
lf page show .lf/scratch/ship-review.html            # open a compiled review page in your browser
```

`lf open`, `lf resume`, `lf steer`, and `lf usage` share one positional
`[TARGET]` resolver: `loopflow://` URL first, then recorded Session or provider
conversation ID, then Work selector.

## Worktrees (`lf worktree` / `lf wt`) vs. delivery (`lf ws`)

```bash
lf worktree create spike                             # local managed Git worktree under ~/.lf/workspaces/
lf wt create --work EXP-12 --stack-on EXP-11         # place a local checkout for Work stacked on EXP-11
lf worktree ls                                       # list managed worktrees on this Machine
lf worktree path spike                               # print the worktree's path
lf worktree rm spike                                 # remove a managed worktree
lf worktree prune --dry-run                          # preview worktree cleanup and see which Sessions hold checkouts
lf commit -m "retry budget"                          # `lf ws commit` — current-checkout delivery
lf sync                                              # `lf ws sync` — merge main or stack parent
lf publish                                           # `lf ws publish`
lf submit                                            # `lf ws submit`
lf land                                              # `lf ws land`
```

`lf worktree` (alias `lf wt`) owns local worktree management. `lf ws` holds
only current-checkout delivery (`commit`, `sync`, `publish`, `submit`, `land`),
all five of which elide to top level.

## Runs and read parity

```bash
lf run EXP-12 pursue                                          # admit a named Flow Run (`lf run start EXP-12 pursue`)
lf run EXP-12 --flow .lf/scratch/flow.yaml --request-id r1    # admit an ephemeral Flow Run
lf run ls --work EXP-12 --current                             # list Runs for EXP-12 (`--limit N`, `--after ID`)
lf run show RUN_ID                                            # inspect one Run, including checkpoint IDs, generations, and answers
lf run show RUN_ID --json                                     # same Run and step fields as JSON
lf run EXP-12 --generation 1                                  # continue only the checkpoint stop you reviewed
lf run EXP-12 --generation 1 --reason -                       # answer Review page controls from stdin and continue in one command
lf run RUN_ID@1 --decision iterate --reason "Try B"           # choose a loop's next move at that stop with direction
lf run STEP_ID --generation 1 [--work EXP-12]                 # answer one exact checkpoint step (`--work` routes to another Machine)
lf run pause RUN_ID                                           # hold the Run and keep the conversation open
lf run pause RUN_ID --stop                                    # stop the current Run so another can start
lf run EXP-12                                                 # continue or retry the primary Run
lf run RUN_ID                                                 # retry a failed or interrupted Run (primary or standalone)
lf flow run pursue                                            # run a standalone Flow in this checkout (bare `lf pursue` also works)
```

Read commands print concise plain text by default. Use `--json` for structured output.

- `lf work ls` prints the repository Work tree inside Git (honoring `--depth`)
  and prints the saved `My Work` tree with `--all` or outside Git (no `git init`
  needed). Plain trees show Work selectors beside titles. Inside a checkout,
  filter attended Work with `--attended`. After `lf repo --bind`,
  [earlier Tasks](work.md#earlier-tasks-after-rebinding) appear under their
  original repository ID.
  In the saved tree, plain output lists repositories the fleet has set aside
  under `Set aside (N)` with each Machine's reasons. If a Machine has no live
  or cached reading, the full tree stays visible and the footer names the
  Machine. Use `--json` or `--subscribe` for the complete `WorkList` without
  waiting on peers.
- `lf work show <work>` includes active local execution (`execution`, including
  current `run_id`, Workspace, PR, and `session_id`) in both plain text and
  `--json`, and distinguishes remote-owned Work from unstarted local Work. For
  waiting checkpoints, plain output adds the `lf run` command and any open
  [Review page controls](orchestration.md#answer-review-page-controls)
  to pass with `--reason - <<'EOF'`.
- `lf work review <work> [--limit N] [--after WORK_ID] [--json]` lists
  [review pages and landed work](work.md#review-pages-and-landed-work) across
  the subtree. The answering Machine (`--machine`) supplies live pages from
  bound Workspaces and unbound Workspaces hosting Sessions listed in the
  subtree. Merged PRs include retained pages after pruning and synced
  follow-ups or reverts.
- `lf work review <landed-work> --page <path> [--json]` reads the retained
  HTML from the same Machine using the path listed under the landed PR.
- `lf work review <landed-work> --pr [--json]` reads the PR summary and merge
  details, consulting GitHub on demand if the local body is missing. Both
  [detail reads](work.md#review-pages-and-landed-work) honor `--machine`.
- `lf session ls --finished [--limit N] [--since D]` pages newest-first
  finished Sessions; `lf session show <id>` prints a plain summary for live,
  dormant, finished, and copied Sessions (`SessionCard` with `--json`, plus
  `--final`, `--input`, `--context`, `--instructions`), and
  `lf session transcript <id>` reads bounded recent turns for both local and
  collected Sessions (`--before`, `--more`, `--subscribe`).
- `lf run show <run-id>` surfaces each step's `session_id`, `exit_code`, and
  `error`, plus the step ID, generation, and recorded answer for each checkpoint.
  With `--json`, read `id`, `stop.generation`, and `stop.answer` on the checkpoint
  step. An unanswered step has a null `stop.answer`.

Each admission creates a Run recording its frozen Flow definition, steps,
attempts, exit codes, and errors. `RUN_ID@N` addresses generation N in one
Run. `WORK --generation N` (or `--generation N` inside a Task checkout) checks
all primary Runs of that Work on the Machine, including replaced Runs. If
history is unavailable or the generation matches several checkpoints, the
command stops. For a duplicate with a waiting step, the error gives the
[exact reply command](orchestration.md#where-a-person-takes-part).

Inspect a stopped Run with `lf run show <run-id>`. Fix the cause, then use
`lf run <run-id>` to [retry from the stopped step](orchestration.md#failure-and-retries).
For a primary Run you can also use `lf run <work>` or jump with
`lf run <work> --from <step>`. Pass `--reason <TEXT|->` to include reply text
or Review page control lines when answering a checkpoint (including `@N` and
`--generation`) or steering a retry; `--reason -` reads from stdin and rejects
empty or whitespace-only input. `@N`, `--generation`, and `--decision` apply
only to waiting checkpoints (`--generation` and `@N` do not combine with
`--from` or `-b`).

To control automatic checkpoint continuation and merge, use
`lf work update <work> --auto on|off [--reason TEXT]` (`--auto on` writes the
mark without starting a Run; `--auto off` disarms any auto-merge armed on GitHub
and requires taking a checkpoint yourself before merging — without one, the Run
waits before `land` until `--auto on` or `lf run <work> --from <checkpoint>`.
`lf run pause <run-id>` disarms auto-merge without writing an auto-off mark).

## Waiting inbox (`lf ready`) and Machines (`lf machine`)

```console
$ lf ready
mini
  API-12 (attended): ship-review is waiting for your answer.
    inspect: lf work show API-12
    page: .lf/scratch/ship-review.html
    lf run run_8f2a@1
```

`lf ready` groups your checkpoints, blocked landings, and failed queued completions by Machine label.
Each checkpoint includes an inspection hint, a page path if present, and a
reply command. Use `lf --machine <label> work show <ID>` to inspect controls
on another Machine.
Local replies use `<work> --generation <n>` or the step ID if that number is
ambiguous. Remote replies use `<run-id>@<n>`. Pass `--json` or
`--subscribe --json` for `FleetState` (`machines` filtered to waiting Work,
plus the fleet's unfiltered `set_aside` conclusion).

```bash
lf machine ls                                # saved Machines, defaults (including unregistered), held Tasks, and `(this machine)`
lf machine ls --check [mini]                 # probe reachability and installed `lf` version over SSH
lf machine update mini                       # install this build on an added Machine
lf machine add mini --label build-box        # rename a saved label in place (no SSH needed)
lf machine add user@host --label mini --forward-agent  # offer this build if lf is missing
lf machine rm mini                           # forget a saved Machine without touching remote work
lf machine hub [mini | sync | --clear]       # inspect, set, or exchange plans with your hub
lf machine auth login codex mini             # sign a Machine in (shortcut: `lf login`)
lf machine auth logout codex mini            # sign out (shortcut: `lf logout`)
lf machine auth ls [mini]                    # check provider logins on a Machine
lf machine auth forward modal-1 --work LOO-12  # refresh configured `forward.files` on a live Machine
lf machine state [--subscribe --json]        # Work, Workspaces and Sessions across Machines. JSON includes set_aside.
lf machine doctor [--plan|--retention]       # health audit, planning check, or provider transcript retention (shortcut: `lf doctor`)
lf machine doctor --disk [--json]            # read-only Loopflow disk accounting and prune preview
lf machine doctor --prune [--json]           # reclaim expired Loopflow history, Home files, and abandoned worktrees
lf machine pool …                            # manage owned Machine pools
lf machine ondemand [… | end <label> [--force]] # manage on-demand rentals; return clean ones or `--force` discard
```

To share this Machine's display name in teammate ownership entries, declare
`machine.public` in personal config (`lf config set machine.public laptop --global`;
unset with `lf config unset machine.public --global`).

## Server, config, and repo

Open Work in Loopflow Desktop with `lf open --work <WORK> --host desktop`.
Use the **Companion** pane (**Brief**, **Changes**, **Files**, **Workflow**,
**Review**) beside the conversation, press **⌘J** for a workspace **Shell**, or
press **⌘K** for the Command Palette.
Configure the Machine's repository selection with
`lf config get|set|unset repositories --global` and `repo_root`.

```bash
lf server status                             # local server readiness (JSON)
lf server status --diagnostics [--json]      # live server threads, SQLite opens, spawns, and held facts
lf server hold | resume                      # hold a Machine for read-only store verification, or resume normal service
lf server restart [--json]                   # replace local server and refresh its login-shell snapshot (JSON)
lf server mobile [--status | --off]          # configure private phone access over Tailscale
lf config                                    # interactive Skill→Agent routing & spend matrix
lf config show|get|set|unset|explain|catalog|user
lf repo [--bind <ID> | --relocate <ID>]      # inspect or bind this checkout's repository identity
lf repo path|tracker|ci                      # checkout path, hub/tracker status, and CI repair summary
lf repo survival [--since D] [--ref REF]     # merged-PR line survival at 7/30/90d, fates, and per-Flow medians
lf repo tracker connect [<PROVIDER>] [<TEAM> | --create <NAME> --key <KEY>]  # connect Linear or Asana (--create is Linear-only)
lf repo reconcile --db <COPY> --peer-db <PEER> --from <ID> --to <ID> [--backup <PATH>] [--dry-run]
                  [--preserve-spoke-abandonment <WORK_ID> | --reoffer-spoke-fields <HUB_BACKUP> [--confirm-spoke-cancellation <WORK_ID>]]
```

`lf repo` and repository-scoped commands such as `lf work create` refuse to
register temporary checkouts in persistent stores. For experiments, use a
[temporary `LF_HOME`](troubleshooting.md#temporary-directory-checkout-refused).

`lf repo reconcile` requires offline copies with shared non-root Work IDs.
It refuses the current Machine's store and prints plain text only.
After each hub move, preview `--reoffer-spoke-fields` on the spoke with the
repaired hub as `--peer-db`. Confirm each cancellation by full Work ID.
Use fresh backup paths and finish all checks before the first exchange.
See [Reconcile diverged repository IDs](work.md#reconcile-diverged-repository-ids)
for the preview, verification and rollback procedure.
