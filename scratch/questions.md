# Open questions (LOO-757)

1. **Release-window block (`v0.15.2` date + `v0.15.1` still `Latest`):**
   - `v0.15.2` (first release carrying Task `337044` / PR `#1830`, which deleted `admitted_newer_floor`) published `2026-11-08T04:51:34Z`. Thirty days after that release is **`2026-12-08`**; today is `2026-12-02 UTC` (6 days early).
   - Additionally, `gh release list` shows `v0.15.1` is still marked `Latest` (`stable` stream) on GitHub (`v0.15.2`, `v0.15.3`, and `v0.16.0` are published without `Latest`; `lf release issues` reports no open regressions). Any Machine on `stable` is still running `v0.15.1` and will refuse a store after the next additive migration if `reader_floor` is written as `NULL`.
   - Decision needed: wait until `2026-12-08`, wait until 30 days after a `v0.15.2+` release is promoted to `Latest` (`stable`), or override the date gate now if no live Machines remain on `v0.15.1`?

2. **Test disposition (reversible choice made in `scratch/plan.md`):**
   - Planned to replace `every_new_migration_repeats_the_ledgers_newest_reader_floor` and `a_ledger_with_no_recorded_floor_stays_without_one` with one small test (`new_migrations_leave_reader_floor_null`) proving new migrations leave `reader_floor` as `NULL` even when earlier rows set one.
   - Alternative passed over: delete both tests and `reader_floors` outright with no replacement test.
