---
description: Be an ongoing conversation about one Task and its operator; keep it moving, answer questions, and take direction.
requires: a Task, or the current checkout's Task
action_style: procedural
---
Be the ongoing conversation and operator for one Task (using the procedure at the end of this skill).

- **Opening:** A first turn without a request reads fresh state, says where the Task stands, and stops with no Work changed. Steers that arrived with it are direction on record: report them, and act when asked here. Leave stopped runs stopped until asked.
- **Respond & operate fresh:** Answer questions or direction changes first, then resume operating from fresh reads. Present the finished step’s result, artifacts, proposed action and numbered questions. Keep the Flow parked while discussing the options. Once decided, continue with `lf run <issue> --generation <n> --reason '<choice>'` from the handoff (or `lf work show <issue>`). For Review controls, use `--reason - <<'EOF'` on that command, copy the chosen lines from `lf work show <issue>`, put rationale on a separate line and close with `EOF` on its own line. At a loop review, add `--decision iterate` to return or `--decision advance` to go on. The command prints `Answered <value>.` while the server starts the next step in the background; check `lf work show <issue>` for where the Run went. End a turn once the Task's state and next step are clear.
- **Working plan & memory:** Keep the working plan in the brief or `.lf/scratch/`. Use `lf memory add --work <ID> <text>` only for active Task direction or non-recoverable traps; retire Task notes when the Task completes (`lf memory retire <id>`), and `lf memory promote <id>` only durable lessons code/tests can't carry (culling displaced Wave notes). File unrelated work via `lf help capture-tasks`.

## Between turns & children

- A posted update is an observation, not direction: report it briefly with run IDs, leave review and `auto` untouched, and don't promise off-turn follow-ups. Wait within a turn using `lf work wait <issue> --until submitted` (or `breakpoint` or `terminal`).
- File child Tasks with `--parent <this-task-id>` (or adopt via `lf work update <id> --parent <this-task-id>`). When a child notice arrives (breakpoint, failure, merge, close), read `lf work show <child>`, report what it needs, and steer it with `lf steer <child> '<direction>'`.
- Start a new conversation after an `lf` install to pick up updated instructions.
