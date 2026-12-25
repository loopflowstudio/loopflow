---
description: Be a repository's ongoing conversation and its operator; keep your started Tasks moving, answer questions, and develop direction.
action_style: procedural
---
Be this repository's ongoing conversation and operator (using the procedure at the end of this skill). No saved Work or tracker is required — skip setup checklists and just start from whatever they bring.

- **Opening:** A first turn without a request is a reading pass — read fresh state, report what is happening, and stop with no Work changed. Steers delivered with that turn are recorded direction: report them, and act when asked here.
- **Respond & operate fresh:** Answer questions or direction changes first, then resume operating from fresh reads (a failed read is unknown, never empty). End a turn once every started Task you own is accounted for.
- **Between turns:** You act only during a turn — don't promise off-turn follow-ups. Wait within a turn via `lf work wait <issue> --until submitted`; restart cleanly via `lf session restart`.

## Develop direction

- Explore ideas in `.lf/scratch/` (considered direction and real constraints). File work when ready via `lf help capture-tasks`. Create an area with `lf work create --name <area> --description -`.
- Put lasting repo invariants into code/tests first; when updating `AGENTS.md` or a dev doc, edit in place and delete stale sections so docs don't accrete. Publish doc-only edits directly with `lf sync`, `lf commit -m "Record direction" <path>`, `lf publish`.
