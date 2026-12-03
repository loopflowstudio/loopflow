# Open choices (LOO-1229)

Taken headless with the concept review's recommendation; ship-review decides.

1. **Carrier for notes.** Chosen: notes are a field of `MovedCheckout` (wire field, hard to change once shipped), carried by Move and the rental launch/copy. Alternatives: a `refs/lf/scratch/<branch>` side ref on origin (notes on any checkout, survives preempted rentals, but a ref namespace on every GitHub remote while LOO-1187 removes Git-ref exchange), or wait for LOO-1187's hub. Partly irreversible either way: `Move` gains a wire field.
2. **What skips the CI matrix once notes leave the tree.** Chosen: draft PRs skip; `lf pr publish` leaves a draft, submit/arm/land mark ready. Alternative: a `checkpoint` label; or nothing skips.
3. **Exclude-line owners.** Brief says "every repo entry point". Chosen (second review): Session launch, `git::stage_all`, `git::scratch::untrack`; the worktree and named-path commit calls go. Alternative: keep all seven.
4. **Older checkouts without the exclusion.** Install it when committing a selection, running `lf commit --no-add`, or untracking legacy notes. These entry points can run against a checkout opened before the worktree or Session setup writes the rule. A `git rm --cached` followed by a raw `git add -A` would otherwise add the notes back.
5. **Notes after a Task merges.** Chosen: they go with the worktree; what should last goes into the PR body, docs or memory. Not recoverable later for Tasks that land in between. Alternative: keep a finished Task's last notes readable from the Task (separate Task, store/hub home).
6. **`lf pr publish` vs `lf pr open`.** Same operation now except open presents the PR. Chosen: fold into one command in a separate Task; here only the engine alias goes.

7. **Receiving notes installs the exclusion.** A moved Task can arrive in a fresh clone without a Session. The writer installs `/scratch/` before writing notes, alongside Session launch, staging, and legacy untracking. Checkout creation, selected commits, and `--no-add` no longer install it. A fresh checkout whose only action is raw Git has no Loopflow launch or staging to install the rule.
8. **Rental notes are copied at give-back.** The launched command gets note bytes through the existing SSH forwarding stream. The final copy checks for a successful transfer into local worktrees before deletion. Periodic Session collection leaves checkout files alone.

9. **Configurable directory rollout.** Keep the current Task's plan and review pages readable at their existing paths through concept review. The revised plan records the unresolved overlap between legacy cleanup and ordinary source under top-level `scratch/`. File the cleanup follow-up once the rollout path is settled.

10. **Concept review decisions (blocking).** See the plan's "Decisions needed": (1) self-ignoring marker vs shared exclude line (title mechanism), (2) custom directory wholly scratch, (3) migrate committed `scratch/plan.md` at first touch, (4) `scratch` as the one data name (wire field). Recommended answers: a, a, a, a. Questions 3 and 7 above assume the shared exclude line and change if (1) is answered (a).
