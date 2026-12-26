# Plan: Repair older-lf planning records blocking tracker connection and sync (LOO-663)

## Outcome & demo

A repository whose store was last planned by an older `lf` (including `0.12.29`-era `project_adoption_<wave>_<linear_id>` Project rows and stale `pm_projects` rows whose revision matches Linear's while their content, KRs, or targets differ) upgrades cleanly and succeeds through tracker connection, linking, inventory refresh, and Hub sync — for both Linear and Asana — with no Linear edits or manual SQLite rewrites.

### Current state vs. original report

Tracing earlier PRs and current `HEAD` (`b84678e4f`) splits the two reported blockers cleanly:

1. **Stale stored Project revisions — already fixed in `put_project`, needs end-to-end regression proof.**
   PR #1898 (`5fa278608`, LOO-857) removed `acceptance.rs`'s `"unordered or conflicting Project facts; refresh planning"` rejection and ordered `tracker_projects` / `tracker_items` reads by `(revision, observed_at)`. `pm_projects` migrated to `tracker_projects` (`tracker_tables.sql`, PR #1969), and `krs`/`metric_targets` were marked leaving (`remove_chapters.sql`, LOO-995). In `rust/loopflow-storage/src/sqlite/linear_events.rs:455-492`, a fresh read at the same revision with `observed_at >= previous.observed_at` replaces `slug`, `name`, `summary`, `status`, `team_ids`, `url`, and (when present) `description` + `description_revision`. No conflict rejection remains in Linear or Asana ingestion.
2. **Placeholder Project IDs (`project_adoption_<wave>_<linear_id>`) — still broken at `HEAD`, and now also poisons `work_links` and Hub sync.**
   Probing a real `0.12.29.001_release.sql` → `HEAD` upgrade shows `project_adoption_<wave>_<linear_id>` survives every subsequent migration untouched (`canonical_projects` only normalizes `proj_*` strings; `remove_chapters` only mints `proj_<wave_hex>` when a Wave has no `projects` row), and `unify_work_tree.sql` propagates it into:
   - `projects.id` (`project_adoption_<wave>_<linear_id>`) — rejected by `ProjectId::parse` (`"invalid durable id: expected proj_ id"`).
   - `tasks.project_id` (and potentially `task_creation_intents`, `steers`, `waves.current_project_id`, `tracker_actions`, `project_changes`, `project_events`, `plan_stamps`, `work_memories`, `tool_responses`, `work_pane_layouts`, `project_transitions`, `project_transition_items`).
   - `work_links.id` (`link_project_adoption_<wave>_<linear_id>`) — rejected by `WorkLinkId::parse` (`"invalid durable id: expected a Work link ID"`), which fails Hub plan exchange (`not_taken`) and is re-emitted by `save_project_link` whenever `accept_project` runs.
   - `plan_changes.owner_id` / `plan_unsent.owner_id` (`link_project_adoption_...`).

Also note CLI evolution: `lf wave connect` was replaced by `lf repo tracker claim` + `lf work link add <work> <provider>:project [<project>]` + `lf work link sync <work>` (PR #2238 / LOO-1266), while `loopflow_execution::ops::linear::connect` remains tested in `loopflow-execution`. The fix repairs the store at migration time so all of those paths — plus Asana linking and Hub sync — succeed with zero runtime special cases.

### Headless acceptance check

```bash
uv run python scripts/check_migrations.py && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-storage --lib rewrite_adoption_project_ids < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib connect_and_sync_upgraded_older_lf_store < /dev/null
```

The end-to-end test seeds a store just before `0.12.29.001_release.sql` with a Wave, `pm_snapshots` (so `0.12.29.001_release.sql` itself inserts `project_adoption_<wave>_<linear_id>`), Tasks under it, and a stale `0.12.30` `pm_projects` row at Linear's exact `updatedAt` with differing name/summary/description/KRs/targets; upgrades through `HEAD`; verifies `PRAGMA foreign_key_check` is empty, every `projects.id` parses as `ProjectId`, and every `work_links.id` parses as `WorkLinkId`; then runs `ops::linear::connect`, `ops::tracker::link_work_project` (Linear and Asana), `ops::task::task_sync` (`lf work link sync`), and Hub `plan_carriers` exchange — all succeeding with fresh provider facts replacing the stale row and zero `not_taken` rejections.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `project_adoption_<wave>_<linear_id>` (`projects.id`) | **deleted** (converted by migration) | Replaced in-place by canonical `proj_<wave_hex>` (matching `ProjectId::for_wave`) or `proj_<random_32hex>` on collision. No runtime code ever writes it. |
| `link_project_adoption_<wave>_<linear_id>` (`work_links.id`) | **deleted** (converted by migration) | Replaced in-place by canonical `link_<new_proj_id>` (or `link_proj_<wave_hex>` / `link_proj_<random_32hex>` if already unlinked or colliding) so `WorkLinkId::parse` and Hub sync accept it. |
| `pm_projects` conflict error (`"unordered or conflicting Project facts"`) | **deleted** (already removed in PR #1898) | Collapsed into `(revision, observed_at)` ordering in `sqlite::linear_events::put_project`. |
| `ProjectId` (`proj_<32hex>`) | **survives** | Canonical durable identity for legacy `projects` rows; unchanged format and parser. |
| `WorkLinkId` (`link_<WorkId>[_initiative]`) | **survives** | Canonical wire/store identity for `work_links` exchanged across Machines via `plan_carriers`; unchanged parser. |
| `tracker_projects` | **survives** | Canonical cache of Linear and Asana Project facts ordered by `(revision, observed_at)`. |
| `lf wave connect --all` | **deleted** (already superseded by LOO-1266) | Replaced by `lf repo tracker claim`, `lf work link add`, and `lf work link sync`; do not reintroduce a retired CLI subcommand. |

**Migration-only pieces (temp tables dropped before migration ends):**
- `adoption_project_rewrites(old_id, new_id, external_project_id)` — maps every `projects.id LIKE 'project_adoption_%'` row to its deterministic `proj_<wave_hex>` (or random `proj_<32hex>` fallback if non-UUID wave or already taken in `projects` / `work_links`).
- `adoption_link_rewrites(old_id, new_id, repo_id, repo)` — maps every `work_links.id LIKE 'link_project_adoption_%'` row (including orphaned ones where `projects.id` was previously hand-edited, or tombstones left by a mixed-version Hub sync) to a collision-free canonical `WorkLinkId`.

## Source of truth & affected surfaces

- **Canonical records:** `projects.id` (`proj_<32hex>`), `work_links.id` (`WorkLinkId`), and `tracker_projects` (`(repo, tracker, id)` ordered by `(revision, observed_at)`).
- **Schema / migration surface:** One new forward migration created via `uv run python scripts/new_migration.py rewrite_adoption_project_ids` (`rust/loopflow-storage/src/migrations/rewrite_adoption_project_ids.sql`). Pure data repair — zero DDL changes, zero `-- breaks:` needed, compatible with running older binaries.
- **Exact tables updated by the migration:**
  - `projects`: temporarily clear `external_project_id = NULL` on matched `old_id` rows (avoiding `UNIQUE(external_project_id)` collision), `INSERT` the `new_id` rows copying all active columns (plus `external_project_id`), update every referencing table, then `DELETE` the `old_id` rows. Works with `PRAGMA foreign_keys = ON` and satisfies `canonical_projects_insert`, `validate_task_repository_update`, and `selected_project_wave_update`.
  - Direct FK tables pointing to `projects(id)`: `tasks.project_id`, `task_creation_intents.project_id`, `steers.project_id`, `waves.current_project_id`, `tracker_actions.project_id`, `project_changes.project_id`, `project_events.project_id`.
  - Non-FK references to `projects.id`: `plan_stamps.owner_id`, `work_memories.owner_id` (where `owner_kind = 'project'`), `tool_responses.work_id` (where `work_kind = 'project'`), `work_pane_layouts.work_id` (where `kind = 'project'`), `project_transitions` (`successor_id`, `predecessor_id`), `project_transition_items.successor_id`, `tracker_actions` JSON (`value_json`, `base_json`, `conflict_json` where `task_project` or `sent_project` still names `old_id`), and any lingering `plan_changes`/`plan_unsent` rows with `owner_table = 'projects'`.
  - `work_links` & Hub exchange tables: rewrite `work_links.id` (`link_project_adoption_%` → canonical `link_proj_...`); delete old `('work_links', old_id)` from `plan_changes` and `INSERT OR REPLACE` `('work_links', new_id)` to allocate a fresh `seq`; rewrite `plan_unsent` (`old_id` → `new_id`) and seed `(repo, 'work_links', new_id, '')` when a `hub` carrier exists for that repo; clear `plan_outgoing.page = NULL` and `plan_received.not_taken = '[]'` **only** for repositories in `adoption_link_rewrites`.
- **Sibling providers (Linear & Asana):** Both read/write `projects`, `work_links`, `tracker_projects`, `put_project`, and `accept_project`. No provider-specific divergence in the migration; tests exercise both Linear (`ops::linear::connect`, `ops::tracker::link_work_project`, `ops::task::task_sync`) and Asana (`ops::tracker::link_work_project`, `accept_linear_project_in` with `TrackerKind::Asana`).
- **Absent / error states:**
  - Stores with zero `project_adoption_%` / `link_project_adoption_%` rows: migration is a pure no-op (does not touch `plan_outgoing`, `plan_received`, `plan_changes`, or `store_revisions`).
  - Mixed-version Hub/Spoke upgrade: deterministic `proj_<wave_hex>` / `link_proj_<wave_hex>` ensures both Machines converge on the exact same ID when both upgrade; if one Machine upgraded and synced first (creating `link_proj_<wave_hex>` and displacing the peer's `link_project_adoption_...` tombstone), the collision check assigns a fresh `link_proj_<random_32hex>` to the tombstone so the peer's migration never fails with a PK collision.
  - Lost upload reply before retry: clearing `plan_outgoing.page` only clears the cached JSON batch while preserving `plan_unsent` and the newer table values, so an edit made after a lost reply rebuilds the upload with the newer value and both Machines converge on it.

## Boundaries & security

- **Latency / scale:** Single SQLite transaction; all `WHERE id LIKE 'project_adoption_%'` / `'link_project_adoption_%'` predicates scan small tables (`projects`, `work_links`), and child updates only execute when temp tables are non-empty (`WHERE EXISTS(SELECT 1 FROM adoption_project_rewrites)` / `IN (SELECT old_id ...)`). Sub-millisecond on empty matches, tens of milliseconds on thousands of rows.
- **Recovery / atomicity:** Runs inside `migration_runner`'s transaction; any failure rolls back completely. No `-- breaks:` header required because every rewritten ID is already canonical for older and newer binaries.
- **Security & privacy:** No auth, secrets, credentials, network, or untrusted external input changes; `lf security-review` is not required.

## What goes

- No files, production symbols, or existing tests are deleted (`ops::linear::connect` and `put_project` tests stay).
- **Exclusions:**
  - Do not modify any merged migration on `origin/main` (including `0.12.29.001_release.sql`).
  - Do not add runtime conversion code or widen `ProjectId::parse` / `WorkLinkId::parse` to accept `project_adoption_...` strings.
  - Do not reintroduce the retired `lf wave connect` CLI command.
  - Do not convert unrelated synthetic test IDs (e.g., `'proj_test'`, `'retained'`) used in pre-`0.14` migration tests — match only `'project_adoption_%'` and `'link_project_adoption_%'`.

## Passes

### Pass 1 — Forward migration and storage/Hub proof (risk-first)

Create `rust/loopflow-storage/src/migrations/rewrite_adoption_project_ids.sql` via `uv run python scripts/new_migration.py rewrite_adoption_project_ids` implementing the full conversion above.

Verify with focused tests in `rust/loopflow-storage`:
1. `scripts/check_migrations.py` passes (additive check, clean replay over `origin/main`).
2. `migration_runner` test seeding a store just before `0.12.29.001_release.sql` (multiple Waves with `pm_snapshots` + `wave_chapters`, Tasks, steers, `tracker_actions`, `project_changes`, `project_events`, `waves.current_project_id`, and a stale `0.12.30` `pm_projects` row at matching revision) and upgrading to `HEAD`:
   - Zero FK violations (`validate_foreign_keys`).
   - Zero `%project_adoption_%` strings remaining anywhere in the DB.
   - Every `projects.id` parses via `ProjectId::parse` and matches `ProjectId::for_wave` for UUID Waves.
   - Every `work_links.id` parses via `WorkLinkId::parse`.
   - Mixed-version collision case: a Wave whose `work_links` already has active `link_proj_<wave_hex>` alongside a displaced tombstone `link_project_adoption_...` upgrades cleanly without PK collision.
   - Hand-edited `projects.id` case (Hootro-style): a store where `projects.id` was already fixed by hand while `work_links.id` is still `link_project_adoption_...` still rewrites `work_links` and `plan_changes`.
3. `plan_carriers` test:
   - Upgraded store with rewritten `link_proj_...` round-trips cleanly between Spoke and Hub with zero `not_taken` rejections.
   - Lost-reply test: lose the reply to a saved edit on the link/Work, edit the same field before retry, and verify both Machines converge on the newer value.

### Pass 2 — End-to-end Linear & Asana connect/link/sync regression proof

Add focused integration tests in `rust/loopflow-execution/src/ops/linear/`:
1. Upgrade a `0.12.29` adoption store containing BOTH `project_adoption_<wave>_<linear_id>` rows (with Tasks) AND stale `pm_projects` rows whose `revision` equals Linear's `updatedAt` while name, summary, description, KRs, and metric targets differ:
   - `ops::linear::connect` succeeds with no Linear edit and no SQLite surgery; fresh Linear Project facts replace the stale stored row; Tasks remain linked to the canonical `proj_<wave_hex>`.
   - `ops::tracker::link_work_project` (both Linear and Asana) and `ops::task::task_sync` (`lf work link sync`) succeed on the upgraded store and refresh the stale Project row at the same revision.
2. Run `cargo fmt --check`, `uv run python scripts/check_migrations.py`, `uv run python scripts/check_repo_rules.py`, and focused `cargo test` targets in `loopflow-storage` and `loopflow-execution`.
