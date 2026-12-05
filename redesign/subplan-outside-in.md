# Subplan O — Outside-In: UX, CLI, Desktop, Install & Docs (Tier 2)

**Scope:** `rust/loopflow/src/lf/` (54k lines), `swift/Loopflow*` (52.7k lines), `docs/`, `website/`, config & install UX.
**Goal:** Let you daily-drive the new ontology and UX **immediately** (backing onto thin adapters over current storage where needed), fix the 3 table-stakes pain points, and settle surface ergonomics before the Middle layer locks in.

---

## Phase O.1 — Free & Immediate UX Wins (Zero DB/RPC Blockers)
*Can run in parallel with Phase I.1 immediately.*

1. **Vocabulary & Positioning Pass (`docs/`, `website/`, skills):**
   - Lead top-down with the **managed experience** (*agent orchestrator with a native GUI that also works seamlessly with `herdr`, `rex`, and Ghostty — and lets you zoom all the way down into bare `lf` / custom Flows whenever you want*).
   - Align glossary & docs on: `Work` (with informal Area/Task roles), `Workspace`, `Run`, `Flow` (or `Graph` — lock `4a` here before CLI/Desktop freeze!), `Session` (explicitly interactive or headless), `Steer`, `Agent` (`harness:model`), `Machine`.
   - Update agent instructions & docs to actively encourage agents to author ephemeral task-specific Flows/Skills in `.lf/scratch/` when useful.
2. **2-Authority Config & Interactive Skill→Agent Matrix:**
   - Strict YAML parse on `.lf/config.yaml` (team defaults only, read-only to `lf`; fails loudly on tabs/unknown keys).
   - Move personal settings (Global → Repo → Area → Task) into Hub-synced `work_settings` (with one-time cutover import of `~/.lf/config.yaml`), keeping `manabot` skills scoped on `manabot` instead of mixing into Global.
   - Build interactive Skill→Agent matrix (`lf config` TUI + Desktop Settings) showing each Skill alongside its effective `Agent` and recent token/spend share from `history.db`, plus agent-friendly `lf config show/set/explain`.
3. **Bare `lf` Outside Git & Install/Onboarding Polish:**
   - Ensure bare `lf` / `lf <skill>` works cleanly outside a Git repo with minimal infrastructure (no server needed, hidden from Desktop/mobile) and injects basic Loopflow instructions so an agent can `git init` / create a repo and step straight into managed Work.
   - Audit first-run setup (1-path-per-repo registration, `~/.lf/workspaces/<repo>/<slug>` warm `.ready` pool, `herdr`/`rex`/Ghostty hooks, Desktop + CLI handshake).

---

## Phase O.2 — CLI Redesign (Backed Initially by Existing Ops/RPCs)
*Goal: replace the 4,728-line `waves.rs` + overlapping Task/Wave/PR commands with 4 clean nouns so you feel the new CLI immediately.*

1. **`lf work`** — primary planning tree CLI (`create`, `ls`, `show`, `mv`, `retire`, `memory`, `set`, `link`, `steer`, `spend`).
   - Keep `lf task` / `lf wave` only as thin temporary aliases until the minor-version cutover (or drop right at cutover).
2. **`lf ws` (Workspace)** — clean 4-verb Git/worktree/PR surface (`place`, `sync`, `publish`, `land`, plus `ls`, `rm`, `cd`/path).
   - Drop thin one-off `gh` wrappers; keep prose generation (`commit-message`, `pr-message`, `release-notes`) in thin Skills and mechanical state transitions in Rust.
   - Support unowned Workspaces (`lf ws create`) and cross-repo Workspaces (`lf ws create --work <w> --repo <r>`).
3. **`lf flow` / `lf run`** — inspect/start/pause/resume/answer human stops on a `Run` (`lf run ls`, `lf run status`, `lf run answer`).
4. **`lf session`** — unified interactive + headless `Session` commands (`open`, `ls`, `attach`, `steer`, `switch` model/harness, `bind` to Work/Workspace) alongside zero-ceremony bare `lf` and `lf <skill>`.

---

## Phase O.3 — Desktop Vision D (`0af6af`) & Multi-View Polish
*Runs in parallel against current DTOs first, then snaps onto the 4-noun RPCs in Subplan M.*

1. **Fractal `Work` Tree UI:** one recursive sidebar/detail hierarchy replacing separate Wave, Project, and Task screens, with informal Area vs Task visual treatment derived from shape (children / Workspace / Run).
2. **Cross-Repo Views:** unified "Active / Waiting on You / Running" views across repos while every `Workspace` and `Session` stays cleanly anchored to 1 repo.
3. **First-Class `Workspace` & `Run` Strips:** clear display of active worktree, branch/stack, PR/CI status, active `Run` step, and waiting human stops — separate from `Session` panes.
4. **Move `desktop_dashboards` to Desktop-local storage** (UserDefaults / local JSON), removing UI layout state from `loopflow.db`.

---

## Phase O.4 — Hardening the 3 Table-Stakes Pain Points
Directly target the three areas flagged as still hurting today:
1. **`multi-view` attach:** seamless attach/detach/resize of the same live `Session` across Desktop, Ghostty, `herdr`, `rex`, and phone without stale dimensions, input loss, or ghost viewers.
2. **`worktrees`:** instant creation via warm `.ready` pool, deterministic naming/cleanup on `Workspace` retirement, zero leaked/orphaned directories.
3. **`git-pr`:** rock-solid `place` / `sync` / `publish` / `land` state machine (stacked branches, rebase/merge conflicts, CI repair loop, atomic generation-fenced landing).

---

## Open Call to Lock Before Phase O.2 Starts
- **`Flow` vs `Graph` (`4a`):** Lock whether the new minor version ships as **`Flow`** (`.lf/flows/`, `lf flow`, renaming Loopflow's `flow` area) or keeps **`Graph`** (with `Run` as execution noun). Locking this now avoids doing a second rename pass later.
