# Questions & Assumptions (d1130e)

1. **Collapsing `PrPhase::is_settled()` into existing `PrPhase::is_active()` instead of adding `is_inactive()`**
   - **Assumption taken:** Delete `PrPhase::is_settled()` and `TaskPr::is_settled()` and migrate callers to existing `is_active()` / `!is_active()`.
   - **Passed over:** Renaming `is_settled()` to `is_inactive()` or `is_closed_or_merged()`.
   - **Why:** `PrPhase` and `TaskPr` already define `is_active()` (`Working | Publishing | Open`), which is the exact boolean inverse of `is_settled()` (`Merged | Abandoned`). Four of the ten remaining call sites were already double-negating `!x.is_settled()`, and `rust/loopflow-storage/src/sqlite/children.rs` already uses `!pr.is_active()`. Keeping only `is_active()` removes a redundant inverse predicate and keeps "live vs not live" distinct from "final (`phase() == PrPhase::Merged`)".

2. **Error string for refused writes to an already-merged PR**
   - **Assumption taken:** Return `StoreError::InvalidData(format!("Task PR {} is already merged", pr.id))` instead of `"Task PR {} is already settled differently"`.
   - **Passed over:** Preserving `"already settled differently"`.
   - **Why:** No caller, doc, or test matches the old string, and "already merged" names the invariant directly without reusing "settled".

3. **`CurrentPr::settled` joins the collapse (plan review)**
   - **Assumption taken:** Rename to `CurrentPr::active` with inverted SQL; update two readers and one test.
   - **Passed over:** Leaving it as "workspace-reservation release" state.
   - **Why:** `WORKSPACE_PR` computes it as `merge_commit IS NOT NULL OR abandoned_at IS NOT NULL` on `pull_requests` — the same predicate and the same word the Task removes. Internal struct, no wire or schema change.

4. **Merged + identical write stays a no-op**
   - **Assumption taken:** Keep the existing `settle_task_pr_on` rule (return `Ok` without writing) inside `update_task_pr`.
   - **Passed over:** Letting the matching write fall through to the `UPDATE` so observation fields land.
   - **Why:** No production caller writes observations to a merged row today; the no-op keeps repeat-merge behavior byte-identical. Listed under `## Deferred findings`.

5. Read merge_commit IS NOT NULL alongside publication_changed and fetch the full row only for merged writes. Both reads are in the same immediate transaction. This preserves the planned behavior without decoding CI and GitHub observations on every ordinary update.

6. Validate incoming PRs at both public update entry points before taking the write lock. The shared private update still checks the stored merge inside the transaction. The reservation error now says “active pull request” to match the docs.
