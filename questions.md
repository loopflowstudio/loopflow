# Kickoff assumptions (headless)

1. **Single `-- breaks:` migration instead of a two-PR expand → wait → contract rollout**
   - The brief proposed a staged migration (`expand -> wait -> contract`).
   - Probing `scripts/check_migrations.py` and `rust/loopflow-storage/src/MIGRATIONS.md` showed that making `tasks.issue_identifier` nullable is structurally additive (no column drop, so `-- leaving:` and `scripts/due_removals.py` do not apply), while writing `NULL` to `tasks.issue_identifier` is an incompatible data rewrite for prior binaries whose readers decode `issue_identifier` as non-null `String`.
   - **Assumption taken:** Ship one coherent migration marked `-- breaks:` (matching PR #2238 `work_owned_project_actions.sql`) plus a `release/unreleased/` upgrade note so older binaries fail closed via `schema_migrations.reader_floor` and this Task delivers its complete outcome in one PR.
   - **Passed over:** Splitting into a reader-only + nullable-DDL PR that keeps writing placeholders for 30 days, followed by a second PR with `-- expand:` to stop writing placeholders and backfill `NULL`.

2. **Also make `tracker_items.identifier` nullable and delete `planning::local_identifier` for Asana**
   - The brief named `planning.rs` alongside `work_records.rs`, `children.rs`, and `work_detail.rs`; `planning::local_identifier` is the only synthetic `lf-` generator in `planning.rs` and is used exclusively by Asana (`asana/mod.rs`), which then persists `lf-<32hex>` into `tracker_items.identifier`, `tasks.issue_identifier`, and `work_links.external_identifier`.
   - **Assumption taken:** Make `tracker_items.identifier` nullable in the same migration, change `TrackerItem.identifier` to `Option<String>`, delete `planning::local_identifier`, and clear synthetic Asana `lf-<hex>` values from `tasks`, `tracker_items`, and `work_links`.
   - **Passed over:** Leaving Asana on `local_identifier`, which would keep writing `lf-<hex>` into `tasks.issue_identifier` and `Work.tracker.identifier` for Asana-linked Work.

# Concept review (plan, before code)

3. **Cannot be undone once shipped: the `-- breaks:` reader floor (assumption 1).**
   - Review kept it. Evidence: `work_owned_project_actions.sql` (PR #2238) is unreleased and already sets a floor, so shipping this migration in the same release costs no additional downgrade path. If #2238 releases first, this is a second fail-closed upgrade.
   - What a person sees either way: after upgrading, a still-running older `lf` process reports `store.migration_error` instead of reading; rollback needs the pre-upgrade `~/.lf/loopflow.db` backup.
   - The staged alternative keeps older builds working but writes placeholders for 30 more days and needs a second Task.

4. **Migration clears by rule, not by placeholder shape.**
   - `issue_identifier` becomes `NULL` wherever `external_issue_id IS NULL`, and on every Asana row. The live store (2,679 rows, read 2026-12-26) has no real key on an unlinked row and no Asana rows, so nothing unrecoverable is lost there.
   - **Passed over:** matching `lf-<hex>`, `work:<id>`, `id`, and `'My Work'` one by one so test fixtures with made-up keys on unlinked rows survive an upgrade.

5. **No guard for an older peer syncing an Asana `lf-<hex>` link.** No such record exists; listed under `## Deferred findings` in `plan.md`.


6. Rebuild the legacy pm_items mirror alongside tracker_items. The live schema's mirror_tracker_items_insert and mirror_tracker_items_update send NEW.identifier to pm_items.identifier, which rejects NULL. Keeping both sides nullable preserves bidirectional mirroring for Asana. No table or trigger retires.

7. Use the derived Task label for a missing issue_title in map_task_columns too. The fresh-store test reproduced InvalidColumnType on an untitled Task. The built-in personal root has no short_name, so named_address selects My Work by WorkId::PERSONAL_ROOT_ID.

8. Reject blank Linear keys on issue reads and team moves at deserialization. Both responses require a key. For Asana team mismatch diagnostics use the external ID since there is no ticket key.

9. Use ALTER COLUMN DROP NOT NULL in place of table rebuilds. Rust bundles SQLite 3.53.2 and managed Python here uses 3.53.1. Migration replay now needs SQLite 3.53 or newer. The existing tracker_items update trigger propagates NULL to pm_items.

CI repair for PR #2273: use the stand-in upgraded executable to verify the exact exec, unchanged attachment, and unclaimed steer. The existing ordinary wake cases cover provider restart and steer delivery.

- Sync onto main uses its reader-floor fixture. The exact session and exit-code assertions cover the same handoff, and stopping the old server removes the need to restore the catalog in the upgraded stub.
