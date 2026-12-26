# Plan: Stop storing synthetic ID placeholders in `tasks.issue_identifier`

## Outcome & demo

Unlinked Work (Tasks, Areas/Waves, Repository roots, `My Work`) and Asana Tasks no longer persist derived `lf-<hex>`, `work:<id>`, `repo_<hex>`, or `'My Work'` placeholders in `tasks.issue_identifier` (or `tracker_items.identifier` / `work_links.external_identifier`). `tasks.issue_identifier` stores only real external tracker keys (e.g., Linear `LOO-123`) and is `NULL` otherwise; every CLI, Desktop, Mobile, and storage surface derives short hex or named-path display labels at read time.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-storage --lib \
  migration_runner::tests::nullable_issue_identifier \
  sqlite::work_tree::tests::work_list_searches_ids_by_prefix_and_tracker_identifiers_anywhere \
  sqlite::revisions::tests::planning_update_triggers_compare_every_column < /dev/null
```
Followed by a fresh store smoke check creating a repo root, an Area, an unlinked Task, an Asana-linked Task, and a Linear-linked Task (`LOO-1`):
- SQLite `SELECT id, issue_identifier FROM tasks` returns `NULL` for `My Work`, the repo root, the Area, the unlinked Task, and the Asana Task, and `'LOO-1'` only for the Linear Task.
- `lf work ls` / `work_list` / `work_detail` / `work_label` / `task_on` return the exact same display labels (`My Work`, `repository`, `<short_name>`, 6+ char unique hex prefix, `LOO-1`), and `lf work show <6-hex>` / `lf work show lf-<hex>` / `lf session ls --task <6-hex>` still resolve the unlinked Task.
- `uv run python scripts/check_migrations.py` and `uv run python scripts/schema_page.py --check` both exit 0.

## Noun inventory

**One rule, one spelling:** a tracker key exists exactly when the Work has a tracker link whose provider issues keys (Linear). "No key" is spelled `NULL` / `None` and nothing else — no `lf-<hex>` comparison at read time, no `""` on a struct, no shape matching in the migration. Checked against the live store on 2026-12-26 (2,679 `tasks` rows): all 2,104 linked rows hold a real key, all 575 unlinked rows hold a placeholder (525 `lf-<hex(id)>`, 33 `work:<id>`, 16 roots equal to `id`, 1 `My Work`), and there are zero Asana rows in `tasks`, `tracker_items`, or `work_links`.

| Noun | Disposition | Reason / target |
|---|---|---|
| `tasks.issue_identifier` | **survives** (changed: `TEXT NOT NULL` → `TEXT`) | Denormalized read-cache of a Work's real external tracker key (`LOO-123`); `NULL` when unlinked or on trackers without short keys (Asana). |
| `tracker_items.identifier` | **survives** (changed: `TEXT NOT NULL` → `TEXT`) | Observed tracker item key (`Some("LOO-123")` for Linear, `None` for Asana). |
| `work_links.external_identifier` | **survives** (already nullable `TEXT`) | Canonical synced tracker key on `work_links` (`PlanField::ExternalIdentifier`); stops receiving synthetic `lf-<hex>` for Asana. |
| `planning::local_identifier` (and `crate::linear::local_identifier` re-export) | **deleted** | Only existed to fabricate `lf-<32hex>` placeholders for Asana `TrackerItem.identifier`. |
| Synthetic `tasks.issue_identifier` placeholders (`lf-<hex>`, `work:<id>`, `repo_<hex>`, `'My Work'`) | **deleted** | Derived at read time from `tasks.id` / `tasks.short_name` / `work_tree::label` / `children::short_task_id`. |
| `TrackerItem.identifier` | **survives** (changed: `String` → `Option<String>`) | Distinguishes trackers with short ticket keys (Linear) from trackers without them (Asana). |
| `WorkValue::TaskIdentifier` | **survives** (changed: `String` → `Option<String>`) | Internal planning writeback carrier for `tasks.issue_identifier`; accepts both legacy `"LOO-1"` and `null` JSON. |
| `children::short_task_id`, `shorten_task_label`, `TaskIdentifiers` | **survives** (reshaped for `Option<String>`) | Single read-time derivation point: `Some(key)` returns the key, `None` derives the shortest unique 6+ char hex prefix (opaque `id` when the ID is not hex). The `identifier != format!("lf-{hex}")` sentinel test is **deleted** from both `shorten_task_label` and `TaskIdentifiers::short`. |
| `work_tree::label` | **survives** | Single read-time Work display label: `'repository'` for repo root, slash path for `short_name`, else `short_task_id`. |
| `Task.identifier` / `WorkRow.identifier` / `TaskCheckout.issue_identifier` | **survives** (`String`) | Display label, always derived at read time; no wire DTO shape changes. Never read back as a tracker key: `insert_task_row` takes key presence from `task.tracker_id`, not from an empty string. |
| `Work.tracker.identifier` (`TrackerBinding.identifier`) | **survives** (already `Option<String>`) | Now `None` for Asana Tasks instead of leaking `"lf-<32hex>"`. |

**Migration-only pieces:**
- One forward migration `rust/loopflow-storage/src/migrations/nullable_issue_identifier.sql` (created via `scripts/new_migration.py`), marked `-- breaks: tasks.issue_identifier and tracker_items.identifier are nullable for unlinked and Asana Work, unreadable by prior builds`.
- Temporary table names `tasks_nullable_identifier` and `tracker_items_nullable_identifier` used inside the rebuild transaction and dropped before commit.
- Upgrade note `release/unreleased/nullable-issue-identifier.md` (mirroring `release/unreleased/work-owned-project-actions.md`).

### Migration strategy decision (single `-- breaks:` migration vs two-PR staging)

Probing `scripts/check_migrations.py` and `rust/loopflow-storage/src/MIGRATIONS.md` showed:
1. Dropping `NOT NULL` via a column-preserving table rebuild is structurally **additive** in `check_migrations.py` (`drops = []`, `breaks = []`).
2. Writing `NULL` into `tasks.issue_identifier` is an **incompatible data rewrite** for prior binaries, whose `TaskIdentifiers::read`, `short_task_id`, `planning_write::read`, `work_tree::work_list`, and `tracker_actions::pending_sync` decode `issue_identifier` as non-null `String`.
3. Because `tasks.issue_identifier` is **not** being dropped, `-- leaving:` cannot be applied (`leaving_guard` forbids reading marked columns) and `scripts/due_removals.py` cannot track a 30-day window.
4. Per `MIGRATIONS.md` ("Mark incompatible data rewrites with `-- breaks: <reason>`. CI detects structural drops only") and precedent PR #2238 (`work_owned_project_actions.sql`), marking the migration `-- breaks:` sets `schema_migrations.reader_floor` to the migration itself so older binaries fail closed cleanly instead of crashing on `NULL`, and delivers the complete outcome in one PR rather than splitting into a 30-day dual-write limbo.

## Source of truth & affected surfaces

**Canonical source of truth:**
- Real tracker key: `work_links.external_identifier` (synced across Machines via `PlanField::ExternalIdentifier`) and `tracker_items.identifier` (observed from Linear/Asana), projected onto `tasks.issue_identifier`.
- Unlinked/Asana identity: `tasks.id` (and `tasks.short_name` for named Areas/Waves).

**Absent & error states:**
- `tasks.issue_identifier IS NULL`: Work has no external tracker ticket key (unlinked Work, `My Work`, repo root, Area/Wave, or Asana Task). Readers derive a display label at read time; never an error.
- Row absent in `tasks`: `short_task_id` returns `Ok(None)` (differentiated from `Ok(Some(derived))` when the row exists with `NULL` `issue_identifier`), so `.ok_or(StoreError::NotFound)?` semantics stay intact.
- Non-hex historical/test `tasks.id` with `issue_identifier IS NULL`: `shorten_task_label` checks `hex.len() >= 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())` and falls back to `id.to_string()` instead of panicking or truncating opaque IDs.
- Legacy `lf-<hex>` after the migration: none. The migration clears every placeholder by rule and no writer produces one, so readers carry no sentinel test and `project_link` carries no strip. An unupgraded peer syncing an Asana link would show `lf-<32hex>` as that Task's key until it upgrades; no such record exists today (zero Asana links), so this is a note under `## Deferred findings`, not a guard.

**Affected writers (stop writing synthetic placeholders):**
1. `rust/loopflow-storage/src/sqlite/work_records.rs`:
   - `apply_work`: omit `issue_identifier` on `INSERT INTO tasks` (stays `NULL`).
   - `project_link`: set `issue_identifier = l.external_identifier`, nothing else — no `'lf-' || ...` fallback and no stripping.
   - `queue_creation`: `COALESCE(w.issue_title, w.id)` so `task_creation_intents.title` (`NOT NULL`) never receives `NULL` (the statement already requires `external_issue_id IS NULL`, so `issue_identifier` is always `NULL` there).
2. `rust/loopflow-storage/src/sqlite/children.rs`:
   - `create_task_in`: stop formatting `lf-<hex>` into `Task.identifier` before insert (leave empty on the pre-insert struct; `create_task_in` already re-reads via `task_on` which derives the short label).
   - `insert_task_row`: emit `Edit::TaskIdentifier(task.tracker_id.as_ref().map(|_| task.identifier.clone()))` — a key exists when the tracker link does. No empty-string test.
3. `rust/loopflow-storage/src/sqlite/planning_write.rs`:
   - `ensure_record("waves")`: omit `issue_identifier` on `INSERT INTO tasks` (no longer writes `?1` = raw wave id).
   - `ensure_record("tasks")`: `last!(TaskIdentifier).and_then(Option::as_deref)` instead of requiring non-null `TaskIdentifier`.
   - `read("tasks")`: decode `issue_identifier` as `Option<String>` into `WorkValue::TaskIdentifier`.
4. `rust/loopflow-storage/src/migrations/nullable_issue_identifier.sql`:
   - Recreate `store_revision_repository_plans_insert` trigger on `repository_plans` omitting `issue_identifier` (no longer inserts `NEW.id`).
   - Null out existing synthetic values during rebuild:
     - `tasks.issue_identifier`: `NULL` where `external_issue_id IS NULL`, and `NULL` where the Task's active tracker link has `provider = 'asana'`. By rule, not by placeholder shape; real Linear keys all sit on linked rows. Fixture stores whose unlinked rows carry made-up keys (`STOP-1`, `PROOF-1`) get short hex labels after upgrade — update those assertions rather than teach the migration to spare them.
     - `tracker_items.identifier`: `NULL` where `tracker = 'asana'`.
     - `work_links.external_identifier`: `NULL` where `domain = 'tracker' AND provider = 'asana' AND external_kind = 'task'`.
5. `rust/loopflow-execution/src/asana/mod.rs` & `rust/loopflow-execution/src/linear/mod.rs`:
   - Asana `issue_unchecked`: `identifier: None` (removes `local_identifier(id)`).
   - Linear `TryFrom` for `TrackerItem`: `identifier: Some(self.identifier)` — Linear always issues a key.

**Affected readers (tolerate `NULL` & derive display labels):**
1. `rust/loopflow-storage/src/sqlite/children.rs`:
   - `short_task_id`, `shorten_task_label`, `TaskIdentifiers`: read `Option<String>`, derive shortest unique 6+ char hex prefix when `None`. Delete the `lf-{hex}` comparison.
2. `rust/loopflow-storage/src/sqlite/work_detail.rs`:
   - `WORK_COLUMNS`: `"w.id,w.parent_task_id,w.short_name,COALESCE(w.issue_title,w.short_name,w.issue_identifier)"` read as `Option<String>` in `WorkEntity`; when `None` (untitled, unnamed, unlinked Task), `project_works` resolves via `short_task_id` (zero extra SQL for all titled/named/linked rows).
3. `rust/loopflow-storage/src/sqlite/work_tree.rs`:
   - `LIST_COLUMNS`: select raw `w.issue_identifier` (`Option<String>`) instead of `COALESCE(w.issue_identifier, w.id)` (critical: `COALESCE(..., w.id)` would bypass `shorten_task_label` and leak the full 36-char UUID!).
   - `work_list`: read `parent_label` as `Option<String>` and pass through `shorten_task_label`; read `parent_title` as `COALESCE(parent.issue_title, parent.short_name, parent.issue_identifier)` falling back to `parent.label`; if `work.title` is `None`, fall back to `work.identifier`.
   - `work_list` search clause (`w.external_issue_id IS NOT NULL AND instr(lower(w.issue_identifier), ?6)`): stays safe with `NULL` (`instr(NULL, ?6)` is `NULL`/false).
4. `rust/loopflow-storage/src/sqlite/tracker_actions.rs`:
   - `pending_sync`: select `t.issue_identifier` as `Option<String>` and pass to `shorten_task_label`.
5. `rust/loopflow-storage/src/sqlite/pr_attributions.rs`:
   - `merged_pr_attributions`: select `t.id, t.issue_identifier` and derive `Some(shorten_task_label(...))` whenever `t.id IS NOT NULL` (critical: without this, unlinked Tasks with `issue_identifier IS NULL` would produce `pr.task = None` and break `survival::report`'s `flow_coverage.with_task`!). Uses bounded prefix seek only when `issue_identifier IS NULL` so `growing_scans` stays empty.
6. `rust/loopflow-storage/src/sqlite/runs.rs`:
   - Checkpoint steer text (~L252): derive `identifier` via `work_tree::label(&tx, work)?` instead of `coalesce(issue_identifier, id)` so unlinked Work steers show the short label (`e39420`) rather than a full UUID.
7. `rust/loopflow-storage/src/sqlite/sessions.rs`, `session_events.rs`, `machine_records.rs`:
   - Task selector filters (`id=? OR issue_identifier=? OR external_issue_id=?`, four statements): these re-spell selector resolution that `children::task_candidates_in` already owns. First check what each receives: where the caller already passes a resolved Work ID, `id=?` keeps matching and nothing changes. Where a raw selector arrives, resolve it once through `resolve_task_id` and filter by ID; do not paste the prefix range seek into four more statements. Acceptance stays `lf session ls --task <6-hex>` and `--task lf-<hex>` finding the unlinked Task's Sessions.
8. `rust/loopflow-storage/src/reconcile_repository/checks.rs`:
   - Source root clean check (~L119): change `AND s.issue_identifier=s.id` to `AND s.issue_identifier IS NULL`.
9. `rust/loopflow-execution/src/ops/linear.rs` & `rust/loopflow-execution/src/ops/tracker.rs`:
   - Handle `TrackerItem.identifier: Option<String>` in diagnostics, `LinearReteamMove`, and `registered_identifier` comparison.

**Sibling providers & surfaces checked:**
- **Linear**: always supplies ticket keys (`LOO-123`) → stored in `tracker_items.identifier`, `work_links.external_identifier`, `tasks.issue_identifier`. Unchanged on display and search.
- **Asana**: has no ticket keys → stores `NULL` in all three columns; displays shortest unique hex prefix in CLI (`Task.identifier`, `work_label`) and `tracker.identifier = null` on wire (`Work`), fixing middle-of-ID substring search leakage in Desktop `WorkTreeProjection.swift`.
- **Unlinked Work (Personal root, Repo roots, Areas, Tasks)**: stores `NULL` in `tasks.issue_identifier`; `Work.tracker = null`; display labels derived via `work_tree::label` / `children::short_task_id`.
- **Hub sync (mixed versions)**: `PlanField` for `tasks` does not carry `issue_identifier`; tracker keys travel on `work_links` as `PlanField::ExternalIdentifier(Option<String>)`. Older peers already `COALESCE(l.external_identifier, 'lf-' || ...)` on receive. No Hub protocol version bump needed.
- **Desktop & Mobile (Swift)**: zero code changes required — `Work.tracker?.identifier` is already optional (`String?`) and `TaskCheckout.issue_identifier` remains a derived non-null `String`.

## Boundaries & security

- **Query-plan / scale limits**: `tasks` rebuild runs once inside `BEGIN EXCLUSIVE` with `PRAGMA foreign_keys = OFF` and `PRAGMA legacy_alter_table = ON`, preserving `rowid`, every column, all 20 indexes (including `idx_tasks_issue_identifier`), and all triggers (verified by `planning_update_triggers_compare_every_column`). `tracker_items` rebuild preserves its 3 indexes and 4 triggers. Read-time label derivation in `work_detail::planning_tree` adds 0 extra queries for titled/named/linked Work and only a bounded primary-key prefix range seek (`id >= prefix AND id < prefix||'~'`) for untitled unlinked Work; `pr_attributions` stays scan-free (`growing_scans` empty).
- **Recovery / downgrade**: `-- breaks:` records `reader_floor = 'nullable_issue_identifier'`. Older binaries refuse to open an upgraded store with `store.migration_error` rather than crashing mid-read on `NULL`. Upgrade note advises keeping a pre-upgrade backup of `~/.lf/loopflow.db` if rollback is needed.
- **Security review**: Not needed — purely local SQLite schema/display-label cleanup; touches no auth, secrets, credentials, sandboxing, or outbound network data.

## What goes

**Deleted symbols & tests:**
- `loopflow_storage::planning::local_identifier` (`rust/loopflow-storage/src/planning.rs`)
- `loopflow_execution::linear::local_identifier` re-export (`rust/loopflow-execution/src/linear/mod.rs`)
- `local_identifier_matches_the_task_identifier` test (`rust/loopflow-execution/src/ops/tracker.rs`)
- Synthetic placeholder generation in `work_records.rs` (`apply_work`, `project_link`), `children.rs` (`create_task_in`), `planning_write.rs` (`ensure_record("waves")`), `asana/mod.rs` (`issue_unchecked`), and `store_revision_repository_plans_insert` trigger.

**Exclusions (explicitly left alone):**
- `work_shadow_preflight.rs` — runs exclusively before historical `unify_work_tree` migration where `issue_identifier` is still `NOT NULL`.
- `WorkSelector::parse` stripping `lf-`, Desktop `PreparedQuery` stripping `lf-`, and `canonical_task_identifier` handling `lf-<hex>` — kept so pasted/bookmarked `lf-<hex>` references keep resolving.
- Existing historical migrations on `origin/main` — immutable.
- Wire DTOs (`Work`, `TrackerBinding`, `TaskCheckout`) and Swift code — already compatible with no changes.

## Passes

1. **Migration + schema & trigger integrity (proves migration safety first)**
   - Run `uv run python scripts/new_migration.py nullable_issue_identifier`.
   - Rebuild `tasks` (`issue_identifier TEXT`) and `tracker_items` (`identifier TEXT COLLATE NOCASE`), recreate every index and trigger verbatim (except `store_revision_repository_plans_insert` omitting `issue_identifier`), clear synthetic placeholders across `tasks`, `tracker_items`, and `work_links`, and add `-- breaks:` header + `release/unreleased/nullable-issue-identifier.md`.
   - Verify immediately with `uv run python scripts/check_migrations.py`, `uv run python scripts/schema_page.py --check`, and `cargo test -p loopflow-storage --lib sqlite::revisions::tests::planning_update_triggers_compare_every_column`.
2. **Model & storage write/read cutover**
   - Change `WorkValue::TaskIdentifier(Option<String>)` (`loopflow-model`) and `TrackerItem.identifier: Option<String>` (`loopflow-storage/src/planning.rs`); delete `planning::local_identifier`.
   - Update all storage writers (`work_records.rs`, `children.rs`, `planning_write.rs`, `linear_events.rs`) to stop writing synthetic placeholders.
   - Update all storage readers (`children.rs`, `work_detail.rs`, `work_tree.rs`, `tracker_actions.rs`, `pr_attributions.rs`, `runs.rs`, `sessions.rs`, `session_events.rs`, `machine_records.rs`, `reconcile_repository/checks.rs`) to handle `NULL` and derive display labels at read time.
   - Add migration & storage unit tests covering: upgrading a pre-migration store containing `My Work`, repo roots, `'work:' || id` Areas, `'lf-' || hex` Tasks, Asana Tasks, and Linear Tasks (`LOO-1`); asserting afterwards that no row has `issue_identifier IS NOT NULL AND external_issue_id IS NULL` and no Asana row keeps a key; verifying `reader_floor` blocks older builds; verifying `work_list`, `work_detail`, `merged_pr_attributions`, `pending_sync`, and `reconcile_repository` with `NULL` `issue_identifier`.
3. **Execution providers (Asana & Linear) + test & fixture verification**
   - Update `asana/mod.rs`, `linear/mod.rs`, `ops/linear.rs`, `ops/tracker.rs`, and affected tests (`history_tests.rs`, `asana_planning_tests.rs`, `work_tree.rs`, `reconcile_repository/tests.rs`, etc.).
   - Run focused `loopflow-storage`, `loopflow-execution`, and `loopflow` tests covering planning, Asana/Linear sync, session history, survival attribution, and repository reconciliation.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Challenged constraint — one `-- breaks:` migration instead of the brief's expand → wait → contract.** Kept as planned. `-- leaving:` cannot express "column stays, becomes nullable", and the staged form would keep writing placeholders for 30 days. `work_owned_project_actions.sql` (PR #2238) is unreleased and already sets a reader floor, so a store upgraded to the next release is already unreadable by prior builds; this migration adds no further downgrade loss if it ships in that same release. If #2238 releases first, this becomes a second fail-closed step — say so in `release/unreleased/nullable-issue-identifier.md`. It is one of three `-- breaks:` in 174 migrations.
- **Separate outcome — drop `tasks.issue_identifier` and read the key from `work_links.external_identifier`.** `project_link` projects four link fields onto `tasks` together (`external_issue_id`, `issue_identifier`, `planning_url`, `planning_team_id`) and the link-saving statement in `work_records.rs` copies `w.issue_identifier` back onto `work_links`, so the key has two writers. Removing one of the four alone would split the projection; removing all four is a staged column drop touching 20+ read sites.
- **Note — mixed-version Asana peer.** A peer on an older build can sync an Asana link carrying `external_identifier = 'lf-<32hex>'`; this build would show it as the key. No Asana link exists in the live store. If one appears, clear it where the link is received, not at read time.
- **Note — `children.rs` `task_candidates_in` title fallback** `COALESCE(t.issue_title, t.issue_identifier, t.id)` shows the full ID for an untitled unlinked Task (previously `lf-<32hex>`). The live store has zero untitled unlinked Tasks; leave unless seen.

## Docs

- `release/unreleased/nullable-issue-identifier.md` — fail-closed upgrade note covering stopping older processes, backing up `~/.lf/loopflow.db`, the placeholder cleanup and reader-floor bump (`store.migration_error`), and upgrading Asana peer Machines together. No other user-facing docs change (`docs/work.md`, `docs/surfaces.md`, `docs/server.md`, and `docs/dev/planning.md` already describe derived Work ID prefixes, `lf-<hex>` selector matching, and optional tracker identifiers).
