# LOO-757: Stop carrying `reader_floor` forward in the migration ledger

## BLOCKED — Release window has not closed

> **Do not implement, open a PR, or merge yet.**
> Downstream Graph steps (`implement`, `realign`) should return `blocked` until the gate below is cleared or explicitly overridden.

The Task brief sets a hard start-date constraint:

> "Delete the reader_floor write in insert_applied_migration (rust/loopflow/src/store/migrations.rs), its ledger_has_reader_floor column check, its test and the MIGRATIONS.md sentence, 30 days after the release carrying 337044 ships."
> "Do not start before that date: an older process may still be running."

Verified against git history and GitHub releases on **2026-12-02 UTC**:

1. **Task `337044` commit:** `545fa6dc8ad822ca7b3cff341d56249435857e59` ("Let older lf keep opening a newer store: delete the reader floor (#1830)") merged to `origin/main` on **`2026-11-05T20:07:05Z`**.
2. **First release carrying `337044`:** `v0.15.2` (commit `4c22f33fc31cc8637aea91d87b62a741f3a1bd3a`, tag created `2026-11-08T03:51:53Z`, GitHub release `publishedAt: 2026-11-08T04:51:34Z`).
   - Verified with `git grep admitted_newer_floor`: present in `v0.15.1` (`rust/loopflow/src/store/migrations.rs:192,1155,1192,1268,1442`), absent in `v0.15.2`.
3. **30 days after `v0.15.2` ships is `2026-12-08`** (`2026-12-08T04:51:34Z`) — **6 days from now** (23 days 22 hours elapsed). Even counted from PR #1830's merge date (`2026-11-05`), 30 days is `2026-12-05` (3 days away).
4. **Additional active hazard — `v0.15.1` is still GitHub's `Latest` (`stable` stream):**
   `gh release list` shows `v0.15.1` marked `Latest`, while `v0.15.2`, `v0.15.3`, and `v0.16.0` are published without the `Latest` marker (`lf release issues` reports `No open regressions`). Every Machine on `stable` (`lf install` default) still installs and runs `v0.15.1`, which runs `admitted_newer_floor` and will refuse to open a store once a newer build writes `reader_floor = NULL` on the next additive migration.

**Unblock condition:** Wait until **after `2026-12-08`** and confirm whether to also wait for `v0.15.2+` to be promoted to `Latest` (`stable`), or receive an explicit override to proceed now.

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
- **`rust/loopflow-storage/src/MIGRATIONS.md` (`:194-197`)**
  - Replace the two-sentence paragraph (which documents the carry-forward write and `Task f5981e`) with:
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
- **Pre-`v0.15.2` builds (`v0.15.1` and earlier):** refused by their `admitted_newer_floor` check on the first additive migration after this lands (the reason for the 30-day + `stable` gate above).

### Operational boundary

- Removes two SQL statements per applied migration (`SELECT EXISTS(... pragma_table_info('schema_migrations') ...)` and `UPDATE schema_migrations SET reader_floor = (...)`) inside the exclusive migration transaction.
- **Shallow-checkout build note (probed):** this worktree is shallow (`git rev-parse --is-shallow-repository` is `true`), so `cargo test -p loopflow-storage` fails in `build.rs` unless `LOOPFLOW_MIGRATION_ORDER` is set (or history is unshallowed). Run local storage tests with `LOOPFLOW_MIGRATION_ORDER` pointing at the merged slug order for the checkout base.

### Security and privacy

None — internal SQLite ledger metadata only. `lf security-review` is not needed.

### Exclusions

- Dropping `schema_migrations.reader_floor` (explicitly out of scope: "The column stays; dropping it is a separate contract migration if anyone wants it").
- Promoting `v0.15.2+` / `v0.16.0` to `Latest` (`stable` stream).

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

### Passes

One pass, after the release-window block is lifted:

1. Delete `carry_reader_floor`, `ledger_has_reader_floor`, and the call in `insert_applied_migration`; replace the two carry-forward tests with `new_migrations_leave_reader_floor_null`; update `MIGRATIONS.md` and `.lf/wave/infrastructure/MEMORY.md`; run the acceptance checks above.

### Done when

- The release-window gate (`>= 2026-12-08` and `v0.15.1` `Latest` disposition) is cleared.
- Applying new migrations leaves `schema_migrations.reader_floor` as `NULL` without probing or updating the column, while preserving the column and historical values.
- `MIGRATIONS.md` and `.lf/wave/infrastructure/MEMORY.md` reflect that `reader_floor` is neither read nor written.
