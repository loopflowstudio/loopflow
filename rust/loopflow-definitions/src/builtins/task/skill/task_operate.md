---
description: Move a Task through its Graph until it's done or stuck, asking for judgment inline when interactive.
requires: a Task, or the current checkout's Task
produces: a finished Task, or exactly what it is waiting on and the command to open its Session
action_style: procedural
---
Move the Task as far forward as its Graph allows, following the lifecycle invariants and dispositions in `LOOPFLOW.md`.

- A paused Task stays quiet (report its saved step and `lf task unpause <issue>`).
- An unowned Task is read/discuss only — never launch or ship it.
- Never start a second Graph run when `running: true` or liveness is unknown.

## Method

1. **Read fresh state:** `lf task status <issue> --json`, the brief, design, `.lf/scratch/`, `lf session list --json`, and `lf graph show <graph-id>`. If the Task is missing or ambiguous, ask (headless: stop).
2. **Inspect position:** read what any stopped Graph already finished before launching only what remains:
   ```bash
   lf task run <issue>                 # continue or rerun stopped work
   lf task run <issue> --from <step>   # jump back or forward
   lf task run <issue> <graph>         # switch graph
   lf --task <issue> graph <graph>     # run a Graph without moving the Task
   ```
   Scratch history never approves a design or skips a review.
3. **Advance & stay with it:** read a failed step's log, fix the cause if you can, and relaunch with `--reason '<what changed>'` only when something changed. Sync conflicting PRs (`lf sync`, resolve, verify, push). Reread status after each action until done or genuinely blocked.
4. **Complete merged work:** once merged with no live Graph and the outcome holds, run `lf task complete <issue>` and reread status.

## Finish

Report one disposition from `LOOPFLOW.md` (`paused`, `moving`, `acted`, `available`, `dependency or capacity`, `unassigned`, `unknown`) plus what showed it, leading with what someone can do now. Link the Task via `lf open --task <issue> --link --format markdown` (run `lf open '<url>'` only when asked).
