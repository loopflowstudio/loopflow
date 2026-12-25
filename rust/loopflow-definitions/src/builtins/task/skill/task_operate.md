---
description: Move a Task through its Flow until it's done or stuck, asking for judgment inline when interactive.
requires: a Task, or the current checkout's Task
produces: a finished Task, or exactly what it is waiting on and the command to open its Session
action_style: procedural
---
Move the Task as far forward as its Flow allows, following the lifecycle invariants in `LOOPFLOW.md`.

- A paused Task stays quiet (report its saved step and `lf run <issue>`).
- An unowned Task is read/discuss only — never launch or ship it.
- Never start a second Flow run when the primary Run is running or liveness is unknown.

## Method

1. **Read fresh state:** `lf work show <issue> --json` for the brief and Work ID, `lf machine state --json` on the Machine that runs it, and `lf run show <run-id>` for its steps. Read the design and `.lf/scratch/`. If the Task is missing or ambiguous, ask (headless: stop).
2. **Inspect position:** read what any stopped Flow already finished before launching only what remains:
   ```bash
   lf run <issue>                 # continue or rerun stopped work
   lf run <issue> --from <step>   # jump back or forward
   lf run <issue> <graph>         # switch graph
   ```
   Scratch history never approves a design or skips a review.
3. **Advance & stay with it:** read a failed step's log, fix the cause if you can, and relaunch with `--reason '<what changed>'` only when something changed. For an idle, unarmed PR, `lf machine resync <issue> --json` runs one background check immediately and can push a verified merge. If it returns `needs_judgment`, surface the choice. Once decided, run `lf sync --manual`, resolve and stage the conflicts, then run `lf sync --continue` and `lf commit` to push. Reread status after each action until done or genuinely blocked.
4. **Complete merged work:** once merged with no live Flow and the outcome holds, run `lf work complete <issue>` and reread status.

## Finish

Say plainly where the Task stands, what you changed (if anything), and what someone can do next or what's blocking it — no boilerplate headers. Link the Task via `lf open --work <issue> --link --format markdown` (run `lf open '<url>'` only when asked).
