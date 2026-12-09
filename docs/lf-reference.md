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
around four core nouns — `lf work`, `lf ws` (Workspaces), `lf flow` / `lf run`,
and `lf session` — alongside `lf skill`, `lf config`, `lf machine`,
and unique top-level shortcuts (such as `lf land`, `lf sync`, `lf publish`,
`lf steer`, and `lf open`). Every owner noun uses `ls` to list items. Internal
plumbing commands stay hidden from `lf help` output. See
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
`130` interrupted. `lf land --no-wait` exits `0` once auto-merge is armed,
before the PR merges.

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
Work-addressed commands (such as `lf run`, `lf steer`, `lf run answer --work`,
and `lf open --work`) still route to their owning Machine automatically without
`--machine`. `lf work move --machine` and `lf open --machine` keep their own
`--machine`: they name a destination, not where the command runs. `lf work show` instead reads the synced plan and local execution on
the answering Machine. For remote-owned Work the plain output points to
`lf --machine <machine> work show <id>`. Targeting the local Machine executes locally.
`lf --machine <machine> session resume <id>` moves the Session and its Task to
`<machine>` first, then resumes there. Any other Work command aimed at a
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
lf flow ls                                           # list repository (.lf/flows/) and builtin Flows
lf flow show code                                    # inspect a Flow definition
lf flow customize feature                            # copy builtin into .lf/flows/feature.yaml
lf flow run code                                     # run a Flow explicitly (bare `lf code` also works)
```

`lf skill` and `lf flow` share the exact same four verbs (`ls`, `show`,
`customize`, `run`); bare `lf <name> [message]` still runs any Skill or Flow
directly.

## Runs and read parity

```bash
lf run EXP-12 pursue                                          # admit a named Flow Run
lf run EXP-12 --flow .lf/scratch/flow.yaml --request-id r1    # admit an ephemeral Flow Run
lf run ls EXP-12                                              # list Runs for EXP-12
lf run show RUN_ID                                            # inspect one Run, including step session_id, exit_code, and error (`status` also works)
lf run show RUN_ID --json                                     # same Run and step failure fields as JSON
lf run answer STEP_ID --generation 1 continue [--work EXP-12] # answer a parked checkpoint
lf run pause EXP-12                                           # pause the Run and keep the conversation open
lf run pause --stop EXP-12                                    # stop the current Run
lf run EXP-12                                                 # continue the primary Run
lf run standalone pursue                                      # run a Flow beside any primary Run
lf run continue PROCESS_ID                                    # continue a parked standalone Run
```

Read commands print concise plain text by default and carry the same facts in `--json`:

- `lf work ls` prints the repository Work tree inside Git (honoring `--depth`)
  and prints the saved `My Work` tree with `--all` or outside Git (no `git init`
  needed; `--json` returns `WorkList`). Plain trees show Work selectors beside
  titles.
- `lf work show <work>` includes active local execution (`execution`) in both
  plain text and `--json`, and distinguishes remote-owned Work from unstarted
  local Work.
- `lf session show <id>` prints a plain summary for live, dormant, and
  finished Sessions (or `SessionCard` with `--json`).
- `lf run show <run-id>` (and `lf run status <run-id>`) surfaces each step's
  `session_id`, `exit_code`, and `error` in both plain text and `--json`.

Each admission creates a Run recording its frozen Flow definition, steps,
attempts, exit codes, and errors. A stopped or failed Run is history and never
resumes in place: inspect it with `lf run show <run-id>`, fix the cause, and
run `lf run <work>` to continue from the step it stopped on.
