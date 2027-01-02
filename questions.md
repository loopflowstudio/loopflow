# Questions & Assumptions (d1130e)

1. **Collapsing `PrPhase::is_settled()` into existing `PrPhase::is_active()` instead of adding `is_inactive()`**
   - **Assumption taken:** Delete `PrPhase::is_settled()` and `TaskPr::is_settled()` and migrate callers to existing `is_active()` / `!is_active()`.
   - **Passed over:** Renaming `is_settled()` to `is_inactive()` or `is_closed_or_merged()`.
   - **Why:** `PrPhase` and `TaskPr` already define `is_active()` (`Working | Publishing | Open`), which is the exact boolean inverse of `is_settled()` (`Merged | Abandoned`). Four of the ten remaining call sites were already double-negating `!x.is_settled()`, and `rust/loopflow-storage/src/sqlite/children.rs` already uses `!pr.is_active()`. Keeping only `is_active()` removes a redundant inverse predicate and keeps "live vs not live" distinct from "final (`phase() == PrPhase::Merged`)".

2. **Error string for refused writes to an already-merged PR**
   - **Assumption taken:** Return `StoreError::InvalidData(format!("Task PR {} is already merged", pr.id))` instead of `"Task PR {} is already settled differently"`.
   - **Passed over:** Preserving `"already settled differently"`.
   - **Why:** No caller, doc, or test matches the old string, and "already merged" names the invariant directly without reusing "settled".
