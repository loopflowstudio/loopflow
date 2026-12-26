---
requires: a landing PR with failed or timed-out CI, a required sync, or a CI failure to fix
produces: a CI fix published with auto-merge enabled
diff_files: false
action_style: procedural
---
Fix failing CI checks and leave the repaired PR published with auto-merge enabled.

Nobody is here to answer questions. Done means the fixed head is published and armed — a local commit isn't done.

1. **Sync first:** `lf commit` if needed, then `lf sync` and resolve any conflicts before reading CI. If `lf sync` reports `needs judgment`, stop and report blocked with its summary instead of forcing a manual resolution. Keep the failed SHA you were given even when local `HEAD` moves.
2. **Read the published head's failures** (from provided details or):
   ```bash
   gh pr view --json number,headRefName,headRefOid,url
   repo=$(gh repo view --json nameWithOwner -q .nameWithOwner)
   sha=$(gh pr view <pr> --json headRefOid -q .headRefOid)
   gh api "repos/$repo/commits/$sha/check-runs"
   ```
   With no PR, stop and say so. Check failure logs against the synced tree (an old failure may already be gone) and build on any earlier attempt's changes.
3. **Fix the cause:** reproduce only the single failing test/target locally (skip heavy local builds when the log already pinpoints a clear lint/format/import/type fix).
   - Never "fix" a test with reruns, empty commits, retries, longer timeouts, or wider tolerances. A timeout/hang/race is a flaky test even if untouched by this branch — make it deterministic or delete it here and say which in the PR body.
   - If only a sync was needed, finish and verify the sync (green on an old base doesn't count).
   - `merge-queue (<reason>)`: read the merge-group run; for a runner fault, verify the head's own checks pass and run `lf land --no-wait` (rerunning the merge-group run won't re-queue it).
   - `merge-request (<cause>)`: verify the head's checks pass and run `lf land --no-wait`.
4. **Publish & arm:** check the diff to keep unrelated work out, then `lf commit -m "ci-fix: <what failed and why>"` and `lf land --no-wait`. Confirm GitHub's `headRefOid` matches local `HEAD` and auto-merge is enabled (or already merged).

Report the published SHA, PR URL, auto-merge state, and local checks run (distinct from pending CI). If blocked, report what you tried and what stopped you. Make every change through `lf`; let the calling landing watch for merge.
