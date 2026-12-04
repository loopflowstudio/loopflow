---
requires: an area whose core design is settled
produces: a smaller codebase with the same valued behavior, and the list of what was kept and why
---
Delete what the area no longer needs, function by function.

This assumes the core shape is right — if core data structures or APIs are wrong, stop and say so (`reduce` comes first; polishing code a redesign will replace is wasted).

Read `.lf/scratch/` first. Take the named area (or widen from recent PRs to the cohesive subsystem, or the Wave's area / whole repo) and open by naming it.

## Method

1. **Name what the project values** (reuse `reduce`'s list if present; otherwise list the core behaviors vs questionable ones). "Is this called?" is too weak — dead-weight features can still have callers and tests.
2. **Build the worklist mechanically** in `.lf/scratch/` (keep the script and table): every function, method, type, field, parameter, and command in the area with its production and test-only callers. Flag anything uncalled in production, test-only, forwarded by a no-op wrapper, duplicated, unused field, or parameter every caller passes identically.
3. **Decide each flag:** delete, inline, merge, or keep. Keeping carries the burden — every kept item needs a one-line reason (valued behavior, documented API, framework entry point, reader for existing data, test hook). A worklist where everything ends "keep" hasn't been done.
4. **Ask only what only a person knows** (whether anyone uses a provider, command, or mode); hold those and delete the rest — along with its tests and docs — without asking.
5. **Check thoroughly:** run tests plus scripts, examples, and checks that import code in the area.
6. **Commit & measure:** land cohesive cuts together (a whole subsystem or flag family per run, stopping with the worklist updated when context gets heavy). Report lines before/after, the biggest deletions, what was kept and why, and anything left because it's risky. If it grew, it isn't done.
