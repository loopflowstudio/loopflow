# Greenfield Design: Astra + Fable Critique, Counter-Proposal & Real-World Evaluation Rubric

Sources mined:
- **Adversarial critiques:** `.lf/scratch/critique-astra.md` (`codex:gpt-6.2-astra`) and `.lf/scratch/critique-fable.md` (`claude:fable`)
- **Marketing & user docs:** `website/home.html`, `website/content.yaml`, `docs/{work,sessions,config,telemetry,orchestration,surfaces,subscriptions}.md`
- **Live `manabot` usage:** `~/src/manabot/.lf/{config.yaml,graphs/,skills/,wave/}` (775 Works, 244 open, 6 areas, 7 custom Graphs, 27 custom Skills)
- **Past usage & skill-remapping sessions:** `Fable usage` (`session_3dc1caa8`), `Codex usage drain` (`session_178c6174`), `LOO-1105` (5,796 sessions / 449 CI incidents / 53–61K cold-start prompts), `LOO-1101` (`lf resume -a claude:fable` in unowned worktree), `~/.lf/config.yaml` (45 skill→agent mappings across 5 models & 3 harnesses)
- **Prior Work-model direction:** `LOO-1199`, `LOO-1190`, `LOO-1187`, `LOO-996`, `LOO-1250`, `LOO-1249`, `LOO-997`

---

## Part 1: Where Astra & Fable Tore Holes in the 14-Table Proposal

Both models independently converged on **six fatal breaks** and **two premature complexities**:

| Proposed shortcut | Why BOTH Astra & Fable rejected it |
| --- | --- |
| **1. `work_feed` + `steer_cursor_seq`** *(worst failure)* | Breaks direct Session steers (`work_id IS NULL`), breaks ancestor/repo steer inheritance, injects reports back into their own writer, cannot express holes after reparenting/late bind/selective claims (`claim_chat_steers` taking seq 50 while 45 waits), drops 15 s claim-before-print crash recovery, loses `(source, revision)` idempotency, and leaks local steers onto Hub with conflicting `AUTOINCREMENT` sequences. |
| **2. Unified `processes` table** | Re-proposes a table `SCHEMA.md` explicitly marked leaving under `LOO-965` (`170,688` rows, 14 indexes). Owner rows hold their own `(pid, os_started_at, exit)` directly; `kind` partial index still scans all unended processes of a kind; ended rows are history, not live state. |
| **3. `connector_state` JSON blob** | Loses generation-fenced CAS on `pr_landings` (stale supervisor A overwriting B), loses `seq`-ordered outbox drain + sent-before-network-I/O crash boundary (`tracker_actions`), loses webhook-vs-poll dedupe (`ci_incidents`), and leaves ambiguous *which* Machine drains the tracker (N Machines = N duplicate comments). |
| **4. Replicated `work_links.meta_json` cache** | Putting CI/tracker observations on a synced row turns every poll into Hub churn + subscription wakeups, allows older observations to overwrite newer ones, and can tear `(head_sha, check_verdict)`. Link **identity/binding** is synced; **observations** are Machine-local. |
| **5. Runtime parent-Machine fallback (`work_claims`)** | Routing a child by an asynchronously replicated parent claim lets two Machines launch the same child twice, routes to a teammate's Machine, and silently relocates paused children when a parent moves. Placement must stay an explicit personal setting resolved once at first launch. |
| **6. `work_ancestors` closure table** | Unjustified by data (real trees are ~2,265 nodes at max depth 4; settings ancestry is 10 µs median on 10k rows). Creates silent corruption risk on out-of-order Hub import/reparent/retire, multiplies write-lock cost under SQLite's single writer, and adds a third encoding of ancestry. Astra proved a single index `(repository_id, lower(short_name)) WHERE short_name IS NOT NULL` fixes the ended-name scan directly. |
| **7. Missing operational state ("121 → 15" mirage)** | ~45 of today's 121 tables are already marked leaving. The 15-table count omitted Hub carrier receipts (`plan_outgoing`/`plan_received`/`plan_unsent`/`plan_changes`/`plan_carriers`), idempotent mutation receipts (`creation_receipts`, `command_answers`), `store_revisions`, `session_activity` (idle wake), `steer_adapters`, `task_moves`, `task_retirements`, rentals/pools, and Desktop dashboards. |
| **8. Additional sharp catches** | `work_runs` conflates independent lifetimes (`auto=off` before any Graph, `stopping_sessions` on pause, PR-less completion requests, taskless `lf -b research` Graphs); `workspaces.path UNIQUE` forbids multiple Works/agents sharing a worktree; `work.id` must preserve the custom filing UUID marker for cross-Machine discovery; `work_memory` must retain notes handed up from retired named descendants; FKs on replicated tables fail on out-of-order Hub pages; per-repo `root_id` leaves cross-repo Work open. |

---

## Part 2: Counter-Proposal — The Honest ~25-Table Architecture

Synthesized from Astra's operational guards + Fable's 7-point counter-proposal: **collapse concepts where concepts were genuinely duplicated, never by stuffing state machines into JSON or deleting crash/replay receipts.**

### Core Planning (Replicated via Hub — explicit typed `PlanRecordKind`, no FKs on replicated edges)
1. **`work`** — `(id, parent_id, root_id, name COLLATE NOCASE, title, summary, description, rank, planned_branch, published_pr_json, ended_at, end_kind, superseded_by_id, created_at, updated_at)`. One recursive node; no closure table; `INDEX(root_id, name) WHERE name IS NOT NULL`.
2. **`work_links`** — Identity & binding ONLY `(id, work_id, root_id, provider, kind, external_id, external_scope_id, identifier, url, unlinked_at, created_at, updated_at)`. No mutable CI/tracker observations here!
3. **`work_settings`** — Personal inherited settings `(work_id, key, value_json, deleted_at, updated_at)` with explicit tombstones so unsets replicate cleanly. One inherited `machine` setting (no runtime claim fallback).
4. **`work_memory`** — `(id, work_id, source, body, retired_at, created_at, updated_at)`.
5. **`work_comments`** — Replicated shared comments/reports `(id, work_id, author_json, body, external_id, provider_revision, created_at)`. Distinct from local steers.
6. **`work_claims`** — Hub-ordered ownership log `(id, work_id, machine_id, machine_label, seen_claim_id, ordered_at, kind)`. Local open claims are never silently cancelled by a peer entry.
7. **Hub carrier state (5 small honest tables)** — `sync_carriers`, `sync_changes`, `sync_unsent`, `sync_outgoing`, `sync_received` (preserves frozen-page retries, per-field merges, and replay dedupe).

### Connectors (Strictly outside core; typed wherever a value fences a side effect)
8. **`link_observations`** *(Machine-local)* — Typed `(link_id, revision, observed_at, head_sha, verdict_json, remote_state, remote_assignee, remote_due_date, remote_project_id, removed_at)`. Separates "never observed" from "absent"; never tears `(head_sha, verdict)`.
9. **`connector_outbox`** *(Hub-drained only!)* — Typed `seq`-ordered outbox `(seq, id, work_id, provider, subject, phase: queued|sent|confirmed|retired, value_json, base_json, remote_id, confirmed_rev, error, sent_at)`.
10. **`pr_landings`** + **`ci_incidents`** *(Machine-local, typed)* — Generation-fenced CAS `(id, work_id, repo, pr_number, generation, requested_head_sha, observed_head_sha, merge_sha, state, supervisor_pid, heartbeat_at, blocked_reason)` + webhook/poll deduped repair reservations.
11. **`connector_cursors`** — Pure opaque sync watermarks `(provider, scope_key, cursor_json, synced_at)`.

### Execution & Sessions (Machine-local; owner rows hold their own `(pid, os_started_at, exit)`)
12. **`workspaces`** — `(work_id, path, slug, branch, base_commit, parent_pr_link_id, updated_at)` — `path` NOT globally unique so siblings/helpers can share a worktree.
13. **`work_graphs`** + **`work_controls`** — Frozen Graph + cursor + step history (`graph_runs`, nullable `work_id` for taskless Graphs!) kept separate from independent controls (`auto` + `set_by`, `paused_at` + `stopping_sessions`, `completion_request` + `error`).
14. **`work_pins`** — Strictly local sidebar UI state.
15. **`sessions`** + **`session_activity`** — Durable conversation `(id, work_id, interactive, title, provider, model, primary_scope, held_terminal_id, attachment_token, agent_pid, agent_os_started_at, ...)` + narrow hot-updated `session_activity` (yielded, open_tools, pending_input) so idle checks don't churn the wide row.
16. **`steers`** + **`steer_delivered`** + **`steer_adapters`** — Collapse the 4 old scope columns (`repo`/`wave`/`project`/`task`) into `(work_id OR session_id)`, keep `(source, revision)` uniqueness, keep 15 s claim-then-deliver receipts, keep per-agent-generation `steer_adapters` auth.
17. **`held_terminals`**, **`machines`** (+ rentals/pools), **`request_receipts`** (`creation_receipts` + `command_answers`), **`store_revisions`** (domain-scoped so CI/activity churn doesn't wake planning subscribers).
18. **`history.db` → `turns`** — Deduplicated by `(session_id, provider_thread, provider_turn)` carrying input, output, cache read/write, reasoning tokens, `cost_usd`, `skill`, `work_id` at capture time, and `payload_path` on disk.

### Honest Migration Path (Only 3 Stages That Deliver Visible Value)
- **Stage 0 (now on `LOO-1199`):** Add `(repository_id, lower(short_name)) WHERE short_name IS NOT NULL` index + trace name/link/settings queries in `query_plans.rs`. Land PR #2101.
- **Stage 1 (`0af6af`):** Unify server RPCs (`work.*`, keeping `session.steer` / `work.steer` / `work.publish` / `work.land` / `work.complete` distinct) + Desktop Vision D fractal Work tree.
- **Stage 2 (`ee98b5` + `LOO-1261`):** Delete `.lf/wave/` files & `legacy_wave_imports`, drop dual-writes to `waves`/`projects`, and run staged `leaving` contraction on the ~45 already-leaving tables rather than rewriting working `pr_landings`, `steer_delivered`, or `process_rows_on_owners`.

---

## Part 3: Concrete Evaluation Rubric (18 Real-World Scenarios)

Any new Work/Session/Connector architecture MUST pass all 18 scenarios drawn directly from marketing promises, docs, `manabot`, usage/remapping sessions, and prior design calls.

### A. Usage Accounting & Skill→Agent Efficiency (from `Fable usage`, `Codex usage drain`, `LOO-1105`, `~/.lf/config.yaml`)
1. **"Where did my Fable usage go this morning?" (`lf session usage --since 6h --by work,skill,model`)**
   - *Requirement:* Group every recorded turn by **Work subtree**, **Skill**, **Provider/Model**, and **Token class** (input, output, cache read/write, reasoning, `cost_usd`), preserving missing usage as `None` (never `0.0`) and never double-counting repeated streaming callbacks.
2. **"Why did `qa` run on Fable when I thought it was Opus?" (`lf config explain skills.qa --work <sel>`)**
   - *Requirement:* Explain the exact winning layer across global (`~/.lf/config.yaml`), repo (`.lf/config.yaml`), local override (`.lf/config.local.yaml`), and `work_settings` ancestry — AND reject/flag syntax bugs like tab indentation (`qa:\t`) clearly instead of silently falling back to an expensive model.
3. **Remap 45 skills across 5 models & 3 harnesses with per-skill fallback chains**
   - *Requirement:* Support Jack's real `~/.lf/config.yaml` routing (`concept-review: [claude:fable, agy:gemini-4-neon-high]`, `implement: codex:gpt-6.2-sol`, `compress: codex:gpt-6.2-astra`, `commit-message: claude:haiku`, `ml-review: [codex:gpt-6.2-astra, agy:gemini-4-neon-high]`) + quota exhaustion fallback without killing a running Graph or rewriting already-captured Sessions.
4. **Cold-start prompt bloat audit (`LOO-1105`: 53K–61K tokens across 5,796 sessions / 272 `ci-fix` runs)**
   - *Requirement:* Every turn retains immutable `manifest.json` + `context.json` byte sizes and `skill`/`work_id`/`ci_incident` attribution so an operator can spot oversized cold-start prompts or runaway `ci-fix` loops in one query.

### B. Real `manabot` Production Workload (775 Works, 244 open, 6 areas, 7 custom Graphs, 27 custom Skills)
5. **Custom Graph per named Work area, inherited by all descendants**
   - *Requirement:* `academy` → `graph: academy`, `coverage` → `graph: coverage` (with `xor: card-perf` branching into `engine-optimization`), `ml-research` → `graph: ml-research`, `self-play` → `graph: experiment` — all without `.lf/wave/<name>/config.yaml` files on disk.
6. **Non-PR research/experiment Work (`experiment.yaml`, `research`)**
   - *Requirement:* Work runs `experiment-design → experiment-run → experiment-report → interactive: experiment-review` and completes cleanly with **zero PR**, zero forced branch landing, and durable scratch/report artifacts.
7. **Area collateral & roadmaps (`coverage/targets.tsv`, `coverage/research/`, `GOAL.md`)**
   - *Requirement:* Named Work carries rich Markdown `description` (replacing `GOAL.md`), durable `work_memory` notes inherited down to children (including notes handed up from retired sub-areas), and clean pointers/links (`work_links(domain='docs')`) to repo files or Notion docs.
8. **Resume an unowned worktree and switch harnesses mid-stream (`LOO-1101`)**
   - *Requirement:* Starting an ad-hoc `agy` session inside `manabot.academy-test-drive` (no Work yet), then running `lf resume -a claude:fable` works seamlessly — continuing the conversation on the new model without failing *"no work in this worktree"*, and optionally binding to a Work later via write-once `lf session bind`.

### C. Marketing & Multi-Person Team Promises (`website/home.html`, `docs/work.md`, `docs/surfaces.md`)
9. **"Conduct an orchestra that conducts itself, together with your team"**
   - *Requirement:* One owner, one checkout, one active PR per Work; teammate Ana comments on Linear/Asana (`ETU-14`), and Theo's running worker on his laptop reads Ana's direction before its next Graph step — without sharing Theo's private conversation history.
10. **Human-in-the-loop Graph stops (`explore`, `ship-review`) + off-main-thread runs**
    - *Requirement:* `lf work run` executes plan → build → review-and-publish in background worker processes (never filling the interactive conversation's context), stops at `ship-review`, surfaces a compiled review page, and resumes to `deliver` only on approval or explicit `auto`.
11. **Zero-interruption `lf install`, window close, and device handoff (terminal ↔ Desktop ↔ iPhone)**
    - *Requirement:* Upgrading `lf` swaps `lf server run` while `lf holder run` keeps live agents streaming (2 MiB ring replay, zero resent input); closing a terminal or switching from Mac to phone preserves screen, scroll, and session identity.
12. **Rented compute & explicit Machine routing (`--machine mini`, Modal/RunPod pools)**
    - *Requirement:* Route a Work or batch to a rented or owned Machine by stable `MachineId` across SSH route changes; hard deadlines enforced on-host/provider TTL; unreachable Machine reports unavailable rather than silently starting a duplicate Graph locally.

### D. Core Work Model & Connector Invariants (from `LOO-1199` / `LOO-1187` / `LOO-1250` design sessions)
13. **Arbitrary-depth nesting without forced 1:1 Linear/Asana Projects**
    - *Requirement:* Create `platform/sync/cursor-fix` 3+ levels deep with a Linear Project linked only on `platform`; creating a child Linear Issue under `platform/sync` inherits `platform`'s Project, and inbound Linear deltas preserve `platform/sync` nesting instead of flattening it back under `platform`.
14. **Offline two-Machine Hub sync & convergence without losing edits**
    - *Requirement:* Laptop and `mini-heart` both edit disjoint fields (title on laptop, rank on `mini`), both create `flow/auth` offline, and a `plan.apply` reply is lost mid-flight. On reconnect: disjoint edits merge, duplicate named Work adopts the Hub's ID cleanly (moving children/links/memory/pins), and lost-reply retries never duplicate or drop newer edits.
15. **Direct Session steer vs Work steer vs reparenting & crash safety**
    - *Requirement:* Direct steer to an unbound Session (`work_id IS NULL`) delivers once; direct steer to Session A of a Work never hits Session B; reparenting a Work delivers unread ancestor steers even with lower sequence numbers; crashing between claim and stdout redelivers after 15 s without dropping human direction.
16. **Safe PR landing & tracker delivery gating**
    - *Requirement:* Never transfer green CI verdicts across head SHAs; two racing landing supervisors fence on `generation` so the stale one cannot merge/repair; moving a linked issue to another Linear Project fails closed before automated push/publish/merge; human dequeue stops landing.
17. **Subtree lifecycle: `retire` vs `abandon` vs `complete` vs `delete`**
    - *Requirement:* `retire` lifts open children to parent and frees the `short_name` while keeping old IDs/memories readable; `abandon` leaves children attached and immediately stops unviewed sessions; `complete` works with or without a PR and keeps unviewed session alive ~15 min (`SystemTime`); planning mutations never kill a live Graph or delete a checkout.
18. **Cross-repository Work tension (open design test)**
    - *Requirement:* Decide explicitly whether an area spanning `loopflow` + `etude` + `manabot` (e.g., running an Etude experiment on Manabot while fixing a Loopflow bug) is modeled as linked Works across repo roots OR a workspace/portfolio node above repositories — and verify how addressing (`WorkSelector`) and tracker links behave in that case.
