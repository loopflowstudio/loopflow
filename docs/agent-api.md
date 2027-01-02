# The Agent API

`lf` is both the CLI humans use and the API agents call to launch, steer, and
observe other agents. There is no separate SDK: every command is the same
binary, every read supports `--json` (and `--subscribe --json` for live
streams), and every agent Loopflow launches receives the operating contract
(`LOOPFLOW.md`) and default principles/voice (`SOUL.md`) automatically. Put a
`SOUL.md` in `~/.lf/SOUL.md`, a repository root, or `.lf/SOUL.md` to replace
the builtin (or add `extends: builtin` in YAML frontmatter to extend it).

## Teach an external coding agent to drive `lf`

If you run Claude Code, Codex, OpenCode, Pi, or Antigravity directly outside `lf`, install
the Loopflow skill once:

```bash
npx skills add loopflowstudio/loopflow --skill loopflow -g
```

An external harness acts on your behalf as a Loopflow **User**, the same caller
kind as the Mac app. The skill teaches it to inspect status, start Sessions
you ask for, and work with the Tasks you name.

A Loopflow-launched Wave or Task agent is an internal participant. It receives
`LOOPFLOW.md` automatically and coordinates through Work observations recorded
by Loopflow.

## Delegate work as Tasks

```bash
lf work create --parent <area> --title "add passkeys"            # file a Task
pbpaste | lf work create --parent <area>                         # title on line 1, notes below
lf run INF-123                                                   # place Workspace, admit Flow, return once running
lf run INF-124 --stack-on INF-123                                # dependent Task on INF-123's branch
lf run INF-123 --flow .lf/scratch/custom-flow.yaml --request-id r1  # admit an ephemeral Flow for one Run
lf sync INF-123                                                  # stack the current Task on INF-123
lf work show INF-123 --json                                      # read its saved brief, active run_id, and comments
lf work wait INF-123 --until terminal                            # block until done or abandoned
```

**Delegation rule:** only delegate a strict subset that can finish
independently as its own PR. Never delegate the entire problem or the single
blocker in front of you; resolve that inline.

**Children:** pass `--parent <ID>` on `lf work create` (or `lf work update <ID>
--parent <parent|none>`) to attach or detach a child Task; plain `lf work
create` always files top-level work. The parent's interactive conversations
conduct its direct children: when a child is unattended (`attended: false`) on
this Machine under an attended parent with a live Session, its checkpoints route
to that parent Session via a single notice steer without starting or waking the
child's own Session (and attending the child with `lf attend <ID>` redirects any
waiting checkpoint to the person). The parent also hears when a child's run
fails or stops, its PR merges, or it is completed or abandoned. Acting on that
notice is in scope.
Steers saved for a child are not delivered to its parent, and pre-Run
`lf steer <child>` persists for the child's next Run step without booting a
child Session.

**Stacking rule:** always use `lf run --stack-on <ID>`, `lf worktree create --work <ID> --stack-on <ID>`,
or `lf sync <ID>` (and `lf sync main` to detach). Never `git merge` another
Task's branch or run `gh pr edit --base` directly, because `lf` tracks the
stack relationship for squash-merge survival.

## Run a headless child agent

For focused work inside the current Workspace (no separate PR needed):

```bash
lf skill ls                                           # see available Skills (`lf flow ls` for Flows, `lf help --docs` for guides)
lf -b -a codex research 'how does src/sync.rs retry? report; edit nothing'
```

`lf -b` runs headless in the current Workspace, prints the result, and exits.
Unlike a harness's built-in subagent, it can run a different harness or model,
records a Session, and attributes cost to the current Task. Redirect a running
child with a steer:

```bash
lf session ls --headless                              # find the child's Session ID
lf steer SESSION 'skip the vendored code'             # read after its next tool call
```

## Steer and interrupt

```bash
lf steer INF-123 "keep the public API"                # other Sessions on the Task (syncs to tracker)
lf steer SESSION "skip the vendored code"             # one Session
lf --work parser steer "tokenizer first"              # Sessions under parser
lf session steers SESSION --json                      # deliveries and reasons for waiting
lf session steers SESSION --source STEER_ID           # complete JSON for one steer from the store
lf run pause RUN_ID --stop                            # stop its running Flow; stay in Working
lf run pause RUN_ID                                   # hold the Run and keep its conversation open
lf run INF-123                                        # continue from the saved position
lf ready --json                                       # list checkpoints waiting across Machines
lf run INF-123 --generation 1 --json                  # continue only that checkpoint stop, once
```

Running Sessions read steers after a tool call or on their next turn.
With `lf server` running, `lf steer SESSION` wakes an idle conversation in
its terminal or starts a stopped interactive Session in a held terminal.
Area and repository steers wake idle work sessions and wait for a chat's
next turn. With `lf steer --json`, `delivery.sentence` holds the printed
summary, including counts for three or more Sessions. `delivery.sessions`
has each Session's line. In `lf session steers SESSION --json`, `waiting`
explains pending delivery and is `null` when nothing is pending. Hook
deliveries write no steer files into the checkout and cite
`lf session steers SESSION --source STEER_ID` when an excerpt is truncated.

`lf steer INF-123` saves direction for the Task's running or future Run steps.
When run from inside a Session (via `LF_AGENT_CALLER`), `lf` excludes the
sending Session from delivery, wakes, `delivery.sessions`, and
`lf session steers` so a Task conversation steering a worker—or a worker
steering the Task—does not echo back to itself. Sent outside a Session,
`lf steer INF-123` reaches every eligible Session on the Task. Explicit
Session steers (`lf steer SESSION "…"`) still deliver to the named Session,
including itself, and Area/repository steers are unchanged.

It also wakes an idle primary conversation if the Task is attended
(`lf attend INF-123`) and `auto` is off. Starting a stopped conversation
requires the same conditions and no live Run. These rules also apply while the
Run is [paused](work.md#pause-a-task). If the harness is missing or has no
login here, `lf session steers SESSION` and `lf session ls` show why.
The next eligible steer queues another start.

Once pause cleanup settles, `lf run` lifts the pause hold.
Use `lf -b steer SESSION TEXT` (optionally with `-a <harness>`) to run a
stopped conversation’s turn here. If the provider never saved history, the
new thread gets the original request (if any) followed by your message.

Find the current Run ID at `execution.primary_run.id` in
`lf work show INF-123 --json`. Inspect each step's `session_id`, `exit_code`,
and `error` with `lf run show <RUN_ID> --json`. Retry from the stopped step
with `lf run <RUN_ID>` for any Flow or `lf run INF-123` for the primary Run.

## Ship

Working notes live in the directory named by the context manifest's `scratch`
field. Git ignores new files there, so agents can commit the project changes
and publish the branch while keeping their notes with the checkout.

Pick the verb by who merges and whether the branch is synced:

```bash
lf publish           # push, create or update a ready PR targeting the stack parent; no sync
lf submit            # sync, publish the exact head, mark ready for a person to merge
lf land              # sync, arm exact-head auto-merge, watch CI and repair failures until merged
lf land --no-wait    # arm the exact head and return without starting a watcher
```

If your own `lf land` hands repair back to your Session, it exits non-zero
and prints the failed head and checks. Verify the failure, fix it in this
checkout, run the relevant checks, then run `lf commit` and **`lf land` again**
to resume watching the same landing. The queued steer covers background
commands whose exit you might miss.

If a separate watcher sends your Session a repair steer, verify and fix the
current head, then run `lf commit` and `lf land --no-wait`. That watcher
continues on the repaired head. While another Run holds the checkout, `lf work show` reports
the blocking Process and the elapsed wait.

Use `gh` directly for inspecting or editing the PR itself (`gh pr view`,
`gh pr checks`, `gh run view --log-failed`, `gh pr edit --add-reviewer`,
`gh pr ready --undo`, `gh pr close`). Reserve `gh pr view --web` for when
someone asks to open it in a browser.

## Observe (`--json` and `--subscribe`)

Every read surface emits concise plain text by default and structured JSON with
`--json`, and works remotely with `lf --machine <machine>`:

```bash
lf work ls --all --work <work-id> --depth 1 --json    # scoped My Work planning tree (`WorkList`)
lf work ls --named --json                             # named areas
lf work show <area> --json                            # saved brief, lineage, settings, spend, and local execution
lf work ls --json                                     # open Work with their parent IDs
lf work show INF-123 --json                           # one Work, saved comments, and local execution
lf usage INF-123 --json                               # cross-Machine Hub rollup spend across INF-123 and its descendants
lf worktree ls --json                                 # managed worktrees on this Machine
lf config --json                                      # Skill→Agent routes and rollup usage matrix
lf memory ls --json                                   # active memory entries
lf memory budget --work INF-123 --json                # active memory and scratch against budgets
lf memory search "retry" --json                       # search memory across the repository
lf session ls --json --select id,title,state          # select specific fields only
lf session ls --finished --work INF-123 --json        # newest-first finished Sessions
lf session show SESSION --json                        # live, dormant, finished, or copied Session summary (`SessionCard`)
lf session show SESSION --instructions --json         # why each instruction/skill was included
lf session transcript SESSION --json                  # bounded recent turns; --before and --more page older text
lf usage INF-123 --days 30 --json                     # local-Machine token and cost breakdown
lf usage --weekly --json                              # weekly context cost and turn latency
lf run ls --work INF-123 --json                       # active and recent Runs for INF-123
lf run show RUN_ID --json                             # steps with session_id, exit_code, and error
lf machine state --json                               # execution across Machines
lf ready --json                                       # Waiting Work and provider waits across Machines
```

Both Machine commands return `FleetState` (`{ "machines": […], "set_aside": … }`).
Each entry requires `machine`, `label`, and `reading`. An unnamed Machine has
`"label": null`. Check `reading.kind` before reading `reading.value`.
When every Machine has a live or cached reading, `set_aside` is
`{ "state": "known", "repositories": […] }`.
If any Machine is unread, it is `{ "state": "unknown", "sentence": "…" }`.
`lf ready` filters execution to Waiting Work and leaves `set_aside` unchanged.

Add `--subscribe` to `lf work ls`, `lf work show`,
`lf memory ls`, `lf session ls`, `lf session transcript`,
`lf machine state`, `lf ready`, or `lf repo tracker` for live NDJSON
updates until stdin closes.

Use `lf server status` for local client server health, and `lf --machine <machine>` to run any command on a remote
Machine. See [Telemetry](telemetry.md) and [Surfaces](surfaces.md) for full
schemas.

## The owners

Each repository has one Work tree. Every descendant inherits briefs,
settings, memory, and the nearest tracker Project link along its parent
chain. A Work can have its own Workspace and PR history with one current PR.
`lf run` advances its captured Flow (use `lf work update <WORK> --auto on|off`
to set or hold automatic continuation and merge). Independent
Runs keep their own position.

LfSession keeps a continuable conversation, whether interactive or headless,
and records the lf attached to it and the agent it runs: pid, OS start time and
exit. A Flow Run is one lf process and the steps it starts; the run and each
step record their own pid, start, end, exit code and error. No table records lf
commands themselves: one an agent issues is a tool call in its transcript.
Alive means the OS still has the recorded pid with the recorded start time.
Provider turns and retries remain history inside the conversation; they do not
create another generic execution object.

A recorded pid grants neither process-control authority nor permission to move
a Flow cursor. Each attachment starts a new agent with a fresh token, which
fences out the old writer; the conversation keeps its identity.
Passive observation acquires no claim. See the [contract and cutover status](dev/reference-cutover.md#cutover-status)
for the remaining reader, wire and lifecycle conversion.

## The contract

Loopflow launches receive a small launcher contract: work in the supplied
checkout, follow the requested tools and repository conventions, and answer in
the current Session. Standalone native skills retain their own guidance.

The Work model and its commands are in that text, so every launch carries
them. Association supplies context and ownership; the selected skill or Flow supplies
the procedure. Keep repeatable instructions with that skill and repository rules
in its agent guide.

## Memory and cleanup

- **Work memory** records notes on any Work. Use
  `lf memory` to add, read, search, edit, promote, and retire notes.

  ```bash
  lf memory add --work billing "Round line items before summing taxes."
  lf memory ls --json                       # active notes across the repository or for selected Work
  lf memory show mem_4d8b --json            # full entry by ID or unique prefix
  lf memory promote mem_9a1c --json         # move up the chain, keeping ID and source
  lf memory retire mem_9a1c --json          # stop future inclusion in reads and launches
  ```

  Target resolution defaults to the current Task checkout or Session owner,
  then the repository. Select a different scope with `--work` or `--repository`.
  `lf memory ls --json` identifies `selected` and each entry's `owner` by
  `WorkId` (`"repo_…"`, a Wave UUID, or `"task_…"`).
  `selected` is null for a repository-wide list.
  `lf memory show --json` uses the same ID for `owner`, as does `work` in
  `lf session ls --json`. Entries sync across Machines
  through any configured hub on both trackerless and Linear/Asana repositories
  (run `lf machine hub sync` to exchange now). See [Memory](work.md#memory).
- **[Abandoning Work](work.md#end-work):** `lf abandon <WORK>` cancels Work
  and attempts to close open PRs and remove the checkout, branches, and scratch
  backup. Save unpushed commits first. Pass `--children rehome|abandon` for
  open children and `--force` to discard uncommitted changes.
- **Ownership safety:** automated commit, PR, and completion commands fail
  closed if Linear moved an issue to another Project, leaving the checkout
  intact for inspection.

Next: [Configuration](config.md) · [`lf` reference](lf-reference.md).
