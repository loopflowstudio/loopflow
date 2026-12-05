# Subplan M — Middle Connective Tissue (Tier 2 — Goes Last)

**Scope:** `rust/loopflow-execution/src/ops/` (53k lines), `prompt/` (5.6k), `config/` (8.1k), `linear/` (6.2k), `rust/loopflow/src/server/` (17.9k), Swift DTO mirrors.
**Why this goes last:** These modules connect the inner SQLite tables to the outer CLI/Desktop surfaces. Doing them once both ends are settled avoids rewriting the middle twice and lets us delete all transitional adapters in one pass.

---

## Phase M.0 — Mechanical Boundary Guards First (`scripts/check_architecture.py`)
*Land right alongside Wave 1 so CI enforces the new seams before Wave 2 refactors start:*
- Forbid `ops/work` from importing `git/` or `linear/`.
- Forbid `ops/workspace` and `ops/run` from importing `linear/`.
- Forbid Hub-replicated tables from holding local observations (`*_observed`, `meta_json`) or FKs to Machine tables.
- Forbid `lf` from writing to `.lf/config.yaml`.

---

## Phase M.1 — Split `ops/task*` (17.5k Lines) into 3 Clean Owners
Break the god-module cleanly along the real domain boundaries:

1. **`ops/work`** (pure planning tree — zero Git, zero Linear):
   - Tree CRUD (`create`, `reparent`, `rename`, `retire`, `abandon`), `work_settings`, `work_memory`, `work_comments`, `work_links`, `work_claims`, `work_local` (`auto`, `pause`, `pin`, `complete`), and subtree spend rollups.
   - Clean, 100%-reliable **`move --to <machine>`** across **every** harness (including `agy`): stop local `Run` → commit/push branch → claim on target Machine → check out fresh `Workspace` → continue `Run` seeded with brief/memory/scratch/summary (never failing on non-portable harness transcripts).
2. **`ops/workspace`** (one cohesive Git/worktree/PR state machine):
   - Pulls worktree placement out of `ops/task`, plus `ops/pr.rs` (3.6k), `ops/pr_landing.rs` (1.9k), `ops/sync.rs` (1k), `ops/branch_prune.rs` (0.7k).
   - Owns strictly the 4 mechanical verbs (`place`, `sync`, `publish`, `land`) against `workspaces`, `repo_paths`, `pull_requests` (with `landing_generation` CAS), and `ci_incidents`.
   - Enforces `1 agent = 1 workspace = 1 repo`, unowned workspaces (`work_id IS NULL`), and cross-repo workspaces attached to a `Work`.
3. **`ops/run`** (Flow/Graph execution lifecycle):
   - Owns starting, stepping, pausing, resuming, and answering human stops on `runs` + `run_steps` for `(work_id?, workspace_id?)`.
   - Deletes `ops/wave_lifecycle.rs` and `ops/task_execution.rs`.

---

## Phase M.2 — Unified Session Loader & Root→Leaf Context
1. **Collapse `ops/human_session*` (8.2k lines) into `ops/session`:**
   - Replace the 4 parallel lookup/launch paths (`repo-session`, `wave-session`, `task-session`, ad-hoc) with one unified loader: resolve optional `Work` + optional `Workspace` → load or open `Session` (interactive or headless) → attach viewer.
   - Simplify `engine/steer.rs` to target `(work_id OR session_id)` via `steers` + `steer_delivered` (removing the 4-scope matrix and `steer_adapters` table).
2. **Collapse `prompt/` (5.6k) & `config/` (8.1k) into a single root→leaf walk:**
   - Resolve `[root_work, ..., parent, work]` in one pass: fold `work_settings` over `.lf/config.yaml` + `.lf/config.local.yaml`, concatenate `work_memory` root→leaf, and read `scratch` from the attached `Workspace`.
   - Delete all Wave/Project/Task prompt branches and `.lf/wave/` lookups.

---

## Phase M.3 — Isolate External Connectors Behind One Seam
*Targets `linear/` (6.2k) + `ops/linear*` (8.7k) + `ops/tracker*` (1.7k) ≈ 16.6k lines.*

1. Define one `Connector` trait covering inbound observation/sync and outbound draining for `tracker | docs | chat`.
2. Move all Linear-specific state mapping, status translation, and webhook/poll ingestion behind the Linear connector:
   - Inbound reads write `work_links` (identity only, Hub) + `link_observations` (local read cache, Machine) + `work_comments` (shared facts, Hub).
   - Outbound mutations enqueue into `connector_outbox` (`seq`-ordered, Hub-drained only, sent-before-network-I/O crash boundary).
3. Remove all direct `linear::*` imports from `ops/work`, `ops/workspace`, `ops/run`, `server/service.rs`, and core `Work` structs.

---

## Phase M.4 — Unified 4-Noun Server RPCs & Wire DTOs
*Targets `server/service.rs` (5.7k), `server/schema.rs`, `subscriptions.rs`, `plan_sync.rs`, and Swift mirrors.*

1. **Replace overlapping `task.*`/`wave.*`/`project.*`/`pm.*`/`graph.*` RPCs** with:
   - `work.*`, `workspace.*`, `run.*`, `session.*`, `config.*`, `machine.*`, `sync.*`, `subscribe`.
2. **Pin wire DTO fixtures** in `tests/fixtures/dto/` (zero defaults, strict required-nullable keys, Rust + Swift round-trip tests).
3. **Slim `subscriptions.rs`, `recovery.rs`, and `plan_sync.rs`:**
   - Watch only the 5 clean revision domains (`planning`, `workspaces`, `runs`, `sessions`, `history`).
   - Replicate only the 6 core Hub tables (`work`, `work_links`, `work_settings`, `work_memory`, `work_comments`, `work_claims`).
4. **Cut the cord:** repoint CLI (Subplan O.2) and Desktop Vision D (Subplan O.3) off any transitional adapters onto the 4-noun RPCs and delete all compatibility shims.
