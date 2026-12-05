# Subplan I — Inside-Out: Data Core & Storage (Tier 2)

**Scope:** `rust/loopflow-storage/` (89k lines) + `rust/loopflow-execution/src/store/` (18k lines).
**Goal:** Shrink from **121 tables → ~21 core tables (+ Hub sync)**, enforce 1 local checkout path per repo per Machine, and prepare a clean one-shot migration for the new minor version — running in parallel with Outside-In UX work.

---

## Phase I.1 — Free & Immediate Cleanup (Start Right After `LOO-1199` Lands)
*Zero dependencies on UX or middle-layer work; immediately removes ~50 tables of dead weight.*

1. **Drop ~45 already-marked `leaving` tables** (`processes`, `pm_*`, `plan_refs`, `plan_stamps`, `task_changes`, `project_changes`, `task_state_deliveries`, `task_comment_deliveries`, etc.) and their obsolete `sqlite/` modules, tests, and fixtures.
2. **Retire `.lf/wave/` & `legacy_wave_imports` (`ee98b5`):** delete `.lf/wave/` files from repo and remove the one-release read fallback.
3. **Fix the 2 doc contradictions** in `docs/dev/index.md` & `website/architecture.html` (Steers are Machine-local, only Comments sync on Hub; GitHub is core `Workspace` delivery, not `work_links`).
4. **Outcome:** `121 → ~70 tables`, smaller `store_revisions` trigger surface, cleaner storage crate.

---

## Phase I.2 — New Inner Core Tables (Parallel With Outside-In CLI/Desktop)
*Build the exact target schema cleanly behind short-lived dual-write/view bridges only where needed so `main` stays green during the race to the new minor version.*

1. **1-Path-Per-Repo-Per-Machine (`repo_paths`):**
   - Replace `repository_plans` (446 lines of `selected=0|1` multi-identity CAS) with `repo_paths(repo_id PK, path UNIQUE NOT NULL)` (`WITHOUT ROWID`).
   - Collapse `repositories` into root `work` rows (`parent_id IS NULL`, carrying `remote_url`/repo identity).
   - Add clean move/relink helper (`lf repo move` / auto-relink when old path is gone; explicit error if two clones exist).
2. **First-Class `workspaces`:**
   - `workspaces(id PK, work_id NULLABLE, repo_id NOT NULL, path NOT NULL, branch, base_commit, stack_parent_id, ended_at, created_at, updated_at)`.
   - Standard managed root: `~/.lf/workspaces/<repo>/<slug>` (optional machine-level `workspaces_dir` override for external drives); no bare-repo fallback ladder or custom layout guessing.
   - Partial unique index: `UNIQUE(path) WHERE ended_at IS NULL`.
   - Supports unowned worktrees (`work_id IS NULL`) and multi-repo Work (0 / 1 / N Workspaces per Work across repos; ≤1 active Workspace per `(Work, Repo)`).
3. **Clean `work` & `work_local`:**
   - Rename `tasks` → `work` (drop Linear status columns; keep `ended_at` + `end_kind` only; keep `short_name` sibling-unique partial index).
   - Consolidate `work_auto`, `work_pauses`, `work_completions`, `work_pins`, `work_moves` → single Machine-local `work_local(work_id PK, ...)`.
   - Move `desktop_dashboards` out of core DB (Desktop local storage).
4. **Clean `runs` & `run_steps`:**
   - Rename `task_graphs` + `graph_processes` + `graph_process_steps` → `runs` + `run_steps` with owner-row `(pid, os_started_at, exit)` directly on `runs`/`run_steps` (no `processes` table).
   - Explicitly model waiting human stops (`waiting_kind`, `waiting_prompt`, `waiting_at`) on `run_steps`.
5. **Clean `sessions`, `provider_session_accounts`, `steers`, `pull_requests`, and Connector Local State:**
   - Fold `steer_adapters` columns (`adapter_gen`, `adapter_kind`) onto `sessions`; enforce `UNIQUE(provider, provider_thread_id) WHERE provider_thread_id IS NOT NULL` and bind-once `work_id`; keep `session_activity` narrow and separate.
   - Keep `provider_session_accounts((provider, provider_thread_id) PK, session_id, account_id, profile_id)` so one Loopflow `Session` can transition across multiple sequential `(provider, account_id, provider_thread_id)` threads (account/harness switch) while pinning each thread to its owning account.
   - Collapse `steers` 4 scope columns into `(work_id, session_id)` with `CHECK((work_id IS NOT NULL) != (session_id IS NOT NULL))`; keep `steer_delivered` 15 s claim-then-deliver receipts.
   - Fold 1:1 `pr_landings` typed state + `landing_generation` CAS onto `pull_requests`, with `UNIQUE(workspace_id) WHERE state = 'open'` (≤1 active open PR at a time, preserving full history of sequential merged PRs); keep `ci_incidents`.
   - Split `link_observations` (Machine-local) off replicated `work_links` (`tracker | docs | chat` identity only).
   - Keep `connector_outbox` (`seq`-ordered, Hub-drained only) and `connector_cursors`.
6. **Audit Hub Sync Carrier Tables:**
   - Confirm whether `sync_carriers`/`sync_changes`/`sync_unsent`/`sync_outgoing`/`sync_received` stays 5 tables or compresses cleanly to 2–3 (`sync_peers`, `sync_log`, `sync_outbox`) during the minor-version cutover.

---

## Phase I.3 — One-Shot Migration & Query-Plan Gate (Feeds Wave 3 Cutover)
1. Write a single deterministic forward migration from `LOO-1199` schema → target ~21-core-table schema.
2. Test migration on real copies of both Jack's laptop DB and `mini-heart` DB (covering `loopflow` + `manabot` with 775 Works).
3. Refresh `query_plans.rs` (`MEASURED` stats + unanalyzed + analyzed tests) for every hot selector:
   - `work` path/bare name lookup, active children, subtree rollup
   - `workspaces` lookup by `(work_id)` and active `(path)`
   - `runs` active/waiting scans (partial index `WHERE ended_at IS NULL`)
   - `steers` pending lookup for `(session_id)` and `(work_id)`
   - `work_links` + `link_observations` join
4. Verify zero `SCAN` regressions and zero empty writes on idle ticks.
