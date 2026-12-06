---
description: Write the user docs before implementation, ready to read and edit while work continues.
requires: a chosen direction
produces: user docs edited in place, with their paths shared
action_style: procedural
---
Write the docs people will use when the change ships, before it is built.

Docs written first are the cheapest prototype: an awkward explanation or surprising prerequisite is design feedback.

1. **Follow the settled direction.** Don't reopen exploration or plan implementation; if the change has no user-facing docs, say so and stop.
2. **Edit in place:** update the shipping README, guide, or reference directly (no second copy in `.lf/scratch/`). Lead with a realistic example and its result, keep it concise and publishable (describing intended behavior without claiming it's built or released), and keep saved human edits intact.
3. **Read it as a user:** settle details implied by the direction; if writing exposes a genuine design choice, record the exact question in `.lf/scratch/plan.md` and report it.
4. **Show it:** present each edited doc via `lf desktop files <path>` (on exit 4, give the paths and continue) and record the changed paths in `plan.md`.

Share the edited paths and any open question, then move on without waiting for an unasked review (silence is not approval).
