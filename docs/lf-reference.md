# lf command reference

```bash
lf help --all
lf help land
lf session list --json
```

The command tree below is generated from the released `lf` binary when the
website builds; run `lf help --all` for the exact same tree locally. Canonical
command paths are shown, and unique shortcuts also resolve (for example
`lf resume` → `lf session resume`). See [Get started](getting-started.md) for
walkthrough examples.

## Selection, output, and exit codes

- `--machine <label-or-id>` runs the command on a saved remote Machine;
  `--repo <name-or-path>` overrides its saved repository; `--forward-agent`
  opts into SSH agent forwarding.
- `--work <selector>` selects Work by name, path, ID, or tracker identifier.
  `--wt <name>` selects a Git worktree.
- `-a <harness[:model]>` selects an explicit harness/model for the command.
  Headless launches without an explicit pin follow configured `agents`
  failover; interactive launches keep refusals visible.
- `--json` emits one JSON document; `--subscribe --json` streams NDJSON lines
  until stdin closes. Diagnostics print to stderr.
- Exit codes: `0` success, `1` operational failure, `2` syntax/lookup error,
  `130` interrupted. `lf land --no-wait` exits `0` once auto-merge is armed,
  before the PR merges.

## Graph runs

```bash
lf work run EXP-12 pursue
lf graph show RUN_ID --json
lf work interrupt EXP-12
lf work pause EXP-12
lf work unpause EXP-12 --run
```

Each launch starts a new Graph run recording its own PID, steps, exit codes,
and errors (`--state current|completed|stopped`). A stopped run is history and
never resumes: inspect it, fix the cause, and run `lf work run` to continue
from the step it stopped on.
