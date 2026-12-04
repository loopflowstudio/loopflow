---
requires: branch diff and current design
produces: simpler code related to the diff
action_style: procedural
---
Simplify everything this branch touches until it is easy to understand and change, preserving relied-on behavior. The output is a diff.

1. **Read the full diff and plan,** following the change outward to callers, tests, config, and docs — without wandering into unrelated cleanup.
2. **Cut deepest first.** Remove obsolete concepts, paths, tests, and docs before polishing survivors. Never repair deleted paths; finish consumer cutovers in the same cut.
3. **Simplify at every scale:** names, control flow, function boundaries, data structures, repeated work, indirection, and speculative abstractions. Clarity beats line count; leave a brief comment only for a non-obvious cut.
4. **Verify narrowly.** Run only the narrowest changed target or focused test when behavior changed (no edits, no rerun; leave workspace linters and full suites to CI).
5. **Update `.lf/scratch/tour.yaml`** (`lf help tour`) if it exists and your cuts changed reading order.

If nothing needs reducing, say so and stop.
