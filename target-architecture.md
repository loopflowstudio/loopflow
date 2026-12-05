# Loopflow Target Architecture & Clean-Cutover Plan

End-destination design assuming **no external users yet** — taking advantage of this window to reach a spotless, zero-legacy schema (~30 honest tables vs 121 today) while keeping every measured DB perf and crash-recovery invariant intact.

## 1. Three Authorities (Hard Partition)

1. **Git (team-shared, in repo):** code, `.lf/skills/`, `.lf/flows/` (or `.lf/graphs/`), `.lf/config.yaml`, repo docs.
2. **Hub (personal across your own Machines — explicit typed export set, no SQLite FKs across replicated edges):**
   - `repositories` (canonical identity)
   - `work` (single recursive tree; derived **Area** = `name IS NOT NULL`, **Task** = deliverable with `Workspace`/`Run`; `ended_at` + `end_kind` only — no Linear status enum)
   - `work_links` (identity & binding ONLY for `tracker | docs | chat` — never CI/tracker observations)
   - `work_settings` (personal inherited config with `deleted_at` tombstones)
   - `work_memory` (durable notes inherited root-to-leaf, preserving notes handed up on retire)
   - `work_comments` (shared timeline facts: teammate comments, reports — distinct from local `steers`)
   - `work_claims` (Hub-ordered ownership log; never silently cancels a local open claim)
   - Hub carrier state (5 explicit tables): `sync_carriers`, `sync_changes`, `sync_unsent`, `sync_outgoing`, `sync_received`
3. **Machine (local execution, observations & UI — NEVER replicated on Hub):**
   - `repo_paths` (local checkout path → canonical `repo_id`)
   - **`workspaces`** — First-class primitive (**1 Workspace = 1 Repo + 1 Worktree + 1 Branch + ≤1 Active PR**); `work_id` nullable so unowned worktrees and multi-repo Work (0 / 1 / N Workspaces per Work) both work while keeping `1 agent = 1 workspace = 1 repo`. `path` is NOT globally unique. Owns only 4 Rust state-machine verbs: `place`, `sync`, `publish`/`submit`, `land`.
   - Core Git/GitHub delivery (typed & generation-fenced): `pull_requests`, `pr_landings` (CAS on `(id, generation)`), `ci_incidents` (webhook/poll deduped)
   - **`runs` & `run_steps`** — Execution of a `Flow`/`Graph` standing on `(work_id?, workspace_id?)` with cursor, waiting stop, and owner-row `(pid, os_started_at, exit)` directly (no `processes` table!)
   - Independent Work controls: `work_auto` (with `set_by`), `work_pauses` (with `stopping_sessions`), `work_completions`, `work_pins`, `work_moves`
   - **`sessions` + `session_activity` + `held_terminals`** — Durable multi-view conversations `(work_id?, workspace_id?)` with owner-row `(agent_pid, agent_os_started_at, attached_pid, ...)` and narrow high-churn `session_activity`
   - **`steers` + `steer_delivered` + `steer_adapters`** — Scope collapsed to `(work_id OR session_id)`, keeping `(source, revision)` uniqueness, 15 s claim-then-deliver receipts, per-generation auth, and filesystem marker files
   - Connector local state (typed, outside core): `link_observations` (Machine-local CI/tracker readings with `*_observed` flags), `connector_outbox` (Hub-drained ONLY, `seq`-ordered, sent-before-network-I/O crash boundary), `connector_cursors`
   - Operational tables: `machines` (+ rentals/pools), `request_receipts` (idempotent `create --run`), `store_revisions` (domain-partitioned: `planning`, `workspaces`, `runs`, `sessions`, `history`), `desktop_dashboards`
4. **Separate History Store (`history.db`, separate write lock, deletable anytime):**
   - `turns` (deduped by `(session_id, provider_thread, provider_turn)`, carrying `work_id`, `workspace_id`, `skill`, `step`, `provider`, `model`, input/output/cache/reasoning tokens, `cost_usd`, `payload_path`) + `session_history`.

## 2. Positioning & Four Architectural Moats

**Positioning:** An agent orchestrator with a native GUI (Desktop / phone) that *also* works natively with terminal workflows (`herdr`, `rex`, Ghostty) — because the orchestrator owns durable `Sessions`, `Workspaces`, and `Runs` independently of whichever UI or terminal attaches to them.

**Vocabulary note (judged on clarity, never CLI inertia):**
- **`Session`** = a durable agent actor — **interactive or headless** (not "chat-only").
- **`Agent`** (`harness:model`, e.g. `claude:fable`) = the routed execution target; if we ever want `Agent` free for prose, `Model` (`harness:model`) works too.

**Four architectural moats (everything else — review pages, land, rentals, mid-thread switching — composes on top; honest evidence is a principle):**
1. **Recursive `Work` tree** (downward inheritance, upward rollups, derived Area/Task roles, anchored to a primary `Repository` with optional secondary `Workspaces` in other repos).
2. **Composable `Flows` (or `Graphs`) with `Runs` and human stops** (loops, `xor:`, PR-less experiments, off-main-thread workers).
3. **Per-Skill `Agent` (`harness:model`) routing + quota fallback + usage accounting per Skill and per Work subtree.**
4. **Async `Steer` + durable multi-view `Sessions`** (holder/server transport surviving upgrades, reconnects, and attaching from native GUI, CLI, `herdr`, `rex`, or phone).

## 3. Clean-Cutover Execution Sequence (No 5-Month Rolling Waits Needed)

Because there are no external users yet, we can migrate cleanly on Jack's own Machines in **4 focused, shippable Tasks** after `LOO-1199` lands:

1. **Task A — Hardening & Clean Cutover Foundation (`ee98b5` + drop legacy dead weight):**
   - Fix the 2 doc contradictions (`docs/dev/index.md` / `website/architecture.html`: Steers local vs Comments synced; GitHub core vs `work_links`).
   - Run the ~45 already-due `leaving` drops (`processes`, `pm_*`, `plan_refs`, `plan_stamps`, `task_changes`, `project_changes`, `task_state_deliveries`, `task_comment_deliveries`, etc.) plus `.lf/wave/` + `legacy_wave_imports` removal (`ee98b5`).
   - Immediately cuts schema from **121 → ~70 tables** with zero new concepts.
2. **Task B — First-class `Workspace` + `Run` + Clean `work` Schema Cutover (one-shot DB cutover on Jack's Machines):**
   - Promote `workspaces` (`id`, `work_id?`, `repo_id`, `path`, `branch`, `parent_pr_id`) so unowned worktrees and cross-repo Work work cleanly while hardening the 3 table-stakes pain points (`multi-view`, `worktrees`, `git-pr`).
   - Rename `tasks` → `work` (dropping dual-writes to `waves`/`projects` and Linear status columns off core `work`), rename `task_graphs`/`graph_processes` → `runs`/`run_steps`, split `link_observations` off `work_links`, and collapse `steers` 4 scope columns into `(work_id OR session_id)`.
   - Brings schema cleanly to **~30 honest tables** in one clean personal cutover (stop servers on laptop + `mini-heart`, run cutover migration, upgrade both together).
3. **Task C — Unified `work.*` / `workspace.*` / `run.*` / `session.*` Server RPCs + Desktop Vision D (`0af6af`):**
   - Replace `task.*` + `wave.*` RPCs with the clean resource surface; build Desktop Vision D on the fractal `Work` tree + cross-repo views + `Workspace`/`Run` inspection.
4. **Task D — Vocabulary Cutover (`Flow` vs `Graph`, if keeping `4a`):**
   - Rename user-facing `Graph` → `Flow` (`lf flow`, `.lf/flows/`, Desktop/docs) while keeping `Run` as the execution noun (and renaming Loopflow's `flow` area to avoid collision).
