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
lf work create --parent <area> --title "add passkeys"   # file a Task
pbpaste | lf work create --parent <area>                # title on line 1, notes below
lf work run INF-123                                   # place worktree, start Graph, return once running
lf work run INF-124 --stack-on INF-123                # dependent Task on INF-123's branch
lf sync INF-123                                       # stack the current Task on INF-123
lf work report INF-123 "took the smaller approach"    # post progress (not treated as a steer)
lf work status INF-123 --json                         # read its recorded state
lf work wait INF-123 --until terminal                 # block until done or abandoned
```

**Delegation rule:** only delegate a strict subset that can finish
independently as its own PR. Never delegate the entire problem or the single
blocker in front of you; resolve that inline.

**Children:** pass `--parent <ID>` on `lf work create` (or `lf work update <ID>
--parent <parent|none>`) to attach or detach a child Task; plain `lf work
create` always files top-level work. A child lives under its parent Task and
inherits its parent's settings, memory, and tracker links. The parent's interactive conversations
conduct its direct children: they hear when a child stops at an interactive
step, a run of it fails or stops, its PR merges, or it is completed or
abandoned. Acting on that notice is in scope. Steers saved for a child are not
delivered to its parent.

**Stacking rule:** always use `lf work run --stack-on <ID>` or `lf sync <ID>`
(and `lf sync main` to detach). Never `git merge` another Task's branch or run
`gh pr edit --base` directly, because `lf` tracks the stack relationship for
squash-merge survival.

## Run a headless child agent

For focused work inside the current checkout (no separate PR needed):

```bash
lf list                                               # see available Skills and Graphs
lf -b -a codex research 'how does src/sync.rs retry? report; edit nothing'
```

`lf -b` runs headless in the current checkout, prints the result, and exits.
Unlike a harness's built-in subagent, it can run a different harness or model,
records a Session, and attributes cost to the current Task. Redirect a running
child with a steer:

```bash
lf session list --headless                            # find the child's Session ID
lf steer SESSION 'skip the vendored code'             # read after its next tool call
```

## Steer and interrupt

```bash
lf steer INF-123 "keep the public API"                # every Session on the Task (syncs to tracker)
lf steer SESSION "skip the vendored code"             # one Session
lf --work parser steer "tokenizer first"              # Sessions under parser
lf --repo . steer "hold merges"                       # every Session in the repository
lf session steers SESSION --json                      # deliveries and reasons for waiting
lf work interrupt INF-123                             # stop its running Graph; stay in Working
lf work pause INF-123                                 # hold the Graph and keep its conversation open
lf work unpause INF-123 --run                         # lift pause and continue from the interrupted step
```

Running Sessions read steers after a tool call or on their next turn. Idle
work sessions wake automatically, and steering an idle chat directly
(`lf steer SESSION`) wakes it in its terminal while `lf server` is running.
Wave and repository steers wait for a chat's next turn. The line `lf steer`
prints is available in `delivery.sentence` with `--json`. It gives counts
when three or more Sessions are reached. `delivery.sessions` has every
Session's line. `lf session steers SESSION --json` has a `waiting` field
that explains why the Session's pending steers are waiting. Its value is
`null` when there are none. A steer naming a stopped interactive Session
starts it in a held terminal. A Task steer also starts its stopped primary conversation,
including while the Graph is [paused](work.md#pause-a-task). If the harness
is missing or has no login here, `lf session steers SESSION` and
`lf session list` show why. The next steer queues another start.

A paused Task refuses `lf work run` and `lf work auto on` until
`lf work unpause INF-123`.
Use `lf -b steer SESSION TEXT` to run a stopped conversation’s turn here. Use `lf work report` for progress notes so they are not
delivered back as steers.

A stopped or crashed Graph stays as history and never resumes. Read
`lf work status INF-123 --json` and `lf graph show <RUN_ID> --json`, then
continue remaining steps with `lf work run INF-123`.

## Ship

Working notes live in the directory named by the context manifest's `scratch`
field. Git ignores new files there, so agents can commit the project changes
and publish the branch while keeping their notes with the checkout.

Pick the verb by who merges and whether the branch is synced:

```bash
lf publish           # push, create or update a ready PR targeting the stack parent; no sync
lf submit            # sync, publish the exact head, mark ready for a person to merge
lf land              # sync, arm exact-head auto-merge, watch CI and run ci-fix until merged
lf land --no-wait    # arm the exact head and return; nothing watches
```

Use `gh` directly for inspecting or editing the PR itself (`gh pr view`,
`gh pr checks`, `gh run view --log-failed`, `gh pr edit --add-reviewer`,
`gh pr ready --undo`, `gh pr close`). Reserve `gh pr view --web` for when
someone asks to open it in a browser.

## Observe (`--json` and `--subscribe`)

Every read surface returns structured JSON, and works remotely with
`lf --machine <id>`:

```bash
lf work list --named --json                           # named areas
lf work status <area> --json                          # links, children, subtree spend, and execution
lf work list --json                            # open Work with their parent IDs
lf work status INF-123 --json                         # one Task, its Sessions, Graph runs, and thread
lf memory list --json                                 # active memory entries
lf memory search "retry" --json                       # search memory across the repository
lf session list --json --select id,title,state        # select specific fields only
lf session transcript SESSION --json                  # bounded recent turns; --before and --more page older text
lf session history --work INF-123 --json              # chronological turns and outcomes
lf session history show SESSION --instructions --json # why each instruction/skill was included
lf session usage --work INF-123 --json                # token and cost breakdown
lf session usage --weekly --json                      # weekly context cost and turn latency
lf graph list --runs --state current --json           # OS-confirmed live Graph runs
```

Add `--subscribe` to `lf work list`, `lf work status`, `lf memory list`, `lf session list`, `lf session history`,
`lf session transcript`, or `lf repo tracker` for live NDJSON updates until stdin closes.

Use `lf server status` for local client server health, `lf desktop` for Desktop
pane automation, and `lf --machine <id>` to run any command on a remote
Machine. See [Telemetry](telemetry.md) and [Surfaces](surfaces.md) for full
schemas.

## The owners

Each repository has one Work tree. Every descendant inherits briefs,
settings, memory, and the nearest tracker Project link along its parent
chain. A Work can have its own checkout and PR history with one current PR.
`lf work run` and `lf work auto on` advance its captured Graph. Independent
Graph launches keep their own position.

LfSession keeps a continuable conversation, whether interactive or headless,
and records the lf attached to it and the agent it runs: pid, OS start time and
exit. A Graph run is one lf process and the steps it starts; the run and each
step record their own pid, start, end, exit code and error. No table records lf
commands themselves: one an agent issues is a tool call in its transcript.
Alive means the OS still has the recorded pid with the recorded start time.
Provider turns and retries remain history inside the conversation; they do not
create another generic execution object.

A recorded pid grants neither process-control authority nor permission to move
a Graph cursor. Each attachment starts a new agent with a fresh token, which
fences out the old writer; the conversation keeps its identity.
Passive observation acquires no claim. See the [contract and cutover status](dev/reference-cutover.md#cutover-status)
for the remaining reader, wire and lifecycle conversion.

## The contract

Loopflow launches receive a small launcher contract: work in the supplied
checkout, follow the requested tools and repository conventions, and answer in
the current Session. Standalone native skills retain their own guidance.

The Work model and its commands are in that text, so every launch carries
them. Association supplies context and ownership; the selected skill or Graph supplies
the procedure. Keep repeatable instructions with that skill and repository rules
in its agent guide.

## Memory and cleanup

- **Work memory** records notes on any Work. Use
  `lf memory` to add, read, search, edit, promote, and retire notes.

  ```bash
  lf memory add --work billing "Round line items before summing taxes."
  lf memory list --json                     # active notes across the repository or for selected Work
  lf memory show mem_4d8b --json            # full entry by ID or unique prefix
  lf memory promote mem_9a1c --json         # move up the chain, keeping ID and source
  lf memory retire mem_9a1c --json          # stop future inclusion in reads and launches
  ```

  Target resolution defaults to the current Task checkout or Session owner,
  then the repository. Select a different scope with `--work` or `--repository`.
  `lf memory list --json` identifies `selected` and each entry's `owner` by
  `WorkId` (`"repo_…"`, a Wave UUID, or `"task_…"`).
  `selected` is null for a repository-wide list.
  `lf memory show --json` uses the same ID for `owner`, as does `work` in
  `lf session list --json`. Entries sync across Machines
  through any configured hub on both trackerless and Linear/Asana repositories
  (run `lf work sync` to exchange now). See [Memory](work.md#memory).
- **Deleting Tasks:** `lf work delete ISSUE` cancels unfinished placed work or
  cleans completed delivery before removing the tracker issue (safe to retry;
  blocked by live runs or dirty checkouts).
- **Ownership safety:** automated commit, PR, and completion commands fail
  closed if Linear moved an issue to another Project, leaving the checkout
  intact for inspection.

Next: [Configuration](config.md) · [`lf` reference](lf-reference.md).
