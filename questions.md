# Assumptions noted during kickoff (headless)

1. **Reuse GraphQL `PrInfo` under `TaskPrMutationGuard` instead of a second REST `observe_pr_by_number` call.**
   - Passed over: calling `reconcile_task_pr` (`Cached`, which can silently miss a merge inside the 60s TTL) or `reconcile_task_pr_observation(..., Fresh)` (which fails on non-`github.com` origins via `github_repo_nwo`, makes a redundant second `gh` call, and adds a split-brain failure mode).
   - Chosen: factor `apply_task_pr_observation` + `settle_merged_task_pr` in `delivery.rs` and expose `reconcile_task_pr_from` taking ownership of the `TaskPrMutationGuard` held across `observe_pr_merge`. Reversible if a future caller wants a different observation transport.

2. **Keep `pr_resync::Outcome` unchanged and report `Outcome::Skipped { reason: "merged" | "closed" }`.**
   - Passed over: adding an `Outcome::Reconciled` wire variant (changes `--json` schema without any consumer needing distinct behavior; `server/pr_resync.rs` already treats `Skipped` as unsettled so the PR leaves `settled` and drops out of `candidates` on the next tick once `pr.phase() != PrPhase::Open`).
   - Reversible: `Outcome` is `#[non_exhaustive]`.

3. **Keep `pr_resync` scope to eligible idle Tasks with a clean local checkout.**
   - Passed over: bypassing `is_clean`, `idle`, `already_handed_back`, or paused/unassigned gates, or expanding `server::pr_resync::Revision` to watch PR branch deletion. Keeps existing zero-`gh`-call invariants intact; `lf work complete <id>` remains the immediate check for paused/unassigned/dirty checkouts.

4. **(concept-review) Contended `lf-pr-mutation.lock` reports `failed`, not `skipped`/`busy`.**
   - Passed over: a new `try_lock_task_pr_mutation` returning `Option`. The existing lock error already names the cause and both outcomes retry next tick.
   - Reversible: add the non-blocking variant if the server warn line proves noisy.

5. Load the current Task inside reconcile_task_pr_from and compare its worktree to the locked checkout. If the Task moved, skip the stale observation. The mutation lock only covers its own checkout.
