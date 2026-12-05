# Loopflow Redesign Guiding Line

Captured from Jack Heart's ontology review (`product-ontology.html`), Astra + Fable critiques, `manabot` & usage audits, and the last month of DB perf work (`db-principles.md`).

## Settled Direction

1. **Vocabulary:**
   - **`Work`** is the core planning primitive; informal **"Area"** and **"Task"** labels are fine in prose and Desktop UI (`2b`).
   - **Go back to `Flow`** everywhere user-facing (`lf flow`, `.lf/flows/`, YAML, docs, Desktop) instead of `Graph` (`4a`).
   - **Promote `Workspace`** as a first-class core primitive: **1 Workspace = 1 Repo + 1 Worktree + 1 Branch + ≤1 Active PR**.
2. **Cross-repository `Work` (`1b` + `1 agent = 1 workspace = 1 repo`):**
   - `Work` is pure intent/context (brief, Memory, Settings, Links, Steers) and can span or coordinate across repositories (a Work tree can live above repositories or default to a repo via settings).
   - A `Work` owns **0..N `Workspaces`** (0 for pure areas or PR-less experiments; 1 for the normal single-repo case; N across multiple repos for cross-repo efforts), and a `Workspace` can also exist unowned (`work_id IS NULL`, e.g., `lf ws create` / `manabot.academy-test-drive`).
   - Every active agent/session still operates strictly in **1 `Workspace` = 1 worktree = 1 repo**.
3. **Code vs Skill vs External `gh`/`git` Boundary on `Workspace`:**
   - **Rust code** owns mechanical state machines with crash/concurrency invariants: `place` (warm `.ready` worktree + cleanup locks), `sync` (stacking onto parent PR or `main` + merge lock), `publish`/`submit` (push + ensure sole PR + mark ready), and `land` (generation-fenced CI watch + `ci-fix` trigger + auto-merge + fail-closed on dequeue/tracker move).
   - **Thin Skills** own judgmental prose/composition (`commit-message`, `pr-message`, `review-and-publish`, `release-notes`) — keep logic out of skills and in Rust code.
   - **Externalized to `git` / `gh`** — drop thin CLI wrappers (`gh pr view`, `gh pr checks`, `git diff`, etc.).
4. **Product Moat & Pain Points:**
   - **Table stakes to fix/harden first:** persistent multi-view attach (CLI / Desktop / phone), worktree setup/cleanup, and Git/stack/PR mechanics.
   - **Non-negotiable moat UXes:** recursive `Work` tree + inheritance/rollups, composable `Flows` (`loop:`, `xor:`, `interactive:`, PR-less workflows), per-Skill model routing + fallback + usage accounting, async `Steer` + idle wake, autonomous `land` + CI repair, interactive review pages, multi-Machine fabric + Hub sync + rentals, mid-thread harness switching & late bind.
   - **Implementation flexibility:** Keep the workflows/UXes magical and invisible; implementations of review pages and telemetry stay modular/replaceable rather than rigid one-size-fits-all monoliths.
5. **DB Architectural Invariants (from `db-principles.md`):**
   - Act-now (`loopflow.db`) vs read-later (`history.db` + payload files); owner-row liveness (no `processes` table); bounded live-subset partial indexes checked with real `sqlite_stat1`; zero idle polling & zero empty writes; domain-partitioned `store_revisions` + narrow hot side tables; replicate identity/intent only (keep observations & execution local); typed columns for anything that fences/orders/authorizes side effects; exact steer delivery & idempotency receipts (no scalar cursors); no premature closure table; expand → wait → contract.

## Open Choice to Lock Next

- **Core actor noun (`Session` vs `Agent`):**
  - **Option A (`Session`):** Keep `Work` + `Workspace` + `Session` + `Skill` + `Flow` + `Steer` + `Machine` (7 nouns). `-a` / `agent` continues naming `harness:model` (`claude:fable`).
  - **Option B (`Agent`):** Name the active actor **`Agent`** (`Session` + active `Skill`/`Flow` working in 1 `Workspace` on 1 `Machine`), and rename `-a`/`agent` to **`Model`** (`--model claude:fable`). Reads naturally (*"a Work coordinates Workspaces and Agents; 1 Agent = 1 Workspace = 1 Repo"*), at the cost of renaming `agent` → `model` in config/CLI.
