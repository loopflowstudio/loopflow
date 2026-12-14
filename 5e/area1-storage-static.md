# Area 1 (static half) — Storage, migrations & query plans

Audit of HEAD `4b3d2384a5`, read-only. No cargo, no live store, no test run.

**How the schema facts here were derived.** The 165 migration `.sql` files were replayed in catalog order into an in-memory SQLite (Python `sqlite3`, SQLite 3.50.4, empty database) to get the HEAD schema: 135 tables, 343 indexes, 511 triggers, 7 views. Catalog order came from the same `git log origin/main --first-parent --diff-filter=A` that `migration_build.rs:125-138` runs. Every "replay" claim below means that empty-database replay; it says nothing about row data. `uv run python scripts/check_migrations.py` and `scripts/schema_page.py --check` both ran without a cargo build and exited 0.

Paths are relative to the repo root; `mig/` abbreviates `rust/loopflow-storage/src/migrations/`.

---

## Findings

### [P1] Storage admits an older build to a migrated store; nothing in the schema gate fails closed
- Claim: After cutover, a pre-cutover `lf` binary (kept beside the backups for rollback, or still referenced by a stale hook, launchd holder or long-lived Run worker) opens the migrated `loopflow.db` read-write and commits with pre-Step-6 semantics. The cutover plan (subplan-cutover.md C.2.1) requires proof that "old binaries cannot reopen/write after cutover (protocol/schema gate fails closed)". The storage layer provides the opposite guarantee by design.
- Evidence:
  - `rust/loopflow-storage/src/migration_runner.rs:1316-1318` — `if applied.starts_with(&known) { return Ok(&[]); }`: a ledger that extends past this build's head owes nothing and validates.
  - `migration_runner.rs:3447-3468` test `a_newer_tail_changes_nothing_this_build_validates` pins it, including a newer tail that drops an index and a column.
  - `migration_runner.rs:1057-1073` `carry_reader_floor`: "the new row repeats the ledger's newest floor so those builds stay admitted past additive migrations". No migration after `0.14.11.001_release.sql` writes `reader_floor`; none of the 7 pending ones does.
  - `rust/loopflow-storage/src/sqlite.rs:368-369` refuses only the other direction (store behind the build).
  - `docs/dev/reference.md:117`: "Any build opens a store whose history extends its own".
  - One concrete skew: `mig/work_create_receipt_kind.sql:1` rewrites `creation_receipts.kind` to `work.create`; an old writer keeps inserting `task.create`. `sqlite/creation.rs:223` compares kind and fingerprint by `request_id`, so a retry that crosses binaries is refused as stale rather than deduplicated. That fails safe, but it shows the two builds disagree on a live row.
- Status: VERIFIED-BY-READING for the storage gate. INFERRED for the damage: I did not trace the pre-cutover binary's write paths, and I did not check whether a process-level fence (server socket, protocol revision 35) keeps an old binary from reaching the store at all. That belongs to the area that owns writer exclusion.
- Smallest check: point the pre-cutover binary at a migrated copy (`LF_HOME=<copy> <old lf> work ls`, then one write command). The plan needs a refusal. From the code I expect it to open and write.

### [P2] The settings migration's host-local key list disagrees with `host_local_setting`; a misclassified row wedges Hub paging for its channel
- Claim: `personal_root_key_settings_usage_rollups` classified settings as Machine-local with a hard-coded SQL list. The Rust predicate that every later read enforces is wider. A setting the SQL called portable but Rust calls host-local was written to `work_settings` and queued in `plan_changes`. It cannot leak (the outbound reader rejects it), but the rejection is an error for the whole page, so that channel stops serving and uploading.
- Evidence:
  - SQL list, `mig/personal_root_key_settings_usage_rollups.sql:536-541`: exact matches on `'chrome','paste','hub','repo_root','portfolio','stream',…,'context.paste','machine.jobs'`, with `GLOB 'x.*'` only for `pools, forward, ondemands, connections, approvers, scratch, session, logs`.
  - Rust, `rust/loopflow-model/src/plan.rs:47-75`: `["chrome"|"paste"|"hub"|"repo_root"|"workspaces_dir"|"portfolio"|"stream", ..]` (any sub-path) and `["machine", "jobs"|"public", ..]`.
  - Keys the SQL calls portable and Rust calls host-local: `workspaces_dir` (absent from the SQL in the same commit `0c85961b13` that put it in Rust), any sub-key of `portfolio` (an object, `config/catalog.rs:364`), `hub`, `stream`, `chrome`, `paste`, `repo_root`, and `machine.public` (added to Rust on 2026-12-11, `3b6fd28d8b`).
  - Outbound read: `sqlite/work_records.rs:484-486` calls `validate_setting_key(key)?`, which returns "is Machine-local" (`work_records.rs:203-210`).
  - Propagation: `sqlite/plan_carriers.rs:430-434` `Err(error) => return Err(error)` inside `push_record`, called from `plan_records_since` (`:976-983`, the Hub serving a spoke) and `pending_plan_records` (`:496`, a spoke staging its upload).
  - The migration queued every setting: `…usage_rollups.sql:573-575` inserts a `plan_changes` row per `work_settings` row.
  - `config/catalog.rs:536` pins Rust against the catalog. Nothing pins the SQL list against Rust.
- Status: VERIFIED-BY-READING for the divergence and for the error reaching `plan_records_since`/`stage_plan_upload`. INFERRED that a live store holds such a row (personal-scope keys are unlikely in Wave settings, which is where pre-migration `work_settings` rows came from) and that `server/plan_sync.rs` does not skip the record — I did not read its error handling.
- Smallest check, on each migrated copy:
  ```sql
  SELECT work_id,key FROM work_settings
  WHERE key IN ('workspaces_dir','machine.public') OR key LIKE '%.workspaces_dir'
     OR key GLOB 'portfolio.*' OR key GLOB 'hub.*' OR key GLOB 'stream.*'
     OR key GLOB 'chrome.*' OR key GLOB 'paste.*' OR key GLOB 'repo_root.*'
     OR key GLOB '*.portfolio.*' OR key GLOB '*.hub.*';
  ```
  Zero rows on both Machines closes it. Any row: move it to `local_work_settings` and delete its `plan_changes`/`plan_unsent` entries before enabling sync.

### [P2] Query-plan pins cannot see history tables or 20-odd growing tables, and their statistics are not harvested from a HEAD-migrated store
- Claim: A hot read that scans `history.session_history`, `history.turns`, `machine_records` or any table outside the `GROWING` list passes every plan test. The plan's C.1.2 step ("harvest `sqlite_stat1` from both migrated DBs and run `query_plans.rs`") is not what the test does today.
- Evidence:
  - `rust/loopflow-storage/src/query_plans.rs:341-346`: a step counts only if it starts with `SCAN ` and the table or its alias is in `GROWING`.
  - `query_plans.rs:16-42` `GROWING` (25 tables) omits `machine_records`, `pull_requests`, `pr_landings`, `ci_incidents`, `task_comments`, `tracker_actions`, `tracker_items`, `tracker_events`, `work_links`, `plan_changes`, `plan_unsent`, `session_export_changes`, `creation_receipts`, `creation_dispatches`, `command_answers`, `desktop_shells`, `held_terminals`, `task_summaries`.
  - History is an attached database (`history.rs:451-456`); its tables are never in `GROWING`. Session events — 283,304 rows on the measured store per `query_plans.rs:44-46` — now live there.
  - `query_plans.rs:44-80`: `MEASURED` is a hand-assembled composite from November 12–18 and December 4–8 stores, with estimated rows ("is estimated from", "are estimated at"). It carries no rows for `session_threads`, `work_moves`, `work_settings`, `task_events` or `machine_records`.
  - Not detected by construction: `USE TEMP B-TREE FOR ORDER BY`, and a `SEARCH` on a low-selectivity index.
- Pinned (a `growing_scans` assertion exists): machine.state (`sqlite/machine_state.rs:386-540`), work.show (`sqlite/work_detail.rs:434-536`), work.ls (`query_plans.rs:640-673`), session lookups and steer reads (`query_plans.rs:560-616`, `sqlite/steers_tests.rs`), machine Sessions (`query_plans.rs:535`), Run admission and Run reads (`sqlite/run_admission.rs`, `sqlite/runs.rs`), usage rollups (`sqlite/usage_rollups.rs:1291`), Hub changes and unsent fields (`query_plans.rs:914`), hook boundaries (`loopflow/src/server/boundary.rs:1049-1118`), Session recovery and idle.
- Not pinned, or pinned only nominally: transcript and event pages (`sqlite/session_events.rs:643-748` reads `history.session_history`; no `growing_scans` in that file, and the detector could not flag it anyway), the usage/turn windows in `sqlite/sessions.rs:1625-1700` that join `history.turns` and `machine_records`, tracker outbox reads beyond `a_tracker_pass_reads_its_queue_by_index`, PR/landing reads outside the workspace-delivery test.
- Status: VERIFIED-BY-READING for the detector and the composite statistics. The unpinned list is by absence of `growing_scans` calls, not by planning each query.
- Smallest check: after the rehearsal's `ANALYZE` on a migrated copy, run `EXPLAIN QUERY PLAN` for the traced statements of `session_history` paging and `lf usage`, and grep the output for `SCAN session_history`, `SCAN turns`, `SCAN machine_records`. Separately, replace `MEASURED` with the harvested `sqlite_stat1` and rerun `cargo test -p loopflow-storage --lib query_plans::`.

### [P2] A Work move in flight across `single_writer_run_session_steer_move` loses its receipt idempotency
- Claim: A move that was `sent` on the source and already `arrived` on the target when each Machine migrated got two unrelated random move IDs. The source re-sends under its ID; the target finds no receipt for it and records a second arrival instead of returning the first.
- Evidence:
  - `mig/single_writer_run_session_steer_move.sql:874-878`: `SELECT id,'move_'||lower(hex(randomblob(16))),… FROM task_moves`, then `json_set(packet_json,'$.task.move_id',move_id)`.
  - `sqlite/work_moves.rs:148-162` `record_arrival_here`: `if let Some(receipt) = receipt_in(&tx, move_id)? { return Ok(receipt); }` is the only repeat guard, keyed on move ID.
- Status: INFERRED. The ID divergence is read; I did not trace whether the arrival handler re-applies the stale packet's pause/open/claim state over newer target state. The migration is already applied on the live stores, so this is a data question now.
- Smallest check, on both copies: `SELECT work_id,state,from_machine_id,to_machine_id FROM work_moves WHERE state IN ('leaving','sent');` Zero rows on both closes it.

### [P2] The runner's automatic backup covers `loopflow.db` only; `history.db` upgrades in place on first open
- Claim: Rolling back by restoring the runner's own `loopflow.db.backup-*` pairs an old state store with a `history.db` that the new build has already upgraded and appended to. The plan's rollback only holds if the manual two-file snapshot (C.2.2) is what gets restored.
- Evidence:
  - `migration_runner.rs:540-607` `backup_before_migration` snapshots `path` (the state store) alone; `:524-526` then `prune_migration_backups(path, 1)` keeps a single generation.
  - `history.rs:520-549` `upgrade` runs on any writer open, sets `user_version` to 7 and inserts a random `history_meta.generation`, with no backup.
  - `mig/pre_5c_run_session_history_hygiene.sql:1-2`: rollup buckets are stamped with that generation.
- Status: VERIFIED-BY-READING for what is and is not backed up. INFERRED for the consequence (an older build reading a version-7 history file; rollups stamped with a generation the restored store never saw).
- Smallest check: in the rollback rehearsal, restore only `loopflow.db` from the runner's backup, open with the pre-cutover binary, and run `lf usage` and one transcript read.

### [P2] `unify_work_tree` converts only Waves at a selected repository; the rest keep no Work row and lose their pending sync entries
- Claim: A Wave whose `repo` has no `repository_plans` row with `selected=1` gets no `tasks` row. Its Tasks are re-parented to the repository root, its pending `plan_unsent` and `plan_changes` entries are deleted, and Sessions bound to it keep a `wave_id` no Work answers to. The `waves` row survives (leaving), so nothing is destroyed, but the Work tree no longer shows it.
- Evidence:
  - `mig/unify_work_tree.sql:256`: `FROM waves w JOIN repository_plans r ON r.repo=w.repo AND r.selected=1`.
  - `:264-272` falls back to `t.repository_id` as parent.
  - `:584-589` carries `plan_changes` only through `plan_work_owners`, which holds only converted Waves (`:569`); `:636` `DELETE FROM plan_unsent WHERE owner_table IN ('waves','projects')`.
  - `work_shadow_preflight.rs:19-20` states the rule: "every repository gets a root, but only selected repositories get Waves".
- Status: VERIFIED-BY-READING for the SQL; the behaviour is deliberate. INFERRED that either live store has such a Wave.
- Smallest check, on both copies: `SELECT w.id,w.name,w.repo FROM waves w WHERE NOT EXISTS(SELECT 1 FROM tasks t WHERE t.id=w.id);` and `SELECT count(*) FROM agent_sessions s WHERE s.wave_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM tasks t WHERE t.id=s.wave_id);`

### [P2] `docs/dev/schema-inventory.md` is nine days and fourteen tables behind HEAD
- Claim: The document presented as "the cutover map" omits five tables the cutover creates or depends on, so an identity check built from it skips them.
- Evidence:
  - `docs/dev/schema-inventory.md:3-4`: "migration replay at `3ba7c6859a…`" (2026-12-05), "accounts for 121 tables".
  - Replay at HEAD: 135 tables. Absent from the document: `creation_dispatches`, `plan_epoch`, `run_attempts`, `session_threads`, `work_attend_receipts`.
  - Nothing in the document names a table or `table.column` that HEAD lacks.
- Status: VERIFIED-BY-READING (document text against the replayed schema).
- Smallest check: `grep -c run_attempts docs/dev/schema-inventory.md` returns 0.

### [P3] `pre_5c_run_session_history_hygiene` marks every open stop on a replaced Run as closed by Work finish
- Claim: The backfill sets `closed_by_work_finish=1` for any open stop whose Run has `replaced_at`, whatever replaced it. If such a Run is still the Work's newest primary and the Work is later finished and reopened, `restore_reopened_work_execution` re-creates a checkpoint the Run had been moved away from.
- Evidence: `mig/pre_5c_run_session_history_hygiene.sql:53-62` (comment: "Only a stop that Work completion closed can be restored on reopen"; the `UPDATE` filters only on `replaced_at IS NOT NULL`), and the restore at `:88-100`.
- Status: INFERRED — I did not enumerate what else sets `runs.replaced_at`.
- Smallest check: `SELECT count(*) FROM run_steps s JOIN runs r USING(run_id) WHERE s.closed_by_work_finish=1 AND NOT EXISTS(SELECT 1 FROM finished_tasks f WHERE f.id=r.task_id);`

### [P3] `creation_dispatches` has no pruning and no secondary index
- Claim: The table grows by one row per dispatched creation, forever. Every read today is by primary key, so nothing is slow yet.
- Evidence: `mig/creation_dispatches.sql:1-7`; the only statements are `sqlite/creation.rs:151` (`WHERE request_id=?1`) and `:172` (insert). `work_attend_receipts` by contrast prunes at 7 days (`sqlite/work_local.rs:63`); that delete is a table scan, bounded by the 7-day window.
- Status: VERIFIED-BY-READING.
- Smallest check: `grep -rn creation_dispatches rust --include='*.rs'` shows no `DELETE`.

---

## Verified sound

Each item names where it is enforced and what pins it. "Replay" means the empty-database replay described at the top.

- **Catalog order is the same from Git and from the packaged file.** The first 29 slugs from `git log origin/main --first-parent` match `rust/loopflow-storage/migration-order.txt` line for line; later slugs append in merge order (`migration_build.rs:147-171`). This checkout is a shallow clone, so the build takes the packaged-plus-appended path. Pinned by `merge_order_follows_origin_main_and_counts_a_move_as_an_addition`.
- **A migration batch is atomic and checked before commit.** `migration_runner.rs:369-400` sets `foreign_keys=OFF`, opens `BEGIN EXCLUSIVE`, and rolls back on any error; `:346-352` runs `foreign_key_check`, `quick_check` and JSON-column validation inside the transaction. Pinned by `a_fresh_database_applies_the_whole_chain_once` (`:4493`). Because FKs are off, no `DROP TABLE` in a rebuild cascades.
- **No rebuild lost a trigger, index, column or FK it should have kept.** Replay, diffing `sqlite_master`, `table_xinfo` and `foreign_key_list` before and after each of the 44 migrations from `task_summaries` on. The `tasks` rebuild (`personal_root_key_settings_usage_rollups.sql:75-76`) lost nothing and changed only `repository_id` to nullable. `workspace_shell_ownership` copies all nine columns, recreates three indexes and three `store_revisions` triggers, and changes only `task_id` to nullable. The `session_events`/`session_inputs` split drops five `session_capture_*` indexes and two `preserve_capture_*` triggers and replaces each with a `session_input_*` equivalent. `plan_changes`, `store_revisions` and `agent_limit_recoveries` rebuilds restore their triggers.
- **The HEAD schema has no dangling foreign key.** Replay: every `foreign_key_list` parent exists; `foreign_key_check` on the empty chain is clean. The rename at `single_writer…sql:492` re-pointed `agent_sessions.current_capture`, `session_events.captured_event` and `processes.attachment_exit_seq` at `session_inputs`; the last is nulled at `:491` and only ever written as NULL afterwards (`sqlite/retention.rs:133`).
- **Foreign keys are on for every writing connection.** `sqlite.rs:137` in `configure_write_connection`, called at both writer opens (`sqlite.rs:735` and `:795`). Read-only opens set `query_only` (`sqlite.rs:352`, `:461`). `history.db` declares no foreign keys. The runner restores the pragma (`migration_runner.rs:390-395`).
- **Production code never deletes or replaces a row that history hangs from.** `tasks` cascades to `runs → run_steps → agent_limit_recoveries`, `workspaces`, `pull_requests`, `task_events`, `work_local`, `work_moves`; `agent_sessions` cascades to `session_threads` and `session_activity`. I confirmed in SQLite that `INSERT OR REPLACE` fires those cascades. Grep over `rust/**/*.rs` outside tests finds no `DELETE FROM` on `tasks`, `agent_sessions`, `runs`, `workspaces`, `projects`, `waves` or `repository_plans` except `work_shadow_preflight.rs:210` (inside the migration, FKs off), and `REPLACE INTO` only on `task_primary_sessions`, `plan_changes` and `command_answers`, none of which has FK children. `session_inputs` rejects deletes by trigger (`single_writer…sql:812-813`).
- **Every table either moves a `store_revisions` domain on insert, update and delete or is listed as never displayed.** Pinned by `store_revisions_cover_every_table` (`sqlite/revisions.rs:179`). Replay confirms `runs`, `run_steps`, `run_attempts`, `workspaces`, `work_local`, `work_links`, `work_moves`, `work_settings`, `local_work_settings`, `desktop_shells` and `session_inputs` all carry the three triggers.
- **Planning update triggers compare every column.** Replay, comparing each `WHEN` clause against `table_xinfo`: `store_revision_tasks_update` names all columns including `sync_channel`, `short_name`, `superseded_by_id`, `remote_url` (`work_modalities_and_sync_channel.sql:24-72`); `work_local`, `work_links`, `work_settings` (including `cleared_at`), `workspaces`, `pull_requests` and `usage_daily_rollups` (including `history_generation`) miss none. `runs` omits only `ended_at`, a generated column over columns it does compare (`single_writer…sql:66-68`).
- **The seven pending migrations are additive or idempotent.** Two new tables (`creation_dispatches`, `work_attend_receipts`), one new column and two partial indexes on `agent_sessions`, one idempotent `UPDATE` (`work_create_receipt_kind`), four `-- leaving:` marks and no SQL (`retire_step6_remnants`), and the `desktop_shells` rebuild above. None drops data.
- **Staging rule holds today.** `check_migrations.py` exits 0. Of 122 active `-- leaving:` members, none is past due on 2026-12-14. The first 44 (LOO-730, 836, 928, 954, 965 — including `processes`, `session_steers`, `steer_deliveries`, `provider_accounts`) become droppable on 2026-12-18; LOO-938 and LOO-971 on 12-20; the rewrite's own (LOO-1273, 1274, 1279) between 2027-01-05 and 01-13.
- **`SCHEMA.md` is exact.** `schema_page.py --check` exits 0; against the replay it names all 134 application tables and no `table.column` HEAD lacks. It omits `schema_migrations` and the views by design.
- **What crosses to the Hub is a closed field list.** `sqlite/work_records.rs:449-560` is the only outbound reader. Columns that cross:
  - `tasks`: `parent_task_id`, `short_name`, `issue_title`, `issue_description`, `planning_rank`, `planning_assignee`, `planning_due_date`, `planning_deleted_at`, `planning_branch_name`, `planning_state`, `COALESCE(abandoned_at, planning_completed_at)`, `abandon_reason`, `superseded_by_id`, `planning_pull_request` (number, URL, phase), `remote_url`.
  - `work_settings`: owner, key, `value_json` or a clearing tombstone — after `validate_setting_key`.
  - `work_links`: `work_id`, `domain`, `provider`, `external_kind`, `external_id`, `external_identifier`, `external_url`, `external_scope_id`, `config_json`, `unlinked_at`.
  - `work_memories`: owner, `body`, `source`, `created_at`, `retired_at`.
  - `task_comments`: `task_id`, `body`, `author`, `created_at`.
  - `usage_daily_rollups`: key (Machine ID, day, Work ID, skill, agent — `plan.rs:232-246` rejects path-shaped skill and agent names) and eleven counters (`plan.rs:503-518`); `history_generation` does not cross.
  - Never read by that function: `work_local` (attend, holds, completion request), `local_work_settings`, `workspaces` (checkout paths), `runs`, `run_steps`, `run_attempts` (PIDs), `agent_sessions`, `session_*`, `work_moves`, `task_auto`, `work_attend_receipts`, `creation_*`, `provider_tokens`, `tasks.worktree`/`branch`/`checkout_machine_id`/`primary_session_id`.
  - Pinned by `hub_serialization_never_leaks_machine_local_facts` (`sqlite/plan_carriers.rs:3229-3572`): an independent field allowlist plus fourteen sentinels (repo path, checkout path, token and its ciphertext, pin time, pause and auto authors, Session, Workspace ID, Run ID, receipt request and fingerprint).
- **Trigger bodies added by the rewrite plan by index.** Replay with `EXPLAIN QUERY PLAN`: `run_step_register_session` (unique index on `run_steps.lf_process_id`), `detach_primary_run_from_workspace` (`runs_live_primary_workspace`), the reopen restore (`runs_work`), `finished_tasks` and `work_released_waves` lookups (primary key on `tasks`), `task_session_membership` (`tasks_parent`, then `conversation_task_inventory`), `session_export_changes` `MAX(position)` (rowid), Hub pages (`plan_changes_repo`, `plan_unsent` primary key). These are unanalyzed plans on an empty database.

---

## Gaps

- **No row data.** Everything about what the migrations did to real rows is argued from SQL. The SQL checks above are written to be run on the rehearsal's migrated copies; none has been run.
- **The already-applied rewrite migrations cannot be re-observed.** `single_writer…`, `unify_work_tree` and the rest ran on the live stores days ago. Whether steps were dropped by the inner join at `single_writer…sql:177-181` (a `graph_process_steps` row with no `graph_processes` parent) can only be answered from a pre-migration backup: compare `count(*)` of `graph_process_steps` with `run_steps WHERE lf_process_id IS NOT NULL`.
- **Shared `seq` ordering after the events/inputs split.** `session_events` and `session_inputs` each continue from their own maximum `seq` (`single_writer…sql:493-544`). I did not find a reader that orders the two together by `seq`, but I did not read all of `sqlite/sessions.rs` (2,000+ lines of windowed SQL) to prove there is none.
- **`steer_delivered` is listed as never displayed** (`sqlite/revisions.rs`, "Chat delivery watches commits via `read_stream::Watch::Database`") while `sqlite/steers.rs` reads it for steer pages and recipients. I did not trace whether any revision-keyed served read shows delivery status and would go stale.
- **Released-writer behaviour.** Several migrations keep triggers for "released writers" that insert or replace legacy rows (`workspace_run_admission.sql:1-2`). I did not read any released binary's SQL, so I cannot say whether one issues `INSERT OR REPLACE INTO tasks`, which would cascade-delete Run history.
- **`server/plan_sync.rs` and `server/outbox.rs` were not read.** The Hub claims rest on the storage serializer being the only source of wire records; a second serializer in the server would not be covered. `sync_unsent` does not exist at HEAD — the table is `plan_unsent`.
- **`scripts/due_removals.py`** shells out to `lf task status <ID> --json` and `lf task run <ID> -a claude` (`:72`, `:103`). `task` survives as an alias of `work` (`loopflow/src/lf/mod.rs:641`); I did not check that `status` and `run` still exist beneath it after CLI v2. I did not run the script because it opens the live store.
- **Source builds without Git.** With no `.git` and no `LOOPFLOW_MIGRATION_ORDER`, `build.rs:74-82` orders by `migration-order.txt` alone, which lists 29 of 73 slugs; the other 44 would sort by name and be marked unmerged. I did not establish whether any cutover build is made that way.
- **Query plans were not planned against measured statistics.** My `EXPLAIN` runs used an empty, unanalyzed database.

Temporary files from the replay lived under `/tmp/a1audit` and `/tmp/a1_order.txt` and have been removed.
