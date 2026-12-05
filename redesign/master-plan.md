# Loopflow Next Minor Version — Master Plan (Tier 1)

**Goal:** Reach Loopflow's clean end-destination architecture (~20 honest tables, 4 core runtime nouns, unified GUI + `herdr`/`rex`/Ghostty UX) in **one minor version cutover** across Jack's two Machines (laptop + `mini-heart`), then immediately delete every legacy table, shim, and dual-write.

No 30-day rolling compatibility windows. Optimize for racing cleanly to the new minor version, cutting both Machines over together, and emitting zero legacy debt on the other side.

---

## 1. Guiding Line (What We Are Building Toward)

**Positioning:** An agent orchestrator with a native GUI (Desktop / phone) that *also* plugs cleanly into native terminals (`herdr`, `rex`, Ghostty) — because the orchestrator owns durable `Sessions`, `Workspaces`, and `Runs` independently of whichever view attaches.

**Core Ontology (judged on clarity, not legacy CLI inertia):**
- **`Work`** — One node in a nested tree (`Repository` = root `Work`; derived **Area** = named node, **Task** = deliverable with `Workspace`/`Run`). Carries brief, inherited `work_settings`, inherited `work_memory`, `work_comments`, and optional `work_links`.
- **`Workspace`** — First-class Git execution slot: **1 Workspace = 1 Repo + 1 Worktree + 1 Branch + ≤1 Active PR** (nullable `work_id`, so unowned worktrees and cross-repo Work both work while keeping `1 agent = 1 workspace = 1 repo`). Owns 4 mechanical Rust verbs: `place`, `sync`, `publish`, `land`.
- **`Run`** — One execution of a **`Flow`** (or `Graph`, `4a`) standing on `(work_id?, workspace_id?)` with cursor, step history, and waiting human stops.
- **`Session`** — One durable agent actor — **interactive or headless** (not chat-only) — bound optionally to `(work_id?, workspace_id?)`, attachable from Desktop, CLI, `herdr`, `rex`, or phone.
- **`Steer`** — Machine-local imperative delivered to a `(work_id OR session_id)` before its next tool call, turn, or step. Distinct from Hub-replicated `work_comments`.
- **`Agent`** (`harness:model`, e.g. `claude:fable`) — Routed execution target per Skill + per Work subtree, with quota fallback and usage accounting.
- **`Machine`** — A computer (owned or rented) running checkouts and agents; one acts as Hub. **Invariant: 1 local checkout path per repo per Machine.**

**Four Architectural Moats:**
1. Recursive `Work` tree (downward inheritance, upward rollups, cross-repo `Workspaces`).
2. Composable `Flows` (or `Graphs`) with `Runs` and human stops.
3. Per-Skill `Agent` routing + quota fallback + usage accounting per Skill and per Work subtree.
4. Async `Steer` + durable multi-view `Sessions` (holder/server transport).

---

## 2. Target Schema (~20–21 Honest Tables + `history.db`)

All measured scars from [db-principles.md](file:///Users/jack/src/loopflow.loo-1199-unify-waves-projects/.lf/scratch/db-principles.md) remain non-negotiable: separate `history.db`, owner-row `(pid, os_started_at, exit)` (no `processes` table), partial indexes over bounded live subsets verified unanalyzed and with real `sqlite_stat1`, domain-partitioned `store_revisions`, typed CAS and `seq`-ordered outbox (no JSON state machines), and per-`(session, steer)` receipts.

### Authority 1: Git (team-shared, in repo)
Code, `.lf/skills/`, `.lf/flows/` (or `.lf/graphs/`), `.lf/config.yaml`.

### Authority 2: Hub (`loopflow.db` — personal across your 2 Machines, no replicated FKs)
1. `work` (root = Repository with `remote_url`/identity; `ended_at` + `end_kind` only — no Linear status enum)
2. `work_links` (`tracker | docs | chat` identity & binding ONLY — never observations)
3. `work_settings` (inherited config with `deleted_at` tombstones)
4. `work_memory` (inherited root→leaf durable notes)
5. `work_comments` (shared timeline facts — distinct from local `steers`)
6. `work_claims` (Hub-ordered ownership log)
7–9/11. Hub sync carrier tables (currently 5: `sync_carriers`, `sync_changes`, `sync_unsent`, `sync_outgoing`, `sync_received`; trim if Hub v2 allows 2–3)

### Authority 3: Machine (`loopflow.db` — local execution & observations, never replicated)
10. `repo_paths` (`repo_id PK, path UNIQUE` — 1:1 bijection per Machine; replaces `repository_plans` + `repositories`)
11. `workspaces` (`id PK`, `work_id?`, `repo_id`, `path` with `UNIQUE WHERE ended_at IS NULL`, `branch`, `stack_parent_id`)
12. `pull_requests` (core Git/GitHub delivery + typed `landing_*` + `landing_generation` CAS)
13. `ci_incidents` (webhook/poll deduped CI failures)
14. `runs` (active/past Flow/Graph executions with owner-row `(pid, os_started_at, exit)`)
15. `run_steps` (step history + active human stop)
16. `work_local` (`work_id PK`: `auto_state`, `auto_set_by`, `paused_at`, `stopping_sessions`, `pending_complete`, `pinned_at`, local move state — replaces 5 separate tables)
17. `sessions` (`work_id?`, `workspace_id?`, owner-row PIDs, active `adapter_gen`/`adapter_kind` — replaces `steer_adapters`)
18. `session_activity` (narrow high-churn heartbeat/status side table)
19. `held_terminals` (PTY holder liveness)
20. `steers` (collapsed to `(work_id OR session_id)`, `(source, revision)` uniqueness)
21. `steer_delivered` (per-`(session, steer)` 15 s claim-then-deliver receipts)
22. `link_observations` (Machine-local CI/tracker readings + `*_observed` flags)
23. `connector_outbox` (Hub-drained ONLY, `seq`-ordered, sent-before-I/O crash boundary)
24. `connector_cursors` (per-connector sync cursors)
25. `machines` (+ rentals/pools)
26. `request_receipts` (idempotent `create --run`)
27. `store_revisions` (domain-partitioned: `planning`, `workspaces`, `runs`, `sessions`, `history`)

*(Note: exact count is **21 core tables + Hub sync carrier tables** — 24–26 total including sync machinery, zero hidden tables, zero legacy tables, Desktop layout moved out of core DB. Separate **`history.db`**: `turns` + `session_history`.)*

---

## 3. Concentric Execution Model (Outside-In + Inside-Out → Middle → Cutover)

```
  [PARALLEL NOW — Wave 1]                          [CONVERGES LAST — Wave 2]         [FLAG DAY — Wave 3]

  INNER CORE (Inside-Out)                          MIDDLE CONNECTIVE TISSUE          MINOR-VERSION CUTOVER
  ├─ I.1 Drop ~45 leaving tables + .lf/wave/  ──┐  ├─ M.1 Split ops/task into        ├─ Dry-run on copies of
  ├─ I.2 New inner tables (workspaces, runs,    │  │      ops/work + workspace + run │  laptop + mini-heart DBs
  │      repo_paths 1:1, work_local, steers,    ├─►├─ M.2 Unified Session loader &   ├─ Coordinated upgrade
  │      link_observations) + dual-write bridge │  │      root→leaf prompt/config    ├─ Verify Hub convergence
  └─ I.3 One-shot cutover migration + stat1  ───┘  ├─ M.3 Isolate linear/ behind     └─ Immediate delete sweep
                                                   │      Connector trait               (drop dual-writes, old
  OUTER SURFACES (Outside-In)                      └─ M.4 4-noun Server RPCs & DTOs     RPCs, old CLI, legacy
  ├─ O.1 Vocabulary, docs, config lint, install ─┐        (work/workspace/run/session)  migration chain)
  ├─ O.2 CLI surface (lf work, lf ws, lf session)├─►
  ├─ O.3 Desktop Vision D (0af6af) + local prefs │
  └─ O.4 Harden multi-view, worktrees, git-pr  ──┘
```

**What stays completely untouched throughout:**
- PTY holder & terminal transport (`loopflow-terminal`, `transport/`, `server/loopback.rs`, `mobile/`, `ticket.rs`)
- Harness adapters, provider auth, transcript extraction (`loopflow-harness`, `harness/`, `provider_auth/`, `transcript/`)
- Skill loader, Flow/Graph compiler core, context budget (`skills/`, `graph/`, `prompt/context_budget.rs`)
- Machines, rentals, and install plumbing (`machine/`, `installation.rs`)

---

## 4. Tier 2 Subplans

1. **[subplan-inside-out.md](file:///Users/jack/src/loopflow.loo-1199-unify-waves-projects/.lf/scratch/redesign/subplan-inside-out.md)** — Data Core, Storage & One-Shot Migration (`121 → ~21 core tables`).
2. **[subplan-outside-in.md](file:///Users/jack/src/loopflow.loo-1199-unify-waves-projects/.lf/scratch/redesign/subplan-outside-in.md)** — UX Surfaces: CLI, Desktop Vision D, Docs/Vocabulary, Config/Install, and the 3 Table-Stakes Pain Points.
3. **[subplan-middle.md](file:///Users/jack/src/loopflow.loo-1199-unify-waves-projects/.lf/scratch/redesign/subplan-middle.md)** — Middle Connective Tissue: `ops/` split (`work`/`workspace`/`run`), unified Session loader & root→leaf context, `Connector` boundary, 4-noun Server RPCs & Swift DTOs.
4. **[subplan-cutover.md](file:///Users/jack/src/loopflow.loo-1199-unify-waves-projects/.lf/scratch/redesign/subplan-cutover.md)** — New Minor Version Cutover Playbook for Laptop + `mini-heart` & Immediate Emit/Delete Sweep.

---

## 5. Exit Bar (How We Know the New Minor Version Is Ready)

1. **Data & Perf:** Every query in `query_plans.rs` passes both unanalyzed and under real `sqlite_stat1` harvested from Jack's production DB (`loopflow` + `manabot`'s 775 Works); zero `SCAN` regressions; zero idle writes.
2. **Real Workflows:** All 18 scenarios in [greenfield-eval.md](file:///Users/jack/src/loopflow.loo-1199-unify-waves-projects/.lf/scratch/greenfield-eval.md) pass — including `manabot` PR-less experiments, cross-repo Workspaces, per-Skill + per-Work-tree spend/model attribution, unbound Session steers, and offline laptop ↔ `mini-heart` Hub convergence.
3. **Table-Stakes Feel:** Attaching the same live `Session` across Desktop, Ghostty, `herdr`, `rex`, and phone works smoothly without dropped input or dead views; worktree setup/cleanup and stack/PR landing are reliable and fast.
4. **Zero Legacy Baggage:** Zero `waves`/`projects`/`pm_*`/`repository_plans`/`.lf/wave/` tables or dual-writes remain after the Wave 3 delete sweep.
