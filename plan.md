# Plan: Repair older-lf planning records blocking tracker connection and sync (LOO-663)

## Outcome & demo

A repository whose store was last planned by an older `lf` (`0.12.29`-era `project_adoption_<wave>_<linear_id>` Project rows; stale `pm_projects` rows whose revision matches Linear's while content differs) upgrades cleanly and succeeds through tracker connection, linking, inventory refresh, and Hub sync — for both Linear and Asana — with no Linear edits or manual SQLite rewrites.

### What is broken at `HEAD` (`b84678e4f`)

Both reported errors came from `acceptance.rs`, which PR #1898 (`5fa278608`, 2026-11-14) removed. Neither error message can be produced today.

1. **Stale stored Project revisions — fixed, needs regression proof.** `sqlite::linear_events::put_project` orders reads by `(revision, observed_at)`; a fresh read at the same revision replaces the stored row. No conflict rejection remains for Linear or Asana.
2. **Placeholder Project IDs — the reported rejection is gone; a different one replaced it.**
   - Nothing rejects `projects.id` any more. No production code calls `ProjectId::parse`; store reads use `ProjectId::from_raw`, and the `canonical_projects_insert/update` triggers pass any string that lacks the `proj_` prefix.
   - What breaks: `unify_work_tree.sql` (2026-12-05) minted `work_links.id = 'link_' || projects.id`, so a held placeholder Project produced `link_project_adoption_<wave>_<linear_id>`. `WorkLinkId::parse` (PR #2107, 2026-12-06) rejects it, and `plan_carriers::decode_page` fails **the whole page**, not one record. One such link stops that repository's Hub exchange in both directions: the spoke's upload page is refused before the Hub records anything, and a Hub holding the link serves a change page no spoke can decode. This shows as a carrier `error`, never as `not_taken`.
   - The same derivation is live at runtime: `planning_write::save_project_link` mints `'link_' || <project id>` for a Project's first link. A placeholder `projects.id` therefore keeps producing invalid link IDs.

**The rule the fix restores:** a link ID is derived from its owner's ID, so every owner ID is `WorkId`-shaped (`proj_<32hex>`, `task_<32hex>`, bare UUID). The migration converts the owner IDs and the link IDs derived from them. No parser widens and no runtime path special-cases the old spelling.

CLI: `lf wave connect` was replaced by `lf repo tracker claim` + `lf work link add` + `lf work link sync` (LOO-1266). It stays retired.

### Real cases

- kata and hootro (the reported stores) were repaired by hand on 2026-10-27, before `work_links` existed. The live store on this Machine has 0 placeholder Projects, 0 placeholder links, 0 non-`proj_` Project IDs, and 0 Waves holding two Projects (read-only query, 2026-12-26).
- The population this migration serves is stores that have not upgraded past `0.12.29` data yet, and any Hub that upgraded without a hand repair. Whether the always-on Machine holds any is unknown from this checkout (see `questions.md` #4).

### Headless acceptance check

```bash
uv run python scripts/check_migrations.py && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-storage --lib rewrite_adoption_project_ids < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib connect_and_sync_upgraded_older_lf_store < /dev/null
```

The end-to-end test seeds a store just before `0.12.29.001_release.sql` with a Wave, `pm_snapshots` (so `0.12.29.001_release.sql` itself inserts the placeholder), Tasks under it, and a stale `pm_projects` row at Linear's exact `updatedAt` with differing name/summary/description; upgrades through `HEAD`; then runs `ops::linear::connect`, `ops::tracker::link_work_project` (Linear and Asana), `ops::task::task_sync`, and a spoke↔Hub exchange. It passes when the exchange returns `Ok` with the carrier's `error` null and the link present on the Hub under its new ID. "Zero `not_taken`" alone proves nothing here: the failure never reaches `not_taken`.

## Review targets

- [ ] **Failing-before proof.** A test upgrades the seeded store with the new migration withheld and shows the spoke↔Hub exchange fails on the placeholder link ID; the same exchange succeeds with the migration applied.
- [ ] **Held Project keeps its place.** For every Wave, `held_wave_project_in` returns the same row (by `external_project_id`) before and after the migration.
- [ ] **Two Machines converge.** Two stores seeded identically and migrated independently hold the same `work_links.id` for the Wave's Project link.
- [ ] **A frozen upload without the placeholder is untouched.** `plan_outgoing.page` is byte-identical after the migration when it names no placeholder ID.
- [ ] **No placeholder string survives.** A scan of every TEXT column of every table finds no `project_adoption_`. The scan walks `sqlite_master`; it is not a hand-kept table list.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `project_adoption_<wave>_<linear_id>` (`projects.id`) | **deleted** (converted by migration) | The Wave's held Project becomes `proj_<wave_hex>` (`ProjectId::for_wave`); any other placeholder on that Wave gets a random `proj_<32hex>`. Converted because it is the source of derived link IDs, not because any reader rejects it. |
| `link_project_adoption_<wave>_<linear_id>` (`work_links.id`) | **deleted** (converted by migration) | Becomes `link_proj_<wave_hex>`, the ID a store without the placeholder would have minted. The Wave is read from the old ID itself, so every Machine computes the same value. |
| `pm_projects` conflict error | **deleted** (PR #1898) | Collapsed into `(revision, observed_at)` ordering in `put_project`. |
| `ProjectId::parse` rejection of stored rows | **deleted** (PR #1898) | No production caller remains. Do not reintroduce a strict read. |
| `ProjectId`, `WorkLinkId`, `tracker_projects` | **survive** | Unchanged format and parsers. |
| `plan_received.not_taken` reset | **deleted from the plan** | The Hub refuses a placeholder page in `decode_page`, before it writes `plan_received`. There is nothing to reset. |
| `lf wave connect --all` | **deleted** (LOO-1266) | Do not reintroduce. |

**Migration-only temp tables (dropped before the migration ends):**
- `adoption_project_rewrites(old_id, new_id)`
- `adoption_link_rewrites(old_id, new_id)`

## Source of truth & affected surfaces

- **Migration:** one forward migration via `uv run python scripts/new_migration.py rewrite_adoption_project_ids`. Data repair only: no DDL, no `-- breaks:`.
- **Foreign keys are off while a migration runs** (`migration_runner::_migration_transaction` sets `PRAGMA foreign_keys=OFF` and `validate_foreign_keys` checks the result). So the migration updates IDs in place:
  1. Fill `adoption_project_rewrites`. Per Wave, the held placeholder — the row `held_wave_project_in` picks today (`ORDER BY created_at, id LIMIT 1` among that Wave's Projects) — takes `proj_<wave_hex>` when the Wave is a UUID and no row already holds that ID. Every other placeholder takes `'proj_' || lower(hex(randomblob(16)))`. `projects` rows are not exchanged between Machines (`PlanRecordKind` has no Project), so a random ID is safe there.
  2. `UPDATE projects SET id=new_id`, then the same for each referencing column. No insert-copy-delete, no clearing `external_project_id`.
  3. Fill `adoption_link_rewrites` from `work_links.id LIKE 'link_project_adoption_%'`: `'link_proj_' || replace(substr(id, 23, 36), '-', '')`, falling back to `'link_' || lower(hex(randomblob(16)))` when that ID is taken or the Wave segment is not a UUID. `UPDATE work_links SET id=new_id`.
  4. Hub queue: delete each old `('work_links', old_id)` row from `plan_changes` and insert `new_id` at a fresh `seq`; rewrite `plan_unsent.owner_id`, adding the whole-record row `(repo, 'work_links', new_id, '')` where a `hub` carrier exists; drop any leftover `plan_changes`/`plan_unsent` rows with `owner_table='projects'` naming a placeholder.
  5. `UPDATE plan_outgoing SET page=NULL WHERE page LIKE '%link_project_adoption_%'`. Only a page that names a placeholder is erased: the Hub could not decode it, so it applied none of it, and resending under the next sequence overwrites nothing. Every other frozen page stays as it is — `check_pending_plan_sync` already records why erasing an unacknowledged page is unsafe.
- **Columns holding a Project ID** (FK): `tasks.project_id`, `task_creation_intents.project_id`, `steers.project_id`, `waves.current_project_id`, `tracker_actions.project_id`, `project_changes.project_id`, `project_events.project_id`. (Not FK): `plan_stamps.owner_id`, `work_memories.owner_id` (`owner_kind='project'`), `tool_responses.work_id` (`work_kind='project'`), `work_pane_layouts.work_id` (`kind='project'`), `project_transitions.successor_id`/`predecessor_id`, `project_transition_items.successor_id`, `tracker_actions` JSON (`value_json`, `base_json`, `conflict_json`). Session and process rows also carry a Project ID (`sessions.rs`, `machine_records.rs`, `session_events.rs` canonicalize one with `canonical_prefixed(_, "proj_")`); find those columns with the `sqlite_master` scan before writing the updates. The scan in the test owns completeness of this list.
- **Sibling providers:** Linear and Asana share `projects`, `work_links`, `tracker_projects`, `put_project`, `accept_project`. The migration has no provider branch.
- **Absent state:** a store with no placeholder rows is untouched — no write to `plan_outgoing`, `plan_changes`, `plan_unsent`, or `store_revisions`.

## Boundaries & security

- **Scale:** one transaction; predicates scan `projects` and `work_links`; child updates run `WHERE … IN (SELECT old_id …)`.
- **Atomicity:** inside the runner's transaction; any failure rolls back.
- **Security:** no auth, secrets, network, or untrusted input. `security-review` not required.

## What goes

- No files, production symbols, or existing tests are deleted.
- **Exclusions:**
  - Do not modify any migration merged on `origin/main`.
  - Do not add runtime conversion or widen `ProjectId::parse` / `WorkLinkId::parse`.
  - Do not reintroduce `lf wave connect`.
  - Match only `'project_adoption_%'` and `'link_project_adoption_%'`. Other non-`proj_` test IDs (`'proj_test'`, `'retained'`) stay; the store tolerates them and no link derives from them in those tests.

## Passes

### Pass 1 — Forward migration and storage/Hub proof (risk-first)

Start with the failing-before test (Review target 1): it is the only evidence that the placeholder still blocks anything at `HEAD`. If the exchange succeeds without the migration, stop and record that in `questions.md` — the migration would then repair nothing a person can observe.

Then write `rewrite_adoption_project_ids.sql` as above and verify in `rust/loopflow-storage`:
1. `scripts/check_migrations.py` passes.
2. `migration_runner` test seeding a store just before `0.12.29.001_release.sql` (two Waves; one with two placeholder Projects; `pm_snapshots` + `wave_chapters`, Tasks, steers, `tracker_actions`, `project_changes`, `project_events`, `waves.current_project_id`) and upgrading to `HEAD`: no FK violations; Review targets 2 and 5 hold; every `work_links.id` parses via `WorkLinkId::parse`; the held Project's ID equals `ProjectId::for_wave`.
3. `plan_carriers` tests: Review targets 1, 3, and 4; a frozen page that names the placeholder is cleared and the next staged page carries the new link ID.

### Pass 2 — End-to-end Linear & Asana connect/link/sync regression proof

In `rust/loopflow-execution/src/ops/linear/`, upgrade a `0.12.29` store holding both a placeholder Project (with Tasks) and a stale `pm_projects` row at Linear's `updatedAt` with differing name, summary, and description:
- `ops::linear::connect` succeeds; fresh Project facts replace the stale row; Tasks stay under the same parent Work.
- `ops::tracker::link_work_project` (Linear and Asana) and `ops::task::task_sync` succeed and refresh the stale row at the same revision.

Then `cargo fmt --check`, `uv run python scripts/check_migrations.py`, `uv run python scripts/check_repo_rules.py`, and the focused `cargo test` targets.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Speculative: a Hub built between PR #2101 and PR #2107 (one day) could have accepted a placeholder link.** Its own upgrade computes the same `link_proj_<wave_hex>`, so the spoke and Hub still converge. The earlier plan's "displaced tombstone" and "hand-edited `projects.id` with a stale link" tests were dropped: no store is known to be in either state, and the collision fallback in step 3 already keeps the migration from aborting.
- **Speculative: non-UUID Wave IDs.** SQL cannot compute `ProjectId::for_wave`'s UUIDv5, so such a Wave's Project and link take random IDs and two Machines would diverge on the link ID. Converting in Rust through `convert_released_data` would fix it. No store with a non-UUID Wave and a placeholder is known.
- **Challenge to a kept constraint: convert `projects.id` at all?** Rewriting only `work_links` and the Hub queue would touch 3 tables instead of ~15, but `save_project_link` would keep minting `link_<placeholder>` for a Project's first link. Kept: convert both. The alternative is a separate outcome — stop deriving link IDs from `projects.id` — and belongs with retiring the `projects` mirror.
- **`decode_page` fails a whole page on one bad ID.** One malformed record from any source stops a repository's sync with a carrier error. Refusing the single record as `not_taken` would bound the damage. Separate outcome; it changes Hub protocol behavior.
- **Task brief wording.** The brief's outcome names `lf wave connect --all` and two error messages that no longer exist. The PR message should state the outcome in current terms.
