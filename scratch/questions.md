# Open choices (LOO-1229)

Taken headless with the concept review's recommendation; ship-review decides.

1. **Carrier for notes.** Chosen: notes ride the `Move` and the rental launch/copy. Alternatives: a `refs/lf/scratch/<branch>` side ref on origin (notes on any checkout, survives preempted rentals, but a ref namespace on every GitHub remote while LOO-1187 removes Git-ref exchange), or wait for LOO-1187's hub. Partly irreversible either way: `Move` gains a wire field.
2. **What skips the CI matrix once notes leave the tree.** Chosen: draft PRs skip; `lf pr publish` leaves a draft, submit/arm/land mark ready. Alternative: a `checkpoint` label; or nothing skips.
3. **Exclude-line owners.** Brief says "every repo entry point"; review says Session launch + `stage_all`. Chosen: those two plus `worktree_add_inheriting`.
4. **Older checkouts without the exclusion.** Install it when committing a selection, running `lf commit --no-add`, or untracking legacy notes. These entry points can run against a checkout opened before the worktree or Session setup writes the rule. A `git rm --cached` followed by a raw `git add -A` would otherwise add the notes back.
