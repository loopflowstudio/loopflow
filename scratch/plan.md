# LOO-757: Stop carrying `reader_floor` forward in the migration ledger

## BLOCKED — release window has not closed

> Do not implement, open a PR or merge yet. `implement` and loop `realign` return `blocked` until the gate below clears or someone overrides it.

Task brief: "Delete the reader_floor write in insert_applied_migration …, its ledger_has_reader_floor column check, its test and the MIGRATIONS.md sentence, 30 days after the release carrying 337044 ships." "Do not start before that date: an older process may still be running."

Facts (checked 2026-12-02 UTC, `gh release list`, `git grep admitted_newer_floor`):

- Task `337044` = PR #1830 (`545fa6dc8a`), merged `2026-11-05T20:07:05Z`.
- First release carrying it: `v0.15.2`, published `2026-11-08T04:51:34Z`. `admitted_newer_floor` is in `v0.15.1`, gone in `v0.15.2`.
- Brief's date: **`2026-12-08T04:51:34Z`**.
- GitHub `Latest` (the `stable` stream `lf install` selects) is still **`v0.15.1`**; `v0.15.2`, `v0.15.3`, `v0.16.0` are published without it. So today a normal stable install still lands a build that this change would lock out.

**Gate (recommended by the concept review, not yet decided):**

1. Past `2026-12-08T04:51:34Z`, and
2. `stable` (`Latest`) serves `v0.15.2` or later, and
3. Option **1a**: process inventory on the Machines in scope shows no pre-`v0.15.2` `lf` still running. Alternative **1b**: wait 30 days from the stable promotion instead. 1a goes sooner where inventory exists; 1b covers Machines outside the inventory. Open decision — `scratch/questions.md` Q1.

Promoting a release to `Latest` is outside this Task.

---

## Plan (ready to run once unblocked)

### User-visible outcome

When `lf` applies a new SQLite schema migration, the new row in `schema_migrations` leaves `reader_floor` as `NULL` instead of copying the newest non-null `reader_floor` from earlier rows. Builds from `v0.15.2` onward already ignore `reader_floor`, so their behavior is unchanged; builds older than `v0.15.2` will refuse stores after the next additive migration.

### Source of truth

`insert_applied_migration` in `rust/loopflow-storage/src/migration_runner.rs` (relocated from `rust/loopflow/src/store/migrations.rs` when `loopflow-storage` was extracted) is the single writer of `schema_migrations` rows during migration application, called from:

- `apply_set` (`rust/loopflow-storage/src/migration_runner.rs:770`)
- `upgrade_from_migration` (`rust/loopflow-storage/src/migration_fixtures.rs:75`)

### Affected surfaces and consumers

- **`rust/loopflow-storage/src/migration_runner.rs`**
  - `insert_applied_migration` (`:977-1006`): remove `carry_reader_floor(conn, migration)` and return `Ok(())`.
  - Delete `carry_reader_floor` (`:1008-1024`) and its doc comment referencing `Task f5981e`.
  - Delete `ledger_has_reader_floor` (`:1026-1032`).
  - Tests (`:3637-3692`): delete `every_new_migration_repeats_the_ledgers_newest_reader_floor` and `a_ledger_with_no_recorded_floor_stays_without_one`.
    - *Choice made for review:* replace them with one focused test (`new_migrations_leave_reader_floor_null`) that seeds historical non-null `reader_floor` values, applies a new migration, and asserts the new row's `reader_floor` is `NULL` while historical rows stay untouched (keeping `reader_floors` inline or local to that test). Passed over deleting all `reader_floor` assertions entirely so the removal of carry-forward stays verified.
- **`rust/loopflow-storage/src/MIGRATIONS.md` (`:194`)** *(written on branch)*
  - Replaced the two-sentence paragraph (which documented the carry-forward write and `Task f5981e`) with:
    `` `schema_migrations.reader_floor` is shipped history this build never reads or writes. ``
- **`.lf/wave/infrastructure/MEMORY.md` (`:697-698`)**
  - Remove/update the stale present-tense sentence `Released builds still read reader_floor, so new rows carry the newest one (f5981e removes).` so Wave memory matches reality.
- **Unchanged by design:**
  - `rust/loopflow-storage/src/migrations/0.14.11.001_release.sql` (immutable shipped migration adding `reader_floor TEXT`; column stays).
  - `release/v0.14.11/NOTES.md` (historical release notes).
  - `rust/loopflow-storage/SCHEMA.md` and `scripts/check_migrations.py` (`schema_migrations` is excluded from product schema checks).
  - No new SQL migration or `-- leaving:` mark.

### Absent and error states

- **Pre-`0.14.11` schema during historical replay** (before `reader_floor` exists on `schema_migrations`): `insert_applied_migration` never names `reader_floor`, so replay succeeds without a `pragma_table_info` probe.
- **Existing stores with historical `reader_floor` values:** existing rows keep their values untouched; newly applied rows write `NULL`.
- **Pre-`v0.15.2` builds (`v0.15.1` and earlier):** `admitted_newer_floor` resolves a NULL floor to that row's own version and checks only the **newest** row's floor against its catalog. With every new row NULL, the newest row always names a version beyond an old catalog, so `v0.15.1` refuses the next validated open after any migration it doesn't know. Recovery after commit: launch a `v0.15.2+` build (it opens the store; `lf resume` reopens the Session once the old client exits). Reinstalling the old executable can't repair it, and restoring a pre-upgrade backup drops later writes. This is why the gate above exists.

### Operational boundary

- Removes two SQL statements per applied migration (`SELECT EXISTS(... pragma_table_info('schema_migrations') ...)` and `UPDATE schema_migrations SET reader_floor = (...)`) inside the exclusive migration transaction.
- **Shallow-checkout build note (probed):** this worktree is shallow (`git rev-parse --is-shallow-repository` is `true`), so `cargo test -p loopflow-storage` fails in `build.rs` unless `LOOPFLOW_MIGRATION_ORDER` is set (or history is unshallowed). Run local storage tests with `LOOPFLOW_MIGRATION_ORDER` pointing at the merged slug order for the checkout base.

### Security and privacy

None — internal SQLite ledger metadata only. `lf security-review` is not needed.

### Exclusions

- Dropping `schema_migrations.reader_floor` (explicitly out of scope: "The column stays; dropping it is a separate contract migration if anyone wants it").
- Promoting `v0.15.2+` to `Latest` (`stable` stream).

### What goes

- `carry_reader_floor` (`rust/loopflow-storage/src/migration_runner.rs:1008-1024`)
- `ledger_has_reader_floor` (`rust/loopflow-storage/src/migration_runner.rs:1026-1032`)
- `carry_reader_floor(conn, migration)` call in `insert_applied_migration` (`rust/loopflow-storage/src/migration_runner.rs:1005`)
- `every_new_migration_repeats_the_ledgers_newest_reader_floor` and `a_ledger_with_no_recorded_floor_stays_without_one` (`rust/loopflow-storage/src/migration_runner.rs:3646-3692`)
- The carry-forward sentence and `f5981e` note in `rust/loopflow-storage/src/MIGRATIONS.md:194-197`
- The stale carry-forward note in `.lf/wave/infrastructure/MEMORY.md:697-698`

**Must survive:** `schema_migrations.reader_floor` column in `0.14.11.001_release.sql`, historical `reader_floor` values in existing stores, provenance/checksum recording and validation in `migration_runner.rs`, and `v0.15.2+` forward-compatible store opening.

### Acceptance check & Demo

Once the date/`stable` gate clears:

1. Run the focused storage test (providing `LOOPFLOW_MIGRATION_ORDER` on shallow checkouts):
   ```bash
   cargo test -p loopflow-storage --lib migration_runner::tests::new_migrations_leave_reader_floor_null
   ```
   Expected: passes, showing a ledger with historical `reader_floor` values leaves `reader_floor` as `NULL` on newly applied migrations while keeping earlier rows intact.
2. Verify no stale references remain:
   ```bash
   rg --hidden -n "carry_reader_floor|ledger_has_reader_floor|f5981e" rust/ .lf/
   ```
   Expected: zero matches (exit 1).
3. Verify migration invariants still pass:
   ```bash
   uv run python scripts/check_migrations.py
   ```
   Expected: exits 0.

### Docs written

- `rust/loopflow-storage/src/MIGRATIONS.md` (updated line 194; no user-facing CLI/README/guide docs mention `reader_floor`)

### Passes

One pass, after the release-window block is lifted:

1. Delete `carry_reader_floor`, `ledger_has_reader_floor`, and the call in `insert_applied_migration`; replace the two carry-forward tests with `new_migrations_leave_reader_floor_null`; update `.lf/wave/infrastructure/MEMORY.md` (`rust/loopflow-storage/src/MIGRATIONS.md` is already updated on this branch); run the acceptance checks above.

### Done when

- The release-window gate above is cleared (date, stable promotion, Q1 decision).
- Applying new migrations leaves `schema_migrations.reader_floor` as `NULL` without probing or updating the column, while preserving the column and historical values.
- `MIGRATIONS.md` and `.lf/wave/infrastructure/MEMORY.md` reflect that `reader_floor` is neither read nor written.

## Review notes (concept review, `scratch/concept-review.html`)

- Gate: calendar age alone misses both the stable pointer and live old processes → folded into the gate above.
- Refusal mechanics: the old comment's "one NULL there refuses them" is imprecise; only the newest row's floor matters → corrected under Absent and error states. The deleted doc comment goes with the code, so nothing else to fix.
- Regression test must seed a non-null historical floor, or it would pass with the old writer too → already the plan's `new_migrations_leave_reader_floor_null`. Keep the frozen SQL, the column and receipt fields.
- Code references re-checked 2026-12-02: `migration_runner.rs:1005,1013,1026`, tests `:3637-3692`, `MIGRATIONS.md:194-197`, `.lf/wave/infrastructure/MEMORY.md:697-698` all still match.

## Deferred findings

- **Show when a retired reader can be dropped.** A release or retirement report listing, per compatibility shim, the first release carrying the reader change, the current `stable` pointer and observed old processes. Distinct from `check_migrations.py`'s `STAGING_DAYS` clock (expand merge → column drop). Would take: a small `lf release` report reading `gh release list` plus process inventory; keep the store's open path free of release checks. Its own Task.
