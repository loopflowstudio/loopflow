# Loopflow Next Minor Version — Master Plan (Tier 1)

**Goal:** Reach Loopflow's clean end-destination architecture (~20 honest tables, 4 core runtime nouns, unified GUI + `herdr`/`rex`/Ghostty UX) in **one minor version cutover** across Jack's two Machines (laptop + `mini-heart`), then immediately delete every legacy table, shim, and dual-write.

No 30-day rolling compatibility windows. Optimize for racing cleanly to the new minor version, cutting both Machines over together, and emitting zero legacy debt on the other side.

---

## 1. Guiding Line (What We Are Building Toward)

**Positioning:** Lead top-down with the **managed experience** — an agent orchestrator with a native GUI (Desktop / phone) that *also* plugs cleanly into native terminals (`herdr`, `rex`, Ghostty), with the superpower that you can zoom all the way down into bare `lf`, raw terminals, or custom agent-authored Flows/Skills whenever you want. Because the orchestrator owns durable `Sessions`, `Workspaces`, and `Runs`, any UI or terminal attaches without owning the process.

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
17. `sessions` (`work_id?` bind-once, `workspace_id?`, active `(provider, account_id, provider_thread_id)` with `UNIQUE(provider, provider_thread_id) WHERE provider_thread_id IS NOT NULL`, owner-row PIDs, active `adapter_gen`/`adapter_kind` — replaces `steer_adapters`; one `Session` may transition across multiple sequential `(provider, account_id, provider_thread_id)` threads on account/harness switch)
18. `provider_session_accounts` (`(provider, provider_thread_id) PK`, `session_id`, `account_id`, `profile_id` — pins which account/org owns each provider conversation ID across account switches and resumes)
19. `session_activity` (narrow high-churn heartbeat/status side table)
20. `held_terminals` (PTY holder liveness)
21. `steers` (collapsed to `(work_id OR session_id)`, `(source, revision)` uniqueness)
22. `steer_delivered` (per-`(session, steer)` 15 s claim-then-deliver receipts)
23. `link_observations` (Machine-local CI/tracker readings + `*_observed` flags)
24. `connector_outbox` (Hub-drained ONLY, `seq`-ordered, sent-before-I/O crash boundary)
25. `connector_cursors` (per-connector sync cursors)
26. `machines` (+ rentals/pools)
27. `request_receipts` (idempotent `create --run`)
28. `store_revisions` (domain-partitioned: `planning`, `workspaces`, `runs`, `sessions`, `history`)

*(Exact count: **22 core tables + Hub sync carrier tables** — zero hidden tables, zero legacy tables, Desktop layout moved out of core DB. Separate **`history.db`**: `turns` + `session_history`.)*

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

## 5. Settled Invariants, Made-Impossible Edge Cases & UX Diversions

Every dropped edge case becomes a SQL/type constraint plus a clear diversion to the blessed workflow (never a silent fallback).

| # | Status | Invariant (Made Impossible) | Blessed Workflow & UX Diversion |
|---|---|---|---|
| 1 | **Locked** | **1 local checkout path per repo per Machine** (`repo_paths(repo_id PK, path UNIQUE)`; kills `repository_plans` multi-identity `selected=0\|1`). | Auto-relink if old path moved (`Updated <repo> path → <new>`). If a second clone exists beside the first, refuse Work/Workspace ops and print `lf ws create <name>` or `lf repo move`. |
| 2 | **Locked** | **Standard managed worktree root: `~/.lf/workspaces/<repo>/<slug>`** (keeps `~/src/` clean and avoids nesting inside repo `.lf/`; optional machine-level `workspaces_dir` override for external drives). No bare-repo fallback ladders or custom layout guessing. | Detached HEAD or bare repo errors plainly (`git switch -c <branch>` / clone a working checkout). |
| 3 | **Tentatively locked** | **2-Authority Config (Authority determines storage, not granularity):** `.lf/config.yaml` in Git = team-shared repo defaults (read-only to `lf`, strict YAML parse, no AST patching); `work_settings` in SQLite (Hub-synced) = personal settings across **Global → Repo → Area → Task** (no `~/.lf/config.yaml` drift, no `.lf/config.local.yaml`, no `.lf/wave/`). | Repo-specific skills (`manabot` vs `loopflow`) live on their Repo Work instead of mixing into Global. Interactive Skill→Agent matrix (`lf config` TUI + Desktop, showing spend/tokens from `history.db`) + typed `lf config set/explain` for agents. One-time import of `~/.lf/config.yaml` at cutover. |
| 4 | **Locked** | **≤1 active open PR per Workspace at a time** (`UNIQUE(workspace_id) WHERE state = 'open'`), while preserving full history of sequential merged/closed PRs on the same Workspace/Work. | If GitHub manually has >1 open PR for the branch, refuse `publish`/`land` with both URLs to close the duplicate first. |
| 5 | **Locked** | **≤1 active primary `Run` per `Workspace`** (prevents two Flows fighting over one Git branch), **unlimited `Sessions` and agent-spawned subagents** inside that Workspace, and **ephemeral / agent-authored Flows & Skills** (`lf run --flow .lf/scratch/flow.yaml` / inline spec) as first-class citizens alongside `.lf/flows/`. | Starting a second Run on a busy Workspace prints the active Run + `lf steer` / `lf run pause` / child Work options. Docs & prompts actively encourage agents to compose task-specific Flows/Skills. |
| 6 | **Locked** | **1 Loopflow `Session` → N sequential `(provider, account_id, provider_thread_id)` threads** (unavoidable on Claude account/org switch or harness switch; tracked via `provider_session_accounts`), **but never 2 Loopflow Sessions owning the same active `provider_thread_id`** (`UNIQUE(provider, provider_thread_id)` on `sessions`). `Session.work_id` is bind-once. | Resuming a known provider thread ID attaches directly to its owning Session (zero ambiguity). Switching accounts/harnesses updates the same Loopflow Session to the new provider thread while pinning the old thread's account. |
| 7 | **Locked** | **No bidirectional tracker status-machine mirroring.** Core `work` is strictly `open \| ended (done \| retired \| abandoned)`; tracker states live in read-only `link_observations` + one-way milestone pushes via `connector_outbox`. | Show custom Linear states as a read-only badge linking to Linear. |
| 8 | **Locked (simpler, 100%-working promise)** | **Single-Machine live execution; never promise live mid-step teleportation or fragile cross-Machine harness-transcript migration.** Make `lf work move --to <machine>` work **100% reliably across every harness** (including `agy`) by doing a clean checkpoint handoff: stop local `Run` → commit/push branch → claim on target Machine → check out fresh `Workspace` → continue `Run` with Work brief/memory/scratch/summary (never failing because a harness conversation can't move). | Commands for a Work owned by `mini` forward via remote RPC; `lf work move --to mini` always succeeds on any harness once stopped/paused (or stops cleanly first), instead of 90%-working / 0%-working transcript moves. |
| 9 | **Locked** | **`Work` and `Workspace` require Git, while bare `lf` / `lf <skill>` ALWAYS works outside a Git repo** with minimal infrastructure (no server dependency, not surfaced in Desktop/mobile) and injects basic Loopflow instructions so an agent can `git init` / create a repo and step straight into managed Work. | Running bare `lf` in `~` opens cleanly with a short note that Work/Workspace features activate inside a repo; running `lf work ...` outside Git prints `git init` / `cd <repo>` or bare `lf`. |

---

## 6. Rewrite Process Rules (How We Avoid Recreating the 500k-Line Bloat)

1. **Deletion is part of the Task — track net lines & tables deleted.** No 30-day rolling deprecation waits while we have no users; Wave 3 delete sweep is a hard gate before new features.
2. **Encode the new boundaries in `check_architecture.py` *first* (Wave 1, before Wave 2):** forbid `ops/work` importing `git/` or `linear/`, forbid `ops/workspace`/`ops/run` importing `linear/`, forbid Hub tables holding local observations or FKs to Machine tables, forbid `lf` writing `.lf/config.yaml`.
3. **Make dropped edge cases impossible in SQL/types with loud UX diversions** (zero silent fallbacks).
4. **Freeze working low-level rails:** do not "while we're here" rewrite `loopflow-terminal`, `transport/`, `harness/`, `provider_auth/`, or `graph/` core unless fixing a concrete bug in `multi-view`, `worktrees`, or `git-pr`.
5. **Keep every Task inside one ring:** Wave 1 Tasks stay strictly Inside-Out or Outside-In (no 6-layer mega-PRs); every Storage Task verifies `query_plans` against real `sqlite_stat1` from `loopflow` + `manabot`.
6. **Feature freeze until Wave 3 Delete Sweep lands + daily-drive early** on Wave 1 CLI/Desktop so real friction shapes Wave 2 before Middle RPCs lock.

---

## 7. Exit Bar (How We Know the New Minor Version Is Ready)

1. **Data & Perf:** Every query in `query_plans.rs` passes both unanalyzed and under real `sqlite_stat1` harvested from Jack's production DB (`loopflow` + `manabot`'s 775 Works); zero `SCAN` regressions; zero idle writes.
2. **Real Workflows:** All 18 scenarios in [greenfield-eval.md](file:///Users/jack/src/loopflow.loo-1199-unify-waves-projects/.lf/scratch/greenfield-eval.md) pass — including `manabot` PR-less experiments, cross-repo Workspaces, per-Skill + per-Work-tree spend/model attribution, unbound Session steers, and offline laptop ↔ `mini-heart` Hub convergence.
3. **Table-Stakes Feel:** Attaching the same live `Session` across Desktop, Ghostty, `herdr`, `rex`, and phone works smoothly without dropped input or dead views; worktree setup/cleanup and stack/PR landing are reliable and fast.
4. **Zero Legacy Baggage:** Zero `waves`/`projects`/`pm_*`/`repository_plans`/`.lf/wave/` tables or dual-writes remain after the Wave 3 delete sweep.
