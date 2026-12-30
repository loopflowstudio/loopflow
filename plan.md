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
  -- local_planning_writes planning_order::tests:: project_board_and_order_follow_the_work_tree rank_edits_stay_within_repository_and_project_membership \
  < /dev/null
uv run python scripts/check_migrations.py
```
Must pass with:
1. `next_rank` planning as `SEARCH tasks USING COVERING INDEX tasks_sync_channel_rank (sync_channel=?)` (single-row `SeekLE` MIN/MAX seek, unanalyzed and analyzed).
2. `create_task` executing zero growing-table scans (`growing_scans(...).is_empty()` without filtering to `tasks`) and O(1)/O(log N) work at 2,000 Tasks vs 20 Tasks (both repo-root and linked-Project boards).

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
|---|---|---|
| `planning_peer_changes` / Git planning exchange | `deleted` (already retired in `LOO-938` / `LOO-1187`) | Replaced by `plan_changes`, `plan_unsent`, and hub sync. |
| `lf-world` 2048-Task recipe / `DesktopPerformanceTests` / `WorkspacePerformanceTests` | `deleted` (already removed in PR #2007) | Not resurrected; Desktop boundary benchmarks live in `ServerPerformanceTests.swift`. |
| `tasks.planning_rank` | `survives` | Non-negative `u32` ordering key (`ORDER BY planning_rank, id`), synced as `PlanField::Rank`. |
| `tasks.sync_channel` | `survives` | Canonical repository channel (replaces leaving `tasks.repository_id` per `SCHEMA.md`). |
| `tasks.planning_rank` meaning | `collapsed` | One meaning: an opaque sort key. Only relative order among one board's members carries meaning; a reorder renumbers that board `0..k`; a new Task takes one more than the highest key in its repository. No promise that a board starts at `0` or is dense. |
| `planning_order::next_rank` | `collapsed` | Drops `scope_for_work` + `placement_subtree` walk; becomes `SELECT COALESCE(MAX(planning_rank)+1,0) FROM tasks WHERE sync_channel=?1` with no kind, name, or tombstone predicate. |
| `idx_tasks_sync_channel ON tasks(sync_channel)` | `collapsed` | A strict prefix of `tasks_sync_channel_rank`; the same migration drops it, so the table keeps its index count. |
| Wire `Work.rank` (read) vs `lf work update --rank` (write) | `survives` (deferred) | Read is the stored key, write is a zero-based board position. Swift decodes `rank` and never reads it. See `## Deferred findings`. |
| `planning_order::scope_for_work` / `ancestry::placement_subtree` | `survives` | Still owns board membership for explicit reorders (`reorder_in`), tracker order reconciliation (`observe_in`), initial project link order (`send_local_order_in`), and tracker queries. No longer called on Task creation. |
| `ancestry::nearest_area` CTE alias `l` | `collapsed` | Rename `lineage l` → `lineage ancestor` so `query_plans::growing_scans` stops confusing it with `work_links l`. |
| `work_records::save_issue_link` on new Tasks | `survives` unchanged | Two constant-cost statements per creation; skipping them by a four-variant field allowlist adds a guard and does not serve the outcome. Touch only if the unfiltered scan assertion names a real scan there, and then fix that statement's plan. |

**Migration-only piece (no new table or column):**
- `tasks_sync_channel_rank`: plain index `ON tasks(sync_channel, planning_rank)`, replacing its prefix `idx_tasks_sync_channel`, in one Task migration created via `uv run python scripts/new_migration.py task_sync_channel_rank`. No code names `idx_tasks_sync_channel` (`INDEXED BY` or `MEASURED`). If `scripts/check_migrations.py` refuses the `DROP INDEX`, keep the old index and note it under `## Deferred findings`.

## Source of truth & affected surfaces

- **Canonical record:** `tasks.planning_rank` partitioned by `tasks.sync_channel` (always equal to `repository_id` via migration backfill and `task_sync_channel_insert` / `task_sync_channel_insert_matches` / `task_sync_channel_is_fixed`).
- **Why repository-wide `MAX(planning_rank)+1` is correct for every board:** Every board `B` (repo root, unlinked Area, linked Linear/Asana Project, or nested subtask tree) is a subset of the rows sharing its repository `sync_channel` `R` (`placement_subtree` only follows `child.repository_id=parent.repository_id`). Therefore `max(B) + 1 ≤ max(R) + 1`, so every new Task sorts strictly after every existing Task on its board without traversing the tree.
- **Why the index carries no predicate:** the proof needs the indexed set to contain every board member. A member is `work_kind_sql = 'task'`, which includes a named Work that has `external_issue_id` (`work_detail.rs:138`); a `short_name IS NULL` predicate drops those rows, so a new Task could take a key at or below a named tracker Task on its own board. A `planning_deleted_at IS NULL` predicate lets a restored Task tie with one created while it was deleted. With no predicate the set is all of `R`, the proof holds by construction, and `MEASURED` needs no invented `sqlite_stat1` row.
- **Consumers checked:**
  - `create_task_in` (`rust/loopflow-storage/src/sqlite/children.rs`): calls `planning_order::next_rank(conn, &input.repository_id)` instead of `next_rank(conn, parent)`.
  - `work_list` (`work_tree.rs`), `planning_tree` (`work_detail.rs`), `members_in` (`planning_order.rs`): all order by `(planning_rank, id)` — only relative order matters.
  - `reorder_in` / `observe_in` (`planning_order.rs`): load `members_in`, interpret requested rank as 0-based slice index, and renumber the board `0..k` via `apply_order`.
  - Linear / Asana tracker sync (`linear_events.rs`, `planning_order.rs`): exchanges ordered `Vec<WorkId>`, never raw rank numbers.
  - Hub plan sync (`plan_carriers.rs`): syncs `PlanField::Rank(u32)` unchanged; already O(1) per changed record at N=2,000.
  - Wire DTO (`Work.rank: u32` in Rust & Swift): still non-negative `u32`. The repository row and Areas share the channel, so the first Task's key is whatever follows theirs, not necessarily `0`. `waves.rs::task_sort_key` sorts by it server-side; Swift only decodes it.
  - `lf work update --rank N` (`task_content.rs:134` → `reorder_in`): `N` stays a zero-based position on the board, clamped to its length. Unchanged.
- **Absent / error states:** A channel with no rows → `MAX(planning_rank)` is `NULL` → `COALESCE(..., 0)` returns `0`. `create_task` only runs for a registered repository (`insert_task_row` reads `repository_plans`), so Personal Work (`sync_channel IS NULL`) never reaches `next_rank`. Concurrent local writers serialize on `BEGIN IMMEDIATE`; offline multi-Machine creations get deterministic `id` tie-breaking in every `ORDER BY planning_rank, id`.
- **SQLite query plan (verified via `sqlite3` probe, 5,000 rows, unanalyzed and analyzed without a stat row for the index):** `SEARCH tasks USING COVERING INDEX tasks_sync_channel_rank (sync_channel=?)`, bytecode `SeekLE` then `Goto` after the first row.

## Boundaries & security

- **Latency & scale:** `create_task` drops from O(N) (10.6 ms root / 24.4 ms linked at 2,500 Tasks in scope; 11.6 s for 2,000 root Tasks) to O(log N) (~1.5–2.5 ms flat at N=20, 2,000, and 5,000). `planning_rank` is `u32` (max 4.29B, `CHECK (planning_rank >= 0)`).
- **Compatibility & recovery:** One index replaces its own prefix; no table or column changes. Released binaries writing `tasks` continue to work because `task_sync_channel_insert` populates `sync_channel` on `INSERT`.
- **Security:** No auth, secrets, outbound data, or untrusted input surfaces change; `lf security-review` is not needed.

## What goes

- **Removed query work:** `next_rank`'s calls to `scope_for_work` and `placement_subtree` on Task creation; the `.filter(|scan| scan.contains("SCAN tasks"))` workaround in `query_plans::tests::local_planning_writes_read_the_task_by_index`.
- **Updated tests:** Any test pinning a raw key for a freshly created Task (`rust/loopflow/tests/work/local_planning.rs:531,535,1633,1711` are candidates) asserts order instead. Two unit tests that previously asserted raw cross-board `0`-reset before any reorder (`linear_events.rs`: `project_board_and_order_follow_the_work_tree`, `task_content.rs`: `rank_edits_stay_within_repository_and_project_membership`) update to assert board membership, creation order within each board, and reorder isolation across boards.
- **Exclusions:**
  - No `lf-world` recipe or Swift performance population test (deleted in PR #2007).
  - No change to `reorder_in` / `observe_in` (only run on explicit reorder or tracker board sync, not on Task creation).
  - No change to `ci_incidents.task_id` FK (unhit on planning inserts/updates; separate concern).

## Passes

Pass 1 completed in `3e3200955`. At 20 → 2,000 Tasks, root creation held at 60 statements (3,546 → 3,337 VM steps), linked Project at 64 (3,969 → 3,751). Six focused tests, migration and formatting checks passed.

## Review targets

- **`local_planning::public_local_plan_matches_desktop` passes.** It fails on `3e3200955`: a repository's first Task now reads `rank: 1` (the repository row shares the channel and holds key `0`), and `tests/fixtures/dto/local_task.json:80` pins `"rank": 0`. Set the fixture to `1`; the Rust test is its only reader. Do not add an `id <> sync_channel` predicate to `next_rank` to win back `0` — the key is opaque by recorded direction.
- **No other test pins a fresh Task's raw key.** Only `local_planning::` and `planning_lookup_tests::` were run in the `loopflow` crate (37 of 38 pass). Run the remaining candidates that create a Task through `create_task` and then read `rank`: `rust/loopflow/tests/machine_commands.rs`, `global_commands.rs`, `page_tests.rs`, `rust/loopflow/tests/work/status_tests.rs`, `subscribe.rs`, `task_adoption_tests.rs`, `repository_team_matrix.rs`, and `cargo test -p loopflow --test dto_fixtures`. Check with:
  ```bash
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') LOOPFLOW_TEST_LF=$PWD/target/debug/lf \
    cargo test -p loopflow --lib -- local_planning:: status_tests:: subscribe:: task_adoption_tests:: repository_team_matrix:: < /dev/null
  ```
  The full `rust` suite stays with CI.

## Deferred findings

- **Wire `rank` reads a key while `--rank` writes a position.** `lf work show --json` reports `rank` (the stored key) and `lf work update --rank` takes "Zero-based position in the Project's Work order". After this change a Task third on its board can read `rank: 1873`; writing that number back moves it to the end. They already disagreed after a delete, a move between boards, or a tracker-observed order. Options for a separate outcome: remove `rank` from `Work` on the wire (Swift decodes it and never reads it; list order already travels as array order), or serve the position. Cost: `loopflow_model::contract::work`, `WorkContract.swift`, `tests/fixtures/dto/`, and `waves.rs::task_sort_key` moving to a storage-side order.
- **`save_issue_link` on a fresh local Task** runs two statements that cannot match. Constant cost; removing them needs the condition at `planning_write.rs:438` restated by field value. Not part of this outcome.
- **`MAX(planning_rank)+1` past `u32::MAX`** fails the `u32` read if a synced key ever arrives near the ceiling. The exposure is now the repository rather than one board: one such key on any board stops creation everywhere in the repository until a reorder renumbers that board. Note only; no real case found.
- **`idx_tasks_repository ON tasks(repository_id, project_id, planning_rank)`** leaves with `tasks.repository_id` (LOO-1279), not here.
