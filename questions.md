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
