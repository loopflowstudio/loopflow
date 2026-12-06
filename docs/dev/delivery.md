# Delivery

## Boundary contracts

- Git and GitHub remain authority for commits, branches, PRs, checks, and merges.
- Checkout placement is independent of publication; independent agents may coexist in a shared worktree (sync locks serialize merge/push/PR mutations only).
- Publishing, merging, and Task completion are three separate facts; PR-less Tasks may complete without landing.
- Never transfer green check verdicts across commits; elapsed time never terminates observation or invents a verdict.
- Human dequeue stops landing; queue eviction or repair disarm triggers CI repair.
- Tasks moved to another Linear Project fail closed before automated commit/push/publish/merge/complete.
