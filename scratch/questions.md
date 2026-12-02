# Open questions (LOO-757)

1. **When may the write go?** Brief's date is `2026-12-08T04:51:34Z` (30 days after `v0.15.2`). On 2026-12-02 GitHub `Latest` (`stable`) is still `v0.15.1`, which this change locks out after the next additive migration.
   Once the date passes and `stable` serves `v0.15.2+`, how long should stable installs get?
   - **1a** (concept review recommends): confirm the Machines in scope run no pre-`v0.15.2` `lf`, then ship.
   - **1b**: wait 30 days from the stable promotion.
   - Or override now if no `v0.15.1` remains anywhere.

2. **Test disposition (reversible, chosen):** replace the two carry-forward tests with `new_migrations_leave_reader_floor_null`, seeded with a non-null historical floor. Passed over: delete both with no replacement — the removal would go unverified.
