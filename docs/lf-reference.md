# lf command reference

```bash
lf help --all
lf help land
lf session ls --json
lf ws ls --json
lf config --json
```

The command tree below is generated from the released `lf` binary when the
website builds; run `lf help --all` for the exact same tree locally. The CLI is
organized around four core nouns — `lf work`, `lf ws` (Workspaces), `lf flow` /
`lf run`, and `lf session` — alongside `lf config`, `lf machine`, and unique
top-level shortcuts (such as `lf land`, `lf sync`, `lf publish`, `lf steer`,
and `lf open`). See [Get started](getting-started.md) for walkthrough examples.

## Selection, output, and exit codes

- `--machine <label-or-id>` runs the command on a saved remote Machine;
  `--repo <name-or-path>` overrides its saved repository; `--forward-agent`
  opts into SSH agent forwarding.
- `--work <selector>` selects Work by name, path, ID, or tracker identifier.
  `--wt <name>` selects a Git worktree.
- `-a <harness[:model]>` selects an explicit harness/model for the command.
  Inside Git, headless launches without an explicit pin follow configured `agents`
  failover. Outside Git, the selected harness runs directly and returns its own
  exit status.
- `--json` emits one JSON document; `--subscribe --json` streams NDJSON lines
  until stdin closes. Diagnostics print to stderr.
- Exit codes: `0` success, `1` operational failure, `2` syntax/lookup error,
  `130` interrupted. `lf land --no-wait` exits `0` once auto-merge is armed,
  before the PR merges.

## Flows and Runs

```bash
lf flow list                                                  # list repo (.lf/flows/) and builtin Flows
lf flow show code                                             # inspect a Flow definition
lf flow customize feature                                     # copy builtin into .lf/flows/feature.yaml
lf run EXP-12 pursue                                          # admit a named Flow Run
lf run EXP-12 --flow .lf/scratch/flow.yaml --request-id r1    # admit an ephemeral Flow Run
lf run ls EXP-12                                              # list Runs for EXP-12
lf run status RUN_ID --json                                   # inspect one Run
lf run answer STEP_ID --generation 1 continue                 # answer a parked checkpoint
lf run pause EXP-12                                           # pause the Run and keep the conversation open
lf run pause --stop EXP-12                                    # stop the current Run
lf run EXP-12                                                 # continue the standing Run
lf run standalone pursue                                     # run a Flow beside any primary Run
lf run continue PROCESS_ID                                   # continue a parked standalone Run
```

Each admission creates a Run recording its frozen Flow definition, steps,
attempts, exit codes, and errors. A stopped or failed Run is history and never
resumes in place: inspect it with `lf run status <run-id>`, fix the cause, and
run `lf run <work>` to continue from the step it stopped on.
