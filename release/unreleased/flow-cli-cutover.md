## Move repository Flows to `.lf/flows/`

Use `lf flow ls` to see which directory Loopflow reads. While `.lf/graphs/`
exists, it takes precedence over `.lf/flows/` and customization is disabled.
Check for stale, ignored copies in `.lf/flows/` before migrating. In manabot
and fantasia, delete the old `.lf/flows/build.yaml` and remove its entry in
`.git/info/exclude` so it neither shadows the builtin nor keeps a new Flow out
of Git. Remove the empty target directory, then run
`git mv .lf/graphs .lf/flows` when the Machines using that checkout have upgraded.

Use `- flow: name` to compose a Flow. Use `- checkpoint` for a stop, or
`- checkpoint: label` for a named stop. To replace `- interactive: explore`,
write `- explore` followed by `- checkpoint`. The stop itself does not run
the Skill. Legacy spellings remain readable for the cutover.

Stored Runs captured with legacy interactive steps convert when the store
upgrades, while historical Run records keep their original step numbers. A Task
that was waiting at an interactive step (for example `explore`) reads
`Stopped at explore` and is omitted from `lf ready` because that step has not
run yet; run `lf run WORK` to run `explore` once and stop at the checkpoint
after it for review.

The Loopflow repository's context and trace area now lives in
`.lf/wave/context/`. At cutover, rename the live Work with
`lf work update flow --name context` and rename the corresponding tracker project.

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together to protocol revision 36; older clients receive `incompatible`.

Use `lf run WORK` to start or continue a Run and `lf run show RUN_ID` to read
it. `lf task reply` and `lf work reply` are removed; only `lf work run` and
`lf machine run` remain as hidden spellings—update scripts using them before
they are removed. Run `lf ready` and use the `lf run` command it prints for
each waiting checkpoint: `lf run <label> --generation <N>` (or
`lf run <step_id> --generation <N>` when local generations collide) on this
Machine, and `lf run <run_id>@<N>` on another Machine. When a peer's legacy
history has more than one checkpoint at that generation, `lf run` refuses and
prints `lf run <STEP_ID> --generation <N> --work <WORK>`; include
`--work <WORK>` whenever addressing a remote step ID directly from
`lf run show`.

For a one-off Flow, write a scratch YAML file and start it with
`lf run WORK --flow .lf/scratch/flow.yaml`. The Run captures the compiled
definition, so retry and recovery do not depend on the scratch file.
The Flow-driven queue is available in the CLI. This cutover does not switch
the app inboxes or add push notifications.

## Switch Workspace commands and list parsing

Use `lf worktree create NAME` for a standalone Workspace or
`lf worktree create --work WORK` for existing Work. `lf worktree path NAME` prints a path
without changing directories or adopting a checkout. Use `lf worktree rm NAME` to
remove a Workspace.

`lf worktree ls --json` returns an object with a `workspaces` array. Each row has an
`id` and a nullable `work_id`. It lists live managed Workspaces across this
Machine, not raw Git worktrees in one repository. Update scripts parsing the
old bare array even if they still invoke `lf wt list --json`.

## Read Work and attach Sessions

`lf work show WORK --json` now returns the `work.show` contract. The saved
Work is in `work`, its parent is in `work.parent_id`, and its thread is in
`comments`. The nullable `execution` field shows what this Machine observes
locally. Use `lf machine state --json` for execution across Machines and
`lf run show RUN_ID --json` for steps, including stored exit codes and errors. The spend
breakdown is the `spend` field in `work show`.

Use `lf session show ID --json` in place of `lf session card ID --json`.
Without `--json`, the new command summarizes the Session in plain text.
Use `lf session resume`, `lf session ls`, and `lf session restart --on` for the
other Session commands.

Replace `lf work tree --root WORK_ID --json` with
`lf work ls --all --work WORK_ID --json` for the saved planning tree (`WorkList`:
`{ "works": [...], "revisions": {...} }`, matching `work.ls`). Clients that
include ended nodes use the server's `work.ls` operation with
`include_ended: true`. `lf work ls` switches output shape by repository
context:

- Inside a Git checkout without `--all`, `lf work ls --json` returns the
  repository inventory array with planning fields under `task`, `execution`
  matching the Work entry in `lf machine state --json`, the last shared
  publication in `pr`, and a local hold in `held`. The previous roadmap-only
  fields are no longer part of the inventory. A claim on another Machine is
  visible in `runs_on` without implying its Run was observed. Search and
  inventory filters (`--named`, `--attended`, `--state`, `--project`,
  `--closed`, and query) apply here. `--state` and inventory-row JSON
  `lifecycle` retire `active` and `moving` in favor of the canonical Run-state
  words (`waiting`, `working`, `stopped`, `idle`, `unstarted`, plus closed
  `done` and `abandoned`; `null` when open Work runs on another Machine)—update
  scripts using `--state active|moving` or switching on `lifecycle == "active"`
  / `"moving"`.
- With `--all` or outside Git, `lf work ls --json` returns `WorkList` and
  rejects search and inventory filters.

The `lf wave` command is gone. Use `lf work ls --named` (inside a Git checkout
without `--all`), `lf work show WORK`, and `lf machine hub sync`. For scheduled
jobs, check the Work's destination with
`lf --work WORK config explain machine.tasks --json`. The effective `value`
is the Machine ID or `null` if no Machine is configured. The layers still
show the declared alias. This is a placement preference, not a Task claim.

## Inspect routing with `lf config`

Bare `lf config` opens the Skill routing and spend matrix. With piped output
it prints a table. Use `lf config --json` for routes and rollup usage, and
`lf config show` for the previous `lf config settings` output. The old
`settings` spelling remains a hidden alias.
