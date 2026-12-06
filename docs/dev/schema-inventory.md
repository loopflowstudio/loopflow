# Schema rewrite inventory

This is the cutover map for migration replay at `3ba7c6859a7c49571121923e9be355c057b02283`.
It accounts for 121 tables in `loopflow.db` (120 application tables and the
migration ledger) and four in `history.db`. The two stores each have a
`session_export_changes` table. Views and SQLite-maintained tables are not counted.

Destinations and writers describe the rewrite target. Each writer is the
operation that owns the fact. The [generated store schema](../../rust/loopflow-storage/SCHEMA.md)
lists columns and active leaving marks. Run `uv run python scripts/due_removals.py`
to check their age. Before dropping a member, check its readers, triggers, and
foreign keys.

## Main store — planning and connections

| Table | Destination | Single writer | Upgrade source or blocker |
| --- | --- | --- | --- |
| `tasks` | `work` | Work planning | Preserve existing IDs, parentage, brief, rank, and lifecycle. My Work and Org Areas have no repository ID. A Repository Work carries a portable network remote, never a checkout path. |
| `waves` | `work` | Work planning | Use the Work rows seeded by the Work-tree migration. Retain released Wave IDs and resolved successor routes. |
| `projects` | `work_links`, `link_observations` | Tracker reconciliation | Keep Work link identity apart from provider fields. Move Project description or order only where it owns a distinct fact. Settle the released Initiative-field bridge first. |
| `work_links` | `work_links` | Work binding transaction | Copy links, stable external identities, and unlink tombstones. Import observations separately. |
| `work_settings` | `work_settings` | Work settings transaction | Leaf-key Hub records with clearing tombstones on their owner’s channel. Imported Wave defaults use the same write. |
| `local_work_settings` | Checkout-local config file | Schema cutover | Keeps old Machine-local settings out of Hub records pending export. |
| `usage_daily_rollups` | `usage_daily_rollups` | Origin Machine | Daily aggregates for the Personal channel. No raw history or local paths. |
| `work_memories` | `work_memory` | Work memory transaction | Carry note IDs and resolved owner ancestry from the existing rows. |
| `task_comments` | `work_comments` | Work comment reconciliation | Keep IDs, authors, and provider revisions. Comments sync independently of local Steers. |
| `task_ownership` | `work_claims` | Claim log append | Preserve append order and provenance. Adopting a log does not end this Machine's open claim. |
| `task_creation_intents` | `connector_outbox` | Work creation transaction | Transfer pending export intent and its attempted or observed boundary, not just the Work row. |
| `task_changes` | `connector_outbox` | Tracker reconciliation | Carry pending field changes, their base, and in-flight receipts. Retire the released write entry points. |
| `project_changes` | `connector_outbox` | Tracker reconciliation | Carry pending field and order effects through the last released write. |
| `task_state_deliveries` | `connector_outbox` | Tracker reconciliation | Preserve pending target, observed base, and attempted delivery. |
| `task_comment_deliveries` | `connector_outbox` | Tracker reconciliation | Transfer comment idempotency and settlement evidence before removing the bridge. |
| `tracker_actions` | `connector_outbox` | Tracker reconciliation | Carry unresolved actions and receipts with canonical Work owners. Resolve released owner columns before dropping them. |
| `task_linear_ingested_comments` | `work_comments`, connector dedupe | Comment ingestion | Carry ingested comment IDs so replay does not enqueue another local Steer. |
| `task_linear_observations` | `link_observations`, `connector_cursors` | Tracker ingestion | Keep last-known values distinct from refresh failures and retain the revision fence. |
| `task_events` | Work timeline or local execution history | Work lifecycle event append | Transfer by event kind. Do not turn a local execution event into a synced comment. |
| `tracker_items` | `link_observations` | Tracker ingestion | Keep provider identity, field observation flags, and unresolved membership. |
| `tracker_projects` | `link_observations` | Tracker ingestion | Copy last-good provider fields without making them Work bindings. |
| `tracker_events` | `link_observations`, `connector_cursors` | Tracker ingestion | Preserve revision and removal evidence until a successor refresh confirms it. |
| `tracker_wave_sync` | `connector_cursors` | Tracker sync | Carry the last Wave/tracker reading while translating to connector scope. |
| `planning_scope_checks` | `connector_cursors` | Tracker scope refresh | Carry attempted and synced-through readings separately. |
| `pm_items` | No separate table | `mirror_pm_items_*` bridge | Use `tracker_items`. Retire both mirror directions after released writers stop. |
| `pm_projects` | No separate table | `mirror_pm_projects_*` bridge | Use `tracker_projects`. Retire both mirror directions after released writers stop. |
| `pm_issue_changes` | No separate table | `mirror_pm_issue_changes_*` bridge | Use `tracker_events`. Drain the mirrored removal and change stream first. |
| `pm_wave_projects` | No separate table | `mirror_pm_wave_projects_*` bridge | Reconcile Work bindings and remove the paired `tracker_wave_projects` triggers. |
| `pm_wave_sync` | No separate table | `mirror_pm_wave_sync_*` bridge | Keep the reading on `tracker_wave_sync` until the bridge can retire. |
| `plan_carriers` | `sync_carriers` | Hub carrier | Preserve peer selection, bootstrap, download cursor, and failure/refusal state by channel. |
| `plan_changes` | `sync_changes` | Hub plan transaction | Preserve pull sequence and owner invalidations or rebootstrap peers explicitly. |
| `plan_unsent` | `sync_unsent` | Work edit transaction | Translate dirty fields to the successor channel before releasing the old sender. |
| `plan_outgoing` | `sync_outgoing` | Hub upload | Preserve the frozen in-flight page and sender sequence. Audit repository IDs. |
| `plan_received` | `sync_received` | Hub receive transaction | Preserve sender sequence and exact refusal set. Audit repository IDs. |
| `legacy_wave_imports` | No permanent receipt | Legacy Wave bootstrap | Keep until the [released import is proven](#retiring-lfwave). The imported facts belong to Work, settings, and links. |

## Main store — Machine, Workspace, and delivery

| Table | Destination | Single writer | Upgrade source or blocker |
| --- | --- | --- | --- |
| `repository_plans` | `repo_paths` | Repository registration | Separate canonical checkout path from plan identity. Resolve aliases with the [preflight](#repository-id-preflight-for-step-3). |
| `task_checkouts` | `workspaces` | Workspace placement | Adopt existing live checkouts in place. Keep stacking base and parent branch evidence. |
| `task_prs` | `pull_requests` | Workspace PR state machine | Move stable local publication IDs, exact head/SHA receipts, and PR history. GitHub remains merge authority. |
| `pr_landings` | `pr_landings` | Claimed landing attempt | Carry generation and head fences. Do not collapse historical attempts into the PR row. |
| `ci_incidents` | `ci_incidents` | Landing incident reconciliation | Preserve the landing generation, failed head, and already-claimed repair. |
| `task_retirements` | Retained local retirement queue | Workspace retirement | Preserve cleanup phase and retries so adoption does not repeat deletion. |
| `wave_lifecycle_operations` | Work lifecycle recovery | Work lifecycle transaction | Finish or transfer unfinished file/SQL lifecycle operations before retiring the old writer. |
| `task_auto` | `work_local` | Work auto-setting transaction | Preserve provenance with the flag. |
| `task_pauses` | `work_local` | Work pause transaction | Carry the pause and its observed stopping Sessions without inferring liveness. |
| `task_completion_requests` | `work_local` | Work completion transaction | Carry pending completion and its error independently of planning state. |
| `work_pins` | `work_local` | Desktop sidebar pin mutation | Move Machine-local pins without changing execution revisions. |
| `task_moves` | `work_moves` | Work move coordinator | Carry in-flight moves, source claim, and stopped proof into checkpoints. |
| `task_orders` | Machine-local Work ordering | Repository selection mutation | Preserve custom order, distinct from synced rank. Audit aliases before rekeying. |
| `dashboards` | Retained Desktop preferences | Dashboard mutation | Carry saved views and selectors. Resolve repository identities before relocating. |
| `dashboard_arrangements` | Retained Desktop preferences | Dashboard arrangement mutation | Carry slots and selections with their Dashboard. Do not rebuild from the currently visible pane. |
| `desktop_shells` | Retained shell recovery | Desktop shell lifecycle | Preserve holder references and checkout cleanup obligations. |
| `machines` | `machines` | Machine registration | Keep stable ID independent of SSH route. Released pool reference still needs removal. |
| `people` | `people` | Person registration | Preserve claim/authorship identities. |
| `provider_tokens` | `provider_tokens` | Connector credential store | Retain local encrypted credentials in place. Never copy to Hub planning rows. |
| `rentals` | Retained rental ledger | Rental guardian | Carry deadline, cost, and provider-side resource identity. |
| `rental_repositories` | Retained rental scope | Rental admission | Preserve repository scope and rekey audited aliases before removing the old registry. |
| `pool_machines` | Retained capacity membership | Pool configuration | Keep offered Machines and expiration separate from retired `pools` labels. |
| `machine_records` | Retained origin-tagged rental observations | Rental harvest | Preserve evidence and origin, not control authority. |
| `creation_receipts` | `request_receipts` (creation) | Admitted creation transaction | Keep request fingerprint and launch milestone for crash recovery. |
| `command_answers` | `request_receipts` (served answer) | Server write worker | Keep the expiring answer separate from launch admission. No replay of an unknown result as success. |
| `store_revisions` | `store_revisions` | Transactional revision triggers | Advance domains from their owning tables. Reinitialize subscribers if counters change. |
| `schema_migrations` | `schema_migrations` | Migration runner | Keep the applied frontier. The rewrite extends it, never edits merged history. |

## Main store — Runs, Sessions, and local Steers

| Table | Destination | Single writer | Upgrade source or blocker |
| --- | --- | --- | --- |
| `graph_processes` | `runs` | Run lifecycle | Adopt run ID, compiled definition, cursor ownership, and process evidence. |
| `graph_process_steps` | `run_steps` | Run step lifecycle | Preserve step sequence, iteration identity, and exact exit. Only resolved stops advance the cursor. |
| `task_graphs` | `runs`, `work_local` | Run carrier | Reconcile the pinned graph/cursor with the exact active run. Keep paused positions when there is no live process. |
| `task_summaries` | Derived from Run and Work history | Run completion | Retain any completion payload not reconstructible before replacing summary reads. |
| `agent_sessions` | `sessions` | Session lifecycle | Carry stable IDs, bindings, capture references, provider thread lineage, and attachment fences. |
| `session_events` | `session_inputs`, `history.db` | Session recording | Keep authoritative captures in the main store. Move only evidence that can disappear without breaking resume. |
| `session_activity` | `session_activity` | Session attachment observer | Carry the token and process fence for high-churn readings. Stale readings do not prove liveness. |
| `session_moves` | Session handoff recovery | Session move coordinator | Transfer pending busy-session handoff before retiring this queue. |
| `session_export_changes` | Main-side export position | Session-store export triggers | Keep the main cursor separate from history's cursor or version the export boundary. |
| `task_primary_sessions` | Primary Session role in `sessions` | Session binding transaction | Preserve one selected role per Work and its stable Session ID. |
| `held_terminals` | `held_terminals` | Terminal holder lifecycle | Carry existence and exact exit evidence, never transient viewer state. |
| `agent_limit_recoveries` | Retained local recovery queue | Agent recovery coordinator | Carry next retry and the exact Process that owns it. |
| `steers` | `steers` | Machine-local Steer admission | Resolve Work or Session owner, preserving source/revision dedupe and provenance. Never import into Hub comments. |
| `steer_delivered` | `steer_delivered` | Session Steer delivery | Preserve claim and delivered evidence so an upgrade cannot redeliver a settled Steer. |
| `steer_wake_reading` | Server Steer cursor | Machine server wake loop | Preserve the last scanned Steer sequence. |
| `steer_adapters` | Session attachment capability | Session attachment admission | Invalidate or adopt with the matching Process generation, never from a bare Session ID. |
| `task_update_readings` | Local Steer observation cursor | Task update observer | Carry the prior reading to avoid treating every existing change as new direction. |

## Main store — retirement and bridges

This section names the upgrade dependencies, not the authoritative leaving list.
“None” in the writer column means no target writer. Do not drop a bridge merely
because current callers write its successor. Stop released writers and remove
both trigger directions plus dependent foreign keys in the contract migration.

| Table | Destination | Single writer | Upgrade source or blocker |
| --- | --- | --- | --- |
| `access_profiles` | Retirement pending | None | No runtime reader or writer. LOO-928 still needs to mark the table leaving. |
| `blob_tokens` | No table | None | Recompute token counts from source when needed. |
| `git_tracker_changes` | Hub carriers | None | Retire released Git-tracker mutation and mirror paths together. |
| `git_tracker_conflicts` | Hub refusals | None | Remove the conflict mirror after the last Git carrier. |
| `git_tracker_destinations` | `sync_carriers` | None | Do not map a stale Git ref to a current Hub. Remove route FK dependents. |
| `git_tracker_imports` | Hub receive receipts | None | Retire the Git-only import watermark and mirror. |
| `git_tracker_routes` | Hub carrier routing | None | Drop dependent routes with the old destinations and changes. |
| `git_tracker_seen` | Hub dedupe | None | Retire Git-carrier seen IDs and their change FK. |
| `github_people` | No table | None | Cached GitHub identity was not people or claim authority. |
| `linear_team_checks` | `connector_cursors` | None | Use the scope readings already backfilled to `planning_scope_checks`. |
| `metric_instruments` | No table | None | Chapter metric registration has no target concept. |
| `metric_observations` | No table | None | Chapter graduation evidence is not Work state. |
| `ondemands` | Machine-local rental config | None | Former names do not own durable rentals. |
| `plan_refs` | `sync_carriers` | None | Stop old ref discovery after Hub cutover. |
| `plan_stamps` | Hub per-field conflict ordering | None | Do not translate old stamps into new edits. Preserve unsent fields through the live carrier. |
| `planning_destinations` | `sync_carriers` | None | Remove mirror and route FK edges with the other Git-carrier tables. |
| `planning_peer_changes` | Hub change and outgoing state | None | Remove mirrors; drop FK dependents before their owner table. |
| `planning_peer_conflicts` | Hub refusals | None | Retire the peer conflict mirror. |
| `planning_peer_imports` | Hub receive receipts | None | Retire old import watermarks and mirrors. |
| `planning_peer_observed` | Hub dedupe | None | Retire observed IDs and their old change FK. |
| `planning_peer_routes` | Hub carrier routing | None | Retire route mirrors with their legacy parents. |
| `planning_user` | Personal Hub identity | None | Do not infer Hub membership from a released peer-routing singleton. |
| `pm_project_name_cutover` | No table | None | Upgrade bookkeeping only. The retained names live with Work and tracker links. |
| `pools` | Machine-local capacity config | None | Replace the released `machines.pool` FK before dropping the old labels. |
| `processes` | Run, Session, and operation owner rows | Released writer bridge | Drop only after mirroring and all dependent triggers/FKs stop. The test store still permits bridge fixtures. |
| `project_binding_imports` | Work bindings | None | Legacy YAML receipt is not the binding or the new Wave import receipt. |
| `project_events` | No table | None | Obsolete chapter/Project lifecycle events. |
| `project_transition_items` | No table | None | Drop dependent transition rows before their owner. |
| `project_transitions` | No table | None | Chapter rotation has no target Work concept. |
| `provider_account_limits` | No table | None | Native providers own limits. Retired account-routing observations are not Session evidence. |
| `provider_account_switches` | No table | None | Retired subscription routing is not a thread's ownership history. |
| `provider_accounts` | Legacy transcript-home and account-label resolution only | None | **LOO-928** must transplant these reads or retire them deliberately. A thread's old home comes from this table. |
| `provider_session_accounts` | Session thread lineage, separate from subscription routing | Transcript adoption (legacy home flag only) | **LOO-928** must account for home lookup, adoption and historical attribution before dropping the legacy shape. The planned thread-ownership fact is not a reason to keep subscription accounts. |
| `relocated_task_processes` | Process facts on owner rows | None | Retire the process/work relocation bridge, including Task update triggers. |
| `session_steers` | `steer_delivered` | None | Keep live claims on the successor. Drop legacy delivery FK dependents first. |
| `steer_batches` | Local Steer delivery receipts | None | Remove old Process and Session FKs only after released delivery stops. |
| `steer_deliveries` | `steer_delivered` | None | Retire released batch/session delivery rows, not current dedupe. |
| `task_deletions` | Work tombstones, connector receipts | None | Rely on canonical Work deletion and pending receipt state. |
| `task_issue_identities` | `work_links` | None | Preserve canonical external identity, not the old Wave-scoped lookup. |
| `task_pr_repair_incidents` | `ci_incidents` | None | Use the claim-fenced incident ledger, not the older PR repair observations. |
| `task_ship_events` | Run and landing owner records | Released writer bridge | Remove Process start/end triggers that still read or update this table. |
| `tool_responses` | Typed Run step answers | None | Historical tool responses do not settle a current Stop. |
| `tracker_wave_projects` | Work bindings | `mirror_tracker_wave_projects_*` bridge | Remove the paired `pm_wave_projects` mirror when released membership writes stop. |
| `work_pane_layouts` | Saved Dashboard arrangements | None | Retire the released layout after the Dashboard transition. Audit old repository references if it survives Step 3. |

## History store

| Table | Destination | Single writer | Upgrade source or blocker |
| --- | --- | --- | --- |
| `session_history` | `session_history` | Session history recorder | Retain immutable receipts and attribution. Payload files stay outside SQLite. |
| `turns` | `turns`, daily Hub usage rollups derived from it | Provider turn recorder | Preserve unique Session/thread/turn and recorded usage. Missing usage stays unknown. |
| `session_export_changes` | History-side export position | History export triggers | Preserve the independent position when reconciling with main-store exports. |
| `history_revision` | `history_revision` | History revision triggers | Retain the independent revision or reinitialize readers across the cutover. |

## Retiring `.lf/wave/`

Keep the files and importer until a tagged release contains `3fabc69061`
(`unify_work_tree`) and **each Machine** has run a build containing it against
every repository with authored Wave files. A tagged release alone does not run
the import. For each repository, compare the authored directories with
`SELECT repo_id, path, work_id FROM legacy_wave_imports ORDER BY repo_id, path`.
The receipt path is the lowercase Wave address, without the `.lf/wave/`
prefix. Check coverage by repository ID and path, not by path alone. Resolve
missing receipts or conflicting Work IDs before removing files, import readers,
or the receipt table. The receipt is not a substitute for checking that the
saved brief, settings, and tracker link still belong to the intended Work.

## Repository ID preflight for Step 3

Before `repo_paths` replaces `repository_plans`, run this on **each Machine**.
Use a consistent store snapshot at the inventory schema if the installed
release predates these tables. Do not treat an unreachable Machine or a schema
error as an empty result.

```sh
sqlite3 -readonly "${REPO_PREFLIGHT_DB:-${LF_HOME:-$HOME/.lf}/loopflow.db}" <<'SQL'
.bail on
.headers on
.mode column
BEGIN;
SELECT repo, COUNT(*) AS ids, SUM(selected) AS selected_ids
FROM repository_plans
GROUP BY repo
HAVING COUNT(*) > 1 OR SUM(selected) != 1
ORDER BY repo;

WITH refs(owner, repo_id) AS (
    SELECT 'dashboard_arrangements', repository_id FROM dashboard_arrangements UNION ALL
    SELECT 'dashboards', repository_id FROM dashboards UNION ALL
    SELECT 'legacy_wave_imports', repo_id FROM legacy_wave_imports UNION ALL
    SELECT 'plan_outgoing', repository_id FROM plan_outgoing WHERE repository_id LIKE 'repo_%' UNION ALL
    SELECT 'plan_received', repository_id FROM plan_received WHERE repository_id LIKE 'repo_%' UNION ALL
    SELECT 'rental_repositories', repository_id FROM rental_repositories UNION ALL
    SELECT 'task_creation_intents', repository_id FROM task_creation_intents UNION ALL
    SELECT 'task_orders', repository_id FROM task_orders UNION ALL
    SELECT 'tasks', repository_id FROM tasks UNION ALL
    SELECT 'work_links', repo_id FROM work_links UNION ALL
    SELECT 'work_pane_layouts', repository_id FROM work_pane_layouts
)
SELECT refs.owner, refs.repo_id, p.repo, p.selected, COUNT(*) AS affected_rows
FROM refs
LEFT JOIN repository_plans p ON p.id = refs.repo_id
WHERE refs.repo_id IS NOT NULL AND p.selected IS NOT 1
GROUP BY refs.owner, refs.repo_id, p.repo, p.selected
ORDER BY p.repo, refs.repo_id, refs.owner;
COMMIT;
SQL
```

Use only the selected ID for a path after verifying the checkout's Git common
directory. A path is a locator, not proof that two plan identities denote the
same repository history. Dispose of every referenced alias explicitly (map it
to a proven identity, or preserve it as detached history) and account for
missing parents. Work-tree upgrades materialize a root Work for each plan ID.
Distinguish those roots (`tasks.id = tasks.repository_id`) from actual Work
under an unselected identity. Do not rewrite queued Hub pages across plan
identities or silently discard unselected Work. Rerun the anti-join against
the chosen mapping before dropping the registry.
