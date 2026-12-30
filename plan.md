# Plan: Make planning writes stay fast as the plan grows (LOO-541)

## Outcome & demo

**Outcome:** A Task write costs roughly the same at 2,000+ Tasks as at 20, whether top-level or inside a linked tracker Project, so large repositories stay responsive.

**Re-measurement on HEAD (`8f36c8f97`):**
- October 2026's primary bottleneck (`planning_peer_changes` and per-Task Git planning exchange: 70 s for 256 Tasks, ~2.7 s/write at ~900) is already gone — retired by `plan_hub` (`LOO-938`) and `work_plan_carrier` (`LOO-1187`).
- `lf-world`, `DesktopPerformanceTests`, and `WorkspacePerformanceTests` were removed in PR #2007 (`e804e652f`), so no 2,048-Task `lf-world` recipe is viable or needed here.
- **What still scales linearly O(N):** `store.create_task` (`create_task_in`) still calls `planning_order::next_rank`, which runs `scope_for_work` + recursive `placement_subtree` across every Task in the board to compute `COALESCE(MAX(t.planning_rank)+1, 0)`. Measured in debug on HEAD (with 2,000 `work_links`, `plan_changes`, and `ANALYZE`):

| Operation | N = 20 | N = 2,000 (1k/scope) | N = 5,000 (2.5k/scope) | Scaling |
|---|---:|---:|---:|---|
| `create_task` (repo root) | 2.90 ms | 10.57 ms | 12.99 ms (`placement`: 8.80 ms) | **O(N)** |
| `create_task` (linked Project) | 4.09 ms | 8.55 ms | 24.36 ms (`placement`: 17.80 ms) | **O(N)** (2× worse: correlated `work_links` check per node) |
| `save_work` (create) | 1.79 ms | 1.50 ms | 1.59 ms | O(1) |
| `edit_task` / `save_work` (update) / `delete_task` | — | 0.43–0.76 ms | — | O(1) |
| `plan_carriers` upload/receive/ack/pull/import (2 new Tasks) | — | 0.13–0.66 ms (`receive`: 2.6 ms/Task) | — | O(1) per changed record |
| `enqueue_tracker_creations` / `unconfirmed_tracker_actions` / `sync_status` | 0.05–0.15 ms | 0.06–0.14 ms | 0.06–0.32 ms | O(1) / O(unbound) |

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-storage --lib \
  'query_plans::tests::local_planning_writes_read_the_task_by_index|planning_order::tests::|linear_events::tests::project_board_and_order_follow_the_work_tree|task_content::tests::rank_edits_stay_within_repository_and_project_membership' \
  < /dev/null
uv run python scripts/check_migrations.py
```
Must pass with:
1. `next_rank` planning as `SEARCH tasks USING INDEX tasks_sync_channel_rank (sync_channel=?)` (single-row `SeekLE` MIN/MAX seek, unanalyzed and analyzed).
2. `create_task` executing zero growing-table scans (`growing_scans(...).is_empty()` without filtering to `tasks`) and O(1)/O(log N) work at 2,000 Tasks vs 20 Tasks (both repo-root and linked-Project boards).

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
|---|---|---|
| `planning_peer_changes` / Git planning exchange | `deleted` (already retired in `LOO-938` / `LOO-1187`) | Replaced by `plan_changes`, `plan_unsent`, and hub sync. |
| `lf-world` 2048-Task recipe / `DesktopPerformanceTests` / `WorkspacePerformanceTests` | `deleted` (already removed in PR #2007) | Not resurrected; Desktop boundary benchmarks live in `ServerPerformanceTests.swift`. |
| `tasks.planning_rank` | `survives` | Non-negative `u32` ordering key (`ORDER BY planning_rank, id`), synced as `PlanField::Rank`. |
| `tasks.sync_channel` | `survives` | Canonical repository channel (replaces leaving `tasks.repository_id` per `SCHEMA.md`). |
| `planning_order::next_rank` | `collapsed` | Drops `scope_for_work` + `placement_subtree` walk; becomes a single `COALESCE(MAX(planning_rank)+1, 0)` query partitioned by `sync_channel`. |
| `planning_order::scope_for_work` / `ancestry::placement_subtree` | `survives` | Still owns board membership for explicit reorders (`reorder_in`), tracker order reconciliation (`observe_in`), initial project link order (`send_local_order_in`), and tracker queries. No longer called on Task creation. |
| `ancestry::nearest_area` CTE alias `l` | `collapsed` | Rename `lineage l` → `lineage ancestor` so `query_plans::growing_scans` stops confusing it with `work_links l`. |
| `work_records::save_issue_link` on new Tasks | `survives` | Skip in `planning_write::record_change` when a newly created Task has no tracker identity (`TaskLinearId`/`TaskIdentifier`/`TaskUrl`/`TaskTeam`), saving two no-op statements per local creation. |

**Migration-only piece (additive, no new table or column):**
- `tasks_sync_channel_rank`: partial index `ON tasks(sync_channel, planning_rank) WHERE id <> sync_channel AND short_name IS NULL AND planning_deleted_at IS NULL` in one Task migration created via `uv run python scripts/new_migration.py task_sync_channel_rank`.

## Source of truth & affected surfaces

- **Canonical record:** `tasks.planning_rank` partitioned by `tasks.sync_channel` (always equal to `repository_id` via migration backfill and `task_sync_channel_insert` / `task_sync_channel_insert_matches` / `task_sync_channel_is_fixed`).
- **Why repository-wide `MAX(planning_rank)+1` is correct for every board:** Every board `B` (repo root, unlinked Area, linked Linear/Asana Project, or nested subtask tree) is a subset of its repository `sync_channel` `R` (`B ⊆ R`). Therefore `max(B) + 1 ≤ max(R) + 1`, guaranteeing every newly created Task appends strictly after every existing Task on its board without traversing the tree.
- **Consumers checked:**
  - `create_task_in` (`rust/loopflow-storage/src/sqlite/children.rs`): calls `planning_order::next_rank(conn, &input.repository_id)` instead of `next_rank(conn, parent)`.
  - `work_list` (`work_tree.rs`), `planning_tree` (`work_detail.rs`), `members_in` (`planning_order.rs`): all order by `(planning_rank, id)` — only relative order matters.
  - `reorder_in` / `observe_in` (`planning_order.rs`): load `members_in`, interpret requested rank as 0-based slice index, and renumber the board `0..k` via `apply_order`.
  - Linear / Asana tracker sync (`linear_events.rs`, `planning_order.rs`): exchanges ordered `Vec<WorkId>`, never raw rank numbers.
  - Hub plan sync (`plan_carriers.rs`): syncs `PlanField::Rank(u32)` unchanged; already O(1) per changed record at N=2,000.
  - Wire DTO (`Work.rank: u32` in Rust & Swift): still non-negative `u32`, starts at `0` for the first Task in an empty repository (partial index excludes the repository root `id <> sync_channel`, Areas `short_name IS NULL`, and tombstoned Tasks `planning_deleted_at IS NULL`).
- **Absent / error states:** Empty repository (or only Areas/deleted Tasks) → `MAX(planning_rank)` is `NULL` → `COALESCE(..., 0)` returns `0`. Concurrent local writers serialize on `BEGIN IMMEDIATE`; offline multi-Machine creations get deterministic `id` tie-breaking in every `ORDER BY planning_rank, id`.
- **SQLite query-plan constraint (verified via `sqlite3` probe):** `WHERE sync_channel=?1 AND id<>sync_channel AND short_name IS NULL AND planning_deleted_at IS NULL` matches the partial index predicate *without* `sync_channel IS NOT NULL` (because SQLite does not infer `IS NOT NULL` from a bound parameter `?1`), triggering the single-row `SeekLE` + `Goto` MIN/MAX optimization both unanalyzed and analyzed. Add the measured `sqlite_stat1` row for `tasks_sync_channel_rank` to `query_plans.rs::MEASURED` so `every_partial_index_on_a_growing_table_is_measured` passes.

## Boundaries & security

- **Latency & scale:** `create_task` drops from O(N) (10.6 ms root / 24.4 ms linked at 2,500 Tasks in scope; 11.6 s for 2,000 root Tasks) to O(log N) (~1.5–2.5 ms flat at N=20, 2,000, and 5,000). `planning_rank` is `u32` (max 4.29B, `CHECK (planning_rank >= 0)`).
- **Compatibility & recovery:** Additive index only. Released binaries writing `tasks` continue to work because `task_sync_channel_insert` populates `sync_channel` on `INSERT`.
- **Security:** No auth, secrets, outbound data, or untrusted input surfaces change; `lf security-review` is not needed.

## What goes

- **Removed query work:** `next_rank`'s calls to `scope_for_work` and `placement_subtree` on Task creation; redundant `save_issue_link` queries on local Task creation with no tracker fields; the `.filter(|scan| scan.contains("SCAN tasks"))` workaround in `query_plans::tests::local_planning_writes_read_the_task_by_index`.
- **Updated tests:** Two unit tests that previously asserted raw cross-board `0`-reset before any reorder (`linear_events.rs`: `project_board_and_order_follow_the_work_tree`, `task_content.rs`: `rank_edits_stay_within_repository_and_project_membership`) update to assert board membership, creation order within each board, and reorder isolation across boards.
- **Exclusions:**
  - No `lf-world` recipe or Swift performance population test (deleted in PR #2007).
  - No change to `reorder_in` / `observe_in` (only run on explicit reorder or tracker board sync, not on Task creation).
  - No change to `ci_incidents.task_id` FK (unhit on planning inserts/updates; separate concern).

## Passes

### Pass 1 — Index-backed O(log N) `next_rank`, clean query-plan proof, and N=20 vs N=2,000 regression test
1. Run `uv run python scripts/new_migration.py task_sync_channel_rank` and add:
   ```sql
   CREATE INDEX tasks_sync_channel_rank
       ON tasks(sync_channel, planning_rank)
       WHERE id <> sync_channel AND short_name IS NULL AND planning_deleted_at IS NULL;
   ```
2. Add the `tasks_sync_channel_rank` entry to `MEASURED` in `rust/loopflow-storage/src/query_plans.rs` (matching the existing `tasks` stats: 1,219 rows minus 72 named Work = `1147 128 2`).
3. Replace `planning_order::next_rank(conn, parent)` with `planning_order::next_rank(conn, repository: &RepositoryId)` querying `SELECT COALESCE(MAX(planning_rank)+1,0) FROM tasks WHERE sync_channel=?1 AND id<>sync_channel AND short_name IS NULL AND planning_deleted_at IS NULL`, and update its sole caller in `rust/loopflow-storage/src/sqlite/children.rs` (`create_task_in`).
4. In `rust/loopflow-storage/src/sqlite/planning_write.rs` (`record_change`), skip `save_issue_link` on `created` when no tracker identity field (`TaskLinearId(Some(_))`, `TaskIdentifier(Some(_))`, `TaskUrl(Some(_))`, `TaskTeam(Some(_))`) is present.
5. In `rust/loopflow-storage/src/work/ancestry.rs` (`nearest_area`), rename `lineage l` → `lineage ancestor`, and tighten `query_plans::tests::local_planning_writes_read_the_task_by_index` to assert `scans.is_empty()` across all growing tables and verify `tasks_sync_channel_rank` is used.
6. Update `linear_events.rs::project_board_and_order_follow_the_work_tree` and `task_content.rs::rank_edits_stay_within_repository_and_project_membership` to assert board ordering & isolation rather than cross-board raw rank reset.
7. Add a deterministic scaling test in `planning_order.rs` (or `query_plans.rs`) verifying `create_task` (both repo-root and linked-Project) at N=2,000 vs N=20 executes constant SQLite statements and uses the single-row `SeekLE` index seek (`tasks_sync_channel_rank`) both unanalyzed and analyzed.
8. Verify with the headless acceptance check (`cargo test -p loopflow-storage --lib ...`, `uv run python scripts/check_migrations.py`, `cargo fmt --check`).
