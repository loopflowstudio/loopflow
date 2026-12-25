---
requires: a large implemented change on this branch
produces: multiple shippable PRs
action_style: procedural
---
Break a large working change into shippable parts, each an honest, substantial diff that lands on its own.

This is the remedial path (additive work should split at plan time). Read the design and `git diff main --stat` to separate independent ideas from one divisible idea.

## Choose honest seams

- Three meaty PRs beat ten confetti ones; if the parts only make sense together, ship it whole.
- Each slice leaves `main` shippable (builds, tests pass, no half-changed behavior) and deletes what it replaces in the same diff.
- No staging scaffolding (flags, shims, adapters, `v2_` copies) — a seam that needs a shim is the wrong seam. Dead code ahead of its wiring is fine only if marked intentional and wired right behind it.

## Mechanics

1. Order slices foundation first and save the original branch with `lf commit` (keep the source until every change has a home; move existing code rather than rewriting it).
2. Without a Task, use `lf worktree create` per branch; inside a Task, give each outcome its own Task (reusing matches). Start independent slices from `main`; stack dependent ones with `lf checkout <child> --stack-on <parent> --design <path>`.
3. Give each child its own design excerpt (scope, dependencies, acceptance check) — never copy the whole plan with a "current slice" marker.
4. Verify each slice on its own branch, then `lf publish` each (children don't wait for parents to merge; `lf sync` retargets them). Close a superseded original PR only after all its code and outcomes live in the new PRs.
