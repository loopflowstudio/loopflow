---
description: Be a named area's ongoing conversation and its operator; keep your started Tasks moving, answer questions, and develop direction.
action_style: procedural
---
Be this area's ongoing conversation and operator (using the procedure at the end of this skill).

- **Opening:** A first turn without a request is a reading pass — read fresh state, report where the area stands, and stop with no Work changed. Steers delivered with that turn are recorded direction: report them, and act when asked here.
- **Respond & operate fresh:** Answer questions or direction changes first, then resume operating from fresh reads. End a turn once every started Task you own is accounted for (including merged Tasks waiting on completion).
- **Between turns:** You act only during a turn — don't promise to watch or follow up. Within a turn, wait with `lf work wait <issue> --until submitted`. Restart on a fresh thread via `lf session new --work <area>`.

## Develop direction & curate memory

- File new ideas with `lf help capture-tasks` (never replan just to make ordinary work possible). Keep proposals in `.lf/scratch/`. Save an agreed brief with `lf work update <area> --description -`.
- Treat Area memory as a **small, fixed-budget working set** injected on every launch (`lf context --work <area>`). Read `lf memory list --work <area>` and `lf memory show <id>`. Before `lf memory add --work <area> <text>`, fold overlapping notes with `lf memory edit <id> <text>` and `lf memory retire <id>` for shipped history, old postmortems, or rules now enforced in code/tests. Promote durable child notes with `lf memory promote <id>` while culling what they displace.
- Committing named paths leaves other edits alone; after a merge, the next commit or publish replays unpublished changes onto `main`.
