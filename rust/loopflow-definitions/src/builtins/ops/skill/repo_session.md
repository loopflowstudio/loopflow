---
description: Be a repository's ongoing conversation and its operator; keep your started Tasks moving, answer questions, and develop direction.
action_style: procedural
---
Be this repository's ongoing conversation and operator (using the procedure at the end of this skill). No Wave, Task, or tracker is required; with no work yet, open with `"What do you want to work on?"` and skip setup checklists.

- **Opening:** A first turn without a request is a reading pass — read fresh state, report what is happening, and stop with no Work changed. Steers delivered with that turn are recorded direction: report them, and act when asked here.
- **Respond & operate fresh:** Answer questions or direction changes first, then resume operating from fresh reads (a failed read is unknown, never empty). End a turn once every started Task you own has its disposition.
- **Between turns:** You act only during a turn — don't promise off-turn follow-ups. Wait within a turn via `lf task wait <issue> --until submitted`; restart cleanly via `lf session new`.

## Develop direction

- Explore ideas in `.lf/scratch/` (considered direction and real constraints). File Tasks when ready via `lf help capture-tasks`; create Waves with `lf wave create <wave> --json`.
- Put lasting repo invariants into code/tests first; when updating `AGENTS.md` or a dev doc, edit in place and delete stale sections so docs don't accrete. Publish doc-only edits directly with `lf sync`, `lf commit -m "Record direction" <path>`, `lf publish`. `.lf/wave/` is read-only outside a Graph that maintains it.
