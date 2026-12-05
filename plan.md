# LOO-1199: Collapse Repository, Wave, Project, and Task into One `Work` Tree

Stacked on `LOO-1197` (parent PR `pr_fd5b76f3…`, synced at `f89319533b`).

## Execution rule (until `ship-review`)

**Never return `blocked` in `realign` between now and `ship-review`.** All architectural directions are settled below. If a review surfaces a remaining edge case or detail during Passes 2–5, pick the simplest option that obeys the Concept Collapse table (preferring deletion over adding a column, flag, or mode), note the trade-off under `## Deferred findings` so a person sees it at `ship-review`, and keep advancing Passes 2–5 until `ship-review`.

## Concept Collapse (the one invariant)

Before adding any table, column, flag, or command, check this table. A "fix" that re-introduces a deleted concept (`is_wave`, `lf wave create`, `ProjectId`, `WorkRef`) is wrong; collapse into existing fields instead.

| Before (4 concepts, 3 CLI nouns, 2 stores) | After (1 concept, 1 CLI noun, 1 store) | What disappears |
|---|---|---|
| `Repository` (`repository_plans`, `WorkRef::Repository`) | Root `Work` row (`id = repo_<hex>`, `parent_id IS NULL`) | Special-case root scope in ancestry, memory, settings, spend |
| `Wave` (`waves`, `.lf/wave/` in Git, `lf wave create`) | **Deleted as a type.** A named Work (`short_name IS NOT NULL`) is a synced area across Machines; `work_pins` is personal sidebar UI state on this Machine only | `waves` table, `is_wave` column, `--wave` flag, `lf wave create`, Git writes to `.lf/wave/` |
| `Project` (`projects`, 1:1 per Wave, `ProjectId`) | **Deleted as a Loopflow concept.** "Project" means only a linked Linear/Asana Project row in `work_links` | `projects` table, `ProjectId`, `WorkRef::Project`, forced 1:1 Project per nested area |
| `Task` (`tasks`, `lf task`) | **Deleted as a type.** Any `Work` can lazily acquire a checkout/Graph/PR on `lf work run` while keeping its ID, children, settings, memory, and links | `tasks` table, Wave-vs-Task conversion, "named Work cannot sit under a Task" ceiling |
| `lf wave …` / `lf task …` / `--wave` / `--task` | **`lf work …` + `--work <selector>` everywhere** (builtin skills `s1`–`s5`, `capture-tasks`, `init`, `split-wave`, `repo-session` migrate to `lf work`; thin hidden compat aliases only where external scripts still call `lf task` / `lf wave`) | Parallel command families; `lf wave create` removed from public surface |
| Telemetry `--wave` vs `--task` (`usage`, `history`, `activity`) | **`--work <selector>` over one downward subtree CTE** (repo root when omitted) | Separate Wave/Task telemetry filters and queries |
| Team-wide vs personal Work settings (`--shared` on Work) | **Personal across your own Machines via Hub v2 (`work_settings`).** Sharing with other people happens only through trackers (team Loopflow is TBD) | Team-vs-personal split on `work_settings` |

## Outcome

One arbitrary-depth, store-native `Work` tree per repository:

- **One `Work` record at every depth** with four core fields:
  - `id`: globally unique, immutable UUID (existing `repo_<hex>`, Wave UUID and `task_<hex>` IDs remain valid `WorkId`s; newly created Work mints canonical bare UUIDs).
  - `short_name`: optional, mutable flat segment (`growth`, `sync`, `release`, `hub-and-work`) holding **only** what a person typed — never auto-copied from `external_identifier` (display falls back `short_name` → tracker identifier → hex prefix). Sibling-unique (`UNIQUE(parent_id, lower(short_name))`), addressed like a filesystem: both path addresses (`platform/sync`, `runtime/release`) and bare/relative names (`sync`, `release`, erroring with matching paths on cross-branch collisions) resolve through one `WorkSelector`. **A non-null `short_name` is also what distinguishes named areas (`flow`, `runtime`, `release`, `billing`) from unnamed standalone deliverables across all your Machines** — zero extra `is_wave` column.
  - `title`: ~1 sentence describing the outcome this Work achieves.
  - `description`: optional Markdown brief/charter (replaces both `tasks.issue_description` and `.lf/wave/<path>/GOAL.md`, writable via `--description` or `--description -` stdin, synced with Linear Project/Issue description when linked).
- **Personal sidebar pins stay local (`work_pins`):** `lf work pin|unpin` keeps a Work in this Machine's sidebar only — off Hub v2, never read by tracker, ending, or operating-skill rules. Existing non-retired `waves` backfill into `work_pins` on upgrade.
- **Store-native settings (`work_settings`, synced across your own Machines via Hub v2):**
  - `lf config set <key> <value>` at repo root **or** with `--work <selector>` writes `work_settings` on that Work (repo root row when omitted) and syncs across all your Machines. Machine-only overrides require an explicit local flag (`.lf/config.local.yaml`); explicit repo-root `--shared` keeps editing checked-in `.lf/config.yaml`.
  - Any parent Work — including a parent deliverable with a PR — can set defaults inherited down the tree through one CTE.
  - Existing `.lf/wave/<path>/{GOAL.md,config.yaml}` import once into `works.description` + `work_settings` (mapping `id:` → `works.id` and `linear: initiative:` → an `initiative` `work_links` row). Stop writing `.lf/wave/`, keep the read-only fallback tagged `task_ee98b54cfeb64fe1bff4d6812a9bc41a` (`ee98b5`), and **leave existing `.lf/wave/` files on `main`** until `ee98b5` deletes the files and fallback together after release.
- **Generalized `work_links` (`domain = tracker | docs | chat`):**
  - Wires `domain = 'tracker'` (Linear + Asana nearest-linked-ancestor projection, anti-flattening delta sync) with one active link per `(work_id, domain, provider, external_kind)` so a Work can carry both a Linear Project and an Initiative.
  - Carries `domain` + `config_json` in SQLite and Hub v2 `WorkLink` so Notion docs/folders (`LOO-1250`, `LOO-1093`) and Discord/Slack channels plug in later with zero schema migration or Hub v3 bump.
- **Telemetry & spend on `--work`:**
  - `lf session usage`, `lf session history`, and `lf activity` take `--work <selector>` over the downward subtree CTE (repo root when omitted; `--wave`/`--task` accepted as hidden aliases).
  - `lf work status <w>` rolls up recorded spend from `history.turns.cost_usd` (`Option<f64>`: `None` when nothing recorded, never `0.0`).
- **Hub Protocol v2:** exchanges `Work` (`short_name`, `title`, `description`, `settings`, `ended_at`, `end_reason`, `superseded_by_id`, etc.), `WorkLink`, `WorkMemory`, and `Comment`.
- **Desktop green; Desktop Vision D UX deferred:** `LOO-1199` updates wire DTOs and Swift models (`WorkId`, `shortName`, `pinned`, `WorkLink`) so Desktop builds and passes `DTOFixtureTests` + `ServerProtocolTests`. Desktop Vision D sidebar/detail redesign is tracked in `task_0af6af1348854b69aeda662f55a7b789` (`0af6af`, sibling under `LOO-1190`).

**Demo:**
```bash
lf work create --name platform
lf --work platform config set agent codex             # writes work_settings (syncs across your Machines via Hub v2)
lf memory add --work platform "Sync transport stays independent of SSH"
lf work create "Sync stability" --parent platform --name sync
git status --short                                    # empty — main untouched
lf --work sync config explain agent --json            # agent=codex (source: platform) — bare short_name works
lf --work platform/sync config explain agent --json   # path address resolves to the same Work
lf memory list --work platform/sync --json            # sync -> platform -> repository
PARENT=$(lf work create "Unify Work tree" --parent platform/sync --json | jq -r '.task.id')
lf --work "$PARENT" config set graph code
CHILD=$(lf work create "Nearest linked ancestor" --parent "$PARENT" --json | jq -r '.task.id')
lf --work "$CHILD" config explain graph --json        # graph=code (source: $PARENT)
lf work update "$PARENT" --name work-tree          # name syncs; UUID/children/links unchanged
lf work status work-tree --json                       # UUID, children, subtree spend, inherited Linear Project
lf work links work-tree --json                        # nearest linked ancestor Project
lf session usage --work platform                      # rolls up usage across platform, sync, work-tree, and child
```

## Done when

Arbitrary-depth store-native Work trees inherit memory, settings, telemetry rollups, and tracker projection through one CTE with zero new writes to `.lf/wave/`, expose `lf work` + `--work` everywhere (with builtin skills migrated off `lf wave`), support both bare and path-qualified `short_name` addressing, project cleanly onto Linear and Asana via `work_links`, and sync over Hub v2 as `Work`, `WorkLink`, `WorkMemory`, and `Comment`.

Repo bars: staged migration checks (`check_migrations.py`), populated upgrade fixture **and** smoke migration against a temporary copy of `~/.lf/loopflow.db`, `query_plans` at 10k rows, `store_revisions` triggers (`planning_update_triggers_compare_every_column`), `leaving_guard` with zero `LOO-1199` `STILL_READ` entries remaining, `schema_page.py --check`, `check_architecture.py`, DTO fixtures (Rust + Swift), `cargo fmt`, and `lf security-review`.

## Locked Decisions

All architectural forks are settled — do not reopen:

1. **One parent, parent Task wins:** Nine live Tasks (4 open: `LOO-787`, `LOO-1031`, `LOO-1132`, `MTG-538`) have a parent Task in a different Wave. On backfill and delta ingestion, `parent_id` = parent Task (`parentId` outranks `projectId`). `--wave` beside `--parent` is removed.
2. **Repository is the root Work:** One root `works` row per `repository_plans` (`id = repo_<hex>`, `parent_id = NULL`). `WorkRef` collapses to `WorkId`.
3. **`WorkId` spelling:** Keep existing row IDs (`repo_<hex>`, Wave UUID, `task_<hex>`) valid as `WorkId`s; mint newly created Work as canonical bare UUIDs.
4. **Filesystem-like `short_name` (and named-area signal):** `short_name` stores only the flat segment a person typed (never paths, never auto-copied from `external_identifier`; display falls back to tracker identifier, then hex prefix). Sibling-unique: `UNIQUE(parent_id, lower(short_name)) WHERE short_name IS NOT NULL AND ended_at IS NULL`. Both path (`platform/sync`, `runtime/release`) and bare/relative (`sync`, `release`) addresses resolve via `WorkSelector`. `short_name IS NOT NULL` is the synced named-area signal read by `lf work list --named` and operating skills (`s1`–`s5`, `capture-tasks`, `init`) — no separate `is_wave` column.
5. **`work_pins` is strictly Machine-local sidebar state:** Off Hub v2; never read by tracker, ending, or cross-Machine operating rules. Non-retired `waves` seed `work_pins` on upgrade.
6. **Single ended-state column set & operation-driven child handling:** Store `ended_at`, `end_reason`, `superseded_by_id` once on `works` (replacing `retired_*` and `abandoned_*` pairs). `lf work retire` lifts open children up to `ended.parent_id`; `lf work abandon` keeps children under the ended Work. `lf work complete` refuses with open children (`--children rehome | abandon`, today's Task behavior). **Challenged by the 2026-12-04 concept review (question 1, for `ship-review`):** it proposes two verbs, `complete` and `abandon`, both refusing with open children and asking `--children rehome | abandon`, no `retire`; `lf wave remove` becomes a hidden alias for `abandon --children rehome`. Store data supports it (all 6 retired Waves are also abandoned; 4 open Tasks sit under an ended parent). The verbs land in Pass 4, so the fence stays until a person picks; Pass 2 stores only what both designs share (one `ended_at`, `end_reason` as typed text, the word in `status`, `superseded_by_id`), so either choice ships on the same Hub v2 record.
7. **Tracker Project creation is explicit:** `lf work link <w> linear:project` or `lf work create --project` links a Linear/Asana Project. Plain `lf work create` and nested Work stay unlinked by default and project through their nearest linked ancestor.
8. **`lf work` everywhere:** Teach `lf work` first in CLI help, docs, and builtin skills (`s1`–`s5`, `capture-tasks`, `init`, `split-wave`, `repo-session`). Drop `lf wave create` from the public CLI; keep thin hidden compat aliases only where scripts still invoke `lf task` / `lf wave`, routing to the exact same handlers through one `WorkSelector`.
9. **Personal settings across your Machines (no team-wide split):** `lf config set` (with `--work <w>` or at repo root) writes `work_settings` and syncs across your Machines via Hub v2. Machine-only overrides use an explicit local flag (`.lf/config.local.yaml`); checked-in `.lf/config.yaml` uses repo-root `--shared`.
10. **`.lf/wave/` stays on `main` until `ee98b5`:** Import `.lf/wave/<path>/{GOAL.md,config.yaml}` once into SQLite, stop writing `.lf/wave/`, keep read-only fallback tagged `task_ee98b54cfeb64fe1bff4d6812a9bc41a` (`ee98b5`), and leave existing `.lf/wave/` files on `main` until `ee98b5` removes files and fallback together after release.
11. **One status vocabulary:** `backlog | planned | unstarted | started | paused | completed | canceled` for every Work (mapping old Wave `ready/done/abandoned`).
12. **Budgets:** Subtree spend rollup only in `LOO-1199` (`None` when nothing recorded, never `0.0`). `work_budgets` caps arrive with `LOO-1194`.
13. **`Comment` stays a fourth Hub v2 record:** Ownership claims and steers keep riding `task_comments`.
14. **Scaling seam for `LOO-1250` / `LOO-997` / `LOO-1093`:** `works.id` (immutable UUID) + `work_links(domain, provider, external_kind, config_json)` + `nearest_linked_ancestors(work_id, domain, provider)` ship now; Notion docs adapter, Git side-ref doc store (`refs/lf/work/<uuid>`), and Discord adapter stay out of `LOO-1199`.

## Model

**Tables** (expand migration `rust/loopflow-storage/src/migrations/unify_work_tree.sql`). **Physical shape (chosen in headless realign, pass 5; for `ship-review`): extend `tasks` in place, rename later.** The Work row *is* the `tasks` row; this release adds columns and rows only. The Work record will expose `title`, `parent_id`, and `ended_at` in protocol 2. SQL retains `tasks`, `issue_title`, `parent_task_id`, and `abandoned_at` until the contract Task renames them 30 days after merge. The column list below is the end state after that contract; this release maps onto existing columns where one exists.


- **`works`** — `id` (PK, immutable UUID / existing `repo_`/`task_`), `repo_id`, `parent_id` (`REFERENCES works(id)`, NULL only for repo root), `short_name` (nullable flat segment; never stores paths or copied `external_identifier`), `title` (1-sentence outcome), `description` (optional Markdown brief/goal; writable via `--description` or `--description -`), `rank`, `branch` (the saved branch name the Work ships on, synced on the Hub v2 `Work` record where `TaskBranch` rides today; backfilled from `tasks.planning_branch_name`; `task_checkouts.branch` stays what is checked out on this Machine — live store: 783 saved branches with no checkout, 842 of 1,273 checkouts on a different branch), `status` (the word: `completed | canceled` when over), `ended_at` (the time, for either ending; no separate `completed_at`), `end_reason`, `superseded_by_id`, `deleted_at`, `promoted_at`, `assignee`, `due_date`, `pull_request`, `planning_revision`, `created_at`, `updated_at`, `synced_at` (observation stamp). Indexes: `(repo_id)`, `(parent_id)`, partial unique `(parent_id, lower(short_name)) WHERE short_name IS NOT NULL AND ended_at IS NULL`, index `(repo_id, lower(short_name)) WHERE short_name IS NOT NULL AND ended_at IS NULL`.
- **`work_pins`** *(Machine-local, not synced over Hub v2)* — `work_id TEXT PRIMARY KEY REFERENCES works(id)`, `pinned_at INTEGER NOT NULL`. Backfilled from non-retired `waves` rows on upgrade.
- **`work_settings`** — `work_id REFERENCES works(id)`, `key`, `value_json`, `updated_at`, `PRIMARY KEY (work_id, key)`. Synced via Hub v2 across your own Machines; inherited root → leaf along `works.parent_id`.
- **`work_links`** — `id`, `repo_id`, `work_id REFERENCES works(id)`, `domain` (`tracker | docs | chat`), `provider` (`linear | asana | notion | git | discord | slack`), `external_kind` (`initiative | project | portfolio | issue | task | page | folder | channel | thread`), `external_id`, `external_identifier`, `external_url`, `external_scope_id`, `config_json`, `synced_at`, `unlinked_at` (tombstone), `created_at`, `updated_at`. Validated in Rust (no SQL `CHECK`). Partial uniques: `(work_id, domain, provider, external_kind) WHERE unlinked_at IS NULL AND domain = 'tracker'` (so a Work can hold both a Linear Project and an Initiative) and `(repo_id, domain, provider, external_id) WHERE unlinked_at IS NULL`.
- **`task_checkouts`** holds the Machine-local checkout and its `workspace_slug`. Retarget its FK and the other active execution FKs to `works(id)`. `planning_branch_name` goes to `works.branch`.
- **`task_completion_requests`** (already on the branch, `157b547d4e`) holds the Machine-local pending request and latest error by Task ID. Both the Graph `end` path and `lf task complete` can queue a request without a checkout. Retarget its FK to `works(id)` at cutover. Hub v2 carries neither checkout nor pending completion state.
- **Note owner is `work_memories.owner_id`** (no new `work_id` column): every live note's `owner_id` already names its Work row (211 Waves, 24 Tasks; NULL = repository root). New code reads `owner_id`, stops reading `owner_kind`, and keeps writing a kind the old `CHECK` accepts until the contract drops it. Hub v2 `WorkMemory`'s required owner is the same value. **`tracker_actions.work_id`** replaces `(wave_id, project_id, task_id)`.

**Backfill rules (settled by earlier review & live-store findings):**
- Backfill Waves by joining `projects.wave_id` (not `waves.current_project_id` — Dec 4 snapshot had 50 Project rows lacking a matching `waves.current_project_id`, including 13 tracker links and 141 Task associations).
- Extra Projects on one Wave (concept review 2026-12-04, finding 1): the held Project (`held_wave_project_in`) merges its fields and tracker link into the Wave's Work; Tasks of **every** Project on that Wave become children of that Work. No node is created for an unheld Project: its own tracker link is not carried (its `projects` row stays until the table drops) and its `proj_…` ID stops resolving, like merged ones. The board holds exactly the Tasks it held. Live store: 72 Projects on 72 Waves, zero extras.
- Ended state: a Task's `abandoned_at`/`abandon_reason` and a Wave's `retired_at`/`retirement_reason` (else `work_terminal_at`) become `ended_at`/`end_reason`; a completed Task's tracker completion time becomes `ended_at`; the word stays in `status` (what `task_state_sql` reads today).
- Repository roots (concept review 2026-12-04 #2, question 1 (a), headless choice for `ship-review`): **one root per `repository_plans` row (repository ID), not per checkout path**, as Locked Decision 2 reads. `works.repo_id` = the ID the row was filed under; a Task's parent is its parent Task, else its Wave, else its own ID's root. A rebind flips which root is selected; the old root and its Tasks stay reachable with `--repo-id`, so every list shows what it showed (the `68de5b3ff0` test keeps passing). Delete the rehearsal's "alternate locators hang under the selected root" rule and its cross-ID tracker-link repair. A Task whose Wave or parent sits under another ID goes under its own root (live store: none). Passed over: folding old IDs in so earlier Tasks reappear after a rebind (question 1 (b)/(c)); that is a behavior change the docs promise against and, if wanted, its own Task.
- Translate `plan_changes` and `plan_unsent` owners to `works` / `work_links` without republishing the plan. Refuse v1 peers with the existing mismatch error. A frozen v1 `plan_outgoing.page` is dropped at upgrade and current values go out under a new sequence (see Upgrade cutover).
- **Case-only twin names (fence kept, for `ship-review`):** the released index allowed open siblings `Platform` and `platform`; `lower()` uniqueness would refuse that store's migration. The backfill merges such twins with the same supersede operation as Hub arrival (below): the oldest survives, the others end with `superseded_by_id` and their open children, notes, settings and links move. Live store holds no case-only collision. Passed over (concept review 2026-12-04 finding 3, recommended there): an exact `(parent_id, short_name)` index with case-folded lookup in `WorkSelector`; it reverses the settled "case-insensitive" rule, so it waits for a person.
- **Root row** takes the repository's name as `title` and a real `created_at` (the rehearsal writes `Repository` / 0).
- **Description precedence** (one Work can inherit three texts): `.lf/wave/<path>/GOAL.md` wins where it exists; the linked Linear Project description fills `description` only where there is no goal file; the Linear short summary becomes `title`; a Wave with neither keeps its name as `title`. The first sync after upgrade must not push a goal file's charter into Linear or overwrite it from Linear.

Already-leaving Project columns (`krs`, `metric_targets`, `iteration`, `planning_initiatives`, `planning_provider_revision` → `LOO-995`/`LOO-877`) are not carried. `pm_projects.initiative_ids` stays an observation.

**Leaving `LOO-1199`:** `waves`, `projects`, `tasks`, replaced columns above, and unused legacy delivery tables (`project_changes`, `task_changes`, `task_state_deliveries`, `task_comment_deliveries`, `tracker_wave_sync` once verified unused). No drops or renames in this PR. No copying between tables. The contract removes the transition logic from the insert and standing-update triggers that fill a released writer’s missing parent, as well as the update trigger that carries `tasks.completion_request` into `task_completion_requests`. The repository-plan insert trigger creates a root for every new repository identity. The trigger requiring a `task_` ID on `tasks` is replaced to admit root and Wave IDs.

**One lineage walk** (`loopflow-storage::work::ancestry`):
- Upward CTE (`lineage`: root → leaf, preserving ended-node memory handoff).
- Downward CTE (`subtree` via `idx_works_parent`) — serves Task/Work lists, Sessions, spend rollup, and telemetry (`usage`, `history`, `activity`).
- `nearest_linked_ancestors(work_id, domain, provider)` returning nearest linked ancestor per `external_kind`.
- Cycles and cross-repo parents refused at write time (`planning_write.rs`).

**One supersede operation** (replaces `adopt_hub_waves`, concept review finding 4): when an arriving open Work has the parent and case-folded name of a different open Work here, the one here ends with `superseded_by_id` = the arrival, and its open children, notes, settings and links move to it; a tracker link both hold collapses to the arrival's; running Graphs keep their Task ID. The Project half of today's function disappears with the Project merge. Callers: Hub arrival, the upgrade's case-only twin merge, the `.lf/wave/` import (a directory with no `id:` matches the Work already at that path instead of minting one), and later the ending verbs that rehome children. Port `an_interrupted_first_read_keeps_tasks_notes_and_a_running_graph_under_the_hubs_wave` as it is.

**`WorkSelector` (`loopflow-model::id`):** resolves in deterministic order:
1. Exact `WorkId` (UUID)
2. Path containing `/` (e.g. `platform/sync`, `runtime/release`): walks `parent_id` segments from repo root (or relative to current scope)
3. Bare `short_name` (`sync`, `release`): relative to current scope first, then repo-wide if unique (else errors listing matching path addresses)
4. `work_links.external_identifier` (`LOO-1148`) → `work_links.external_id` → unambiguous hex prefix

## One derived role: area (concept review 2026-12-04, finding 1)

Supersedes the earlier "area / on the board / root" predicates. "On the board" asked two questions; only one must agree across Machines.

```
area  = short_name IS NOT NULL      (synced; the only cross-Machine role)
root  = parent_id IS NULL           (`lf work run` on it errors with a reason)
```

- **What Linear/Asana gets** reads only the name: an unnamed non-root Work becomes an issue; a named one gets no issue made for it and its children land in the nearest linked Project. A link a Work already holds stays whatever it is later named (a stored row, not a derived answer).
- **What I see** stays `TaskSection::of` over every non-root Work, as today: Backlog shows unnamed Work; Working shows what is running or claimed here or elsewhere, named or not. No start fact, no write point, no backfill for one.
- **Which Session skill opens** is local: a Work with a checkout here opens as a Task conversation (`task-session`), otherwise a named one opens as its area (`wave-session`). An area run to a PR therefore shows in Working without a rule of its own.
- Rehearsal check already matches: after upgrade the board holds the 2,111 unnamed non-root rows it held.

Known display difference: a named Work started with no claim shows in Working here and not on the peer. No path does that today (74 open checked-out Tasks, all with an ownership entry). Passed over: a synced `started_at` with a write point and backfill.

**The name selects no local reader (concept review 2026-12-04, question 1 (a), headless choice for `ship-review`).** List, status, show and update read every Work the same way; the name decides only the address and what a tracker gets at creation. Passed over: (b) areas without a checkout hidden from the plain list; (c) as built, plus a way to un-name.

**Vocabulary (headless choice, for `ship-review`; changed from (a) on review question 4):** Work everywhere in help, docs and agent text; "named" is an adjective, not a kind. Skill names (`wave-operate`, `task-session`, …) stay as role names. Passed over: (a) "A Wave is a Work you named; a Task is one you have not" (once the readers merge it names a difference that no longer exists); (b) "area" replacing Wave with a skill-rename Task.

## Upgrade cutover (chosen in headless realign, for `ship-review`)

Reverses the earlier plan to carry the frozen v1 page through v2 receipt reconciliation. At upgrade, drop `plan_outgoing.page` and send current values under a new sequence. This is exact when the hub never received the page (the ordinary offline case). It loses data only when the hub applied the page, the reply was lost, the hub then edited a field that page carried, and both Machines upgraded before the next exchange retried — then that one field reverts to the laptop's last value. None of the six carriers in the live store holds a frozen page. Passed over: a one-shot v1→v2 page translator tested forever. Release note: let the plan finish syncing (`lf repo tracker` shows nothing unsent), then upgrade both Machines. Keep `the_hub_keeps_disjoint_edits_and_acknowledges_only_the_value_sent` (`37fc2a0955`), ported to v2: a lost reply with edits on both sides is ordinary use.

### Shared-store transition (concept review 2026-12-04 #3, question 1 (a); headless choice for `ship-review`)

Replaces the build-beside rehearsal and the rename-now proposal. Pass 4 ran the checkout's v1 `lf` against the rehearsed cutover (`work_tree_cutover.sql`) on a private copy: it opened the store, listed Tasks, saved a memory note with `work_id` NULL (exit 0, zero FK violations), and `lf task create` failed on the narrowed plan-owner `CHECK`. `pending_migrations` admits a newer ledger and nothing excludes old writers, so any design that moves rows strands older writers' commits. `lf doctor` showed 24 `lf` processes on two older builds.

The review ran the in-place shape on a private live copy: one root per repository ID, Waves under their parent Wave or root, Tasks under parent Task, else Wave, else root — 2,265 rows (77 roots, 72 Waves, 2,116 Tasks), all reachable, depth 4, zero FK violations, 0.5 s, all 235 notes' `owner_id` resolving. The runtime migration now passes the staging checker. On the private upgrade, installed `lf task create --wave platform` and `lf memory add --wave platform` both succeeded, and the branch CLI read both under `platform`. The installed writer inserts first, then writes its optional Task parent, so the existing standing-update trigger restores the tree parent on that second write. The released list hydration also needs a non-null checkout slug on newly synthesized rows; the transition stores an empty slug there.

Accepted counterexamples: an older `lf task list` sees 149 extra rows (roots, Waves) as Tasks until its Desktop/CLI updates; an older `lf` editing a Wave writes `waves`, which nothing reads (fresh commands run the installed `lf`; speculative). Passed over: rename now (every older process fails its next Task write; exception to the staging rule); a `tasks` view with write triggers (SQLite views refuse upserts); requiring agents stopped before install (a gate, and install cannot see both Machines).

## Review targets

Concept review 2026-12-04 #4 (at `a12a94e755`, branch build in a private home, empty repository, no tracker; Desktop read as code) checked the Pass 4b(ii) targets: 1 met (naming `c867c6` kept it Active with worktree, branch and Graph; `--name none` restored it), 2 mostly (one list, flags filter; `--tree` now only adds the ended-parent heading; revision 16 changed the JSON row on purpose), 3 met, 4 met, 5 mostly (`lf task run` hints and help text remain), 6 deferred with its counterexample. Its main finding: one row in the store, two records on the way out.

What the next `concept-review` must verify (Pass 5c):

1. **One Work record in `--json`.** `lf work create --json`, `lf work status --json`, `lf work list --json` and `--subscribe --json` carry the same Work under `task` with the same field names and meanings: `title`, `status` (planning word, always), `ended_at` (one type), `parent_id`, `short_name`. Execution facts sit beside it (`lifecycle`, `runtime`, `pr`, `next`), never under `task.state`. The list row embeds that record and adds only list facts (`rank`, `links`, `area_id`). Swift mirrors and DTO fixtures move with it; `task.create` and the saved recovery receipt keep their released shape. *(Headless choice, question 2 (a): key stays `task` until `LOO-1261` renames the table. Passed over: `.work` now — a larger Swift change and still a pre-rename spelling; a third `WorkRecord` — adds a shape.)*
2. **Naming leaves Desktop placement alone.** Name a Task under `platform/sync` after filing (`lf work update <id> --name loose`): the served projection still groups it and its children where they were. Read in code or a headless Swift test; `lf wave list` and `lf work list --named` list the same areas. *(Headless choice, question 3 (a). Passed over: minting a `waves` row on naming — switched the Session foreign key.)*
3. **Every printed label resolves.** After `lf work abandon scratch-a`, `lf work reopen scratch-a` reopens it: a bare name resolves to open Work first, then to an ended Work when no open one has it (ambiguity errors name the candidates).
4. **`lf wave` is a thin alias.** Every remaining `lf wave` subcommand routes to the `lf work` handler and prints what that handler prints (`lf wave list` = `lf work list --named`; status word from Locked Decision 11, no `ready`); its own readers and help text are deleted. *(Headless choice keeping Locked Decision 8 and the settled "shared handlers for lf task/lf wave" memory, question 4 (b). The review recommends (a), delete the family — LD8 allows it since no script calls it; for `ship-review`.)*
5. **The words teach `lf work`.** `lf --help` names `--work`; `lf work checkout` help reads cleanly; arguments read `[WORK]`, `--stack-on <PARENT>`; status, checkout and list `actions.reason` say `lf work run`; `lf work status` outside a Work says no Work; `next_move.owner` and `config explain` scope say `work`; status omits `Tracker state` with no tracker and does not repeat the title as brief; one creation receipt shape (label first, `parent:` line). `skills/loopflow/SKILL.md` teaches `lf work` (13 `lf task` uses today).
6. **No `--tree` flag.** `lf work list` always prints the ended-parent heading over open children of an ended Work; the flag is gone.

## Deferred findings` so a person sees it at `ship-review`, and keep advancing Passes 2–5 until `ship-review`.

## Concept Collapse (the one invariant)

Before adding any table, column, flag, or command, check this table. A "fix" that re-introduces a deleted concept (`is_wave`, `lf wave create`, `ProjectId`, `WorkRef`) is wrong; collapse into existing fields instead.

| Before (4 concepts, 3 CLI nouns, 2 stores) | After (1 concept, 1 CLI noun, 1 store) | What disappears |
|---|---|---|
| `Repository` (`repository_plans`, `WorkRef::Repository`) | Root `Work` row (`id = repo_<hex>`, `parent_id IS NULL`) | Special-case root scope in ancestry, memory, settings, spend |
| `Wave` (`waves`, `.lf/wave/` in Git, `lf wave create`) | **Deleted as a type.** A named Work (`short_name IS NOT NULL`) is a synced area across Machines; `work_pins` is personal sidebar UI state on this Machine only | `waves` table, `is_wave` column, `--wave` flag, `lf wave create`, Git writes to `.lf/wave/` |
| `Project` (`projects`, 1:1 per Wave, `ProjectId`) | **Deleted as a Loopflow concept.** "Project" means only a linked Linear/Asana Project row in `work_links` | `projects` table, `ProjectId`, `WorkRef::Project`, forced 1:1 Project per nested area |
| `Task` (`tasks`, `lf task`) | **Deleted as a type.** Any `Work` can lazily acquire a checkout/Graph/PR on `lf work run` while keeping its ID, children, settings, memory, and links | `tasks` table, Wave-vs-Task conversion, "named Work cannot sit under a Task" ceiling |
| `lf wave …` / `lf task …` / `--wave` / `--task` | **`lf work …` + `--work <selector>` everywhere** (builtin skills `s1`–`s5`, `capture-tasks`, `init`, `split-wave`, `repo-session` migrate to `lf work`; thin hidden compat aliases only where external scripts still call `lf task` / `lf wave`) | Parallel command families; `lf wave create` removed from public surface |
| Telemetry `--wave` vs `--task` (`usage`, `history`, `activity`) | **`--work <selector>` over one downward subtree CTE** (repo root when omitted) | Separate Wave/Task telemetry filters and queries |
| Team-wide vs personal Work settings (`--shared` on Work) | **Personal across your own Machines via Hub v2 (`work_settings`).** Sharing with other people happens only through trackers (team Loopflow is TBD) | Team-vs-personal split on `work_settings` |

## Outcome

One arbitrary-depth, store-native `Work` tree per repository:

- **One `Work` record at every depth** with four core fields:
  - `id`: globally unique, immutable UUID (existing `repo_<hex>`, Wave UUID and `task_<hex>` IDs remain valid `WorkId`s; newly created Work mints canonical bare UUIDs).
  - `short_name`: optional, mutable flat segment (`growth`, `sync`, `release`, `hub-and-work`) holding **only** what a person typed — never auto-copied from `external_identifier` (display falls back `short_name` → tracker identifier → hex prefix). Sibling-unique (`UNIQUE(parent_id, lower(short_name))`), addressed like a filesystem: both path addresses (`platform/sync`, `runtime/release`) and bare/relative names (`sync`, `release`, erroring with matching paths on cross-branch collisions) resolve through one `WorkSelector`. **A non-null `short_name` is also what distinguishes named areas (`flow`, `runtime`, `release`, `billing`) from unnamed standalone deliverables across all your Machines** — zero extra `is_wave` column.
  - `title`: ~1 sentence describing the outcome this Work achieves.
  - `description`: optional Markdown brief/charter (replaces both `tasks.issue_description` and `.lf/wave/<path>/GOAL.md`, writable via `--description` or `--description -` stdin, synced with Linear Project/Issue description when linked).
- **Personal sidebar pins stay local (`work_pins`):** `lf work pin|unpin` keeps a Work in this Machine's sidebar only — off Hub v2, never read by tracker, ending, or operating-skill rules. Existing non-retired `waves` backfill into `work_pins` on upgrade.
- **Store-native settings (`work_settings`, synced across your own Machines via Hub v2):**
  - `lf config set <key> <value>` at repo root **or** with `--work <selector>` writes `work_settings` on that Work (repo root row when omitted) and syncs across all your Machines. Machine-only overrides require an explicit local flag (`.lf/config.local.yaml`); explicit repo-root `--shared` keeps editing checked-in `.lf/config.yaml`.
  - Any parent Work — including a parent deliverable with a PR — can set defaults inherited down the tree through one CTE.
  - Existing `.lf/wave/<path>/{GOAL.md,config.yaml}` import once into `works.description` + `work_settings` (mapping `id:` → `works.id` and `linear: initiative:` → an `initiative` `work_links` row). Stop writing `.lf/wave/`, keep the read-only fallback tagged `task_ee98b54cfeb64fe1bff4d6812a9bc41a` (`ee98b5`), and **leave existing `.lf/wave/` files on `main`** until `ee98b5` deletes the files and fallback together after release.
- **Generalized `work_links` (`domain = tracker | docs | chat`):**
  - Wires `domain = 'tracker'` (Linear + Asana nearest-linked-ancestor projection, anti-flattening delta sync) with one active link per `(work_id, domain, provider, external_kind)` so a Work can carry both a Linear Project and an Initiative.
  - Carries `domain` + `config_json` in SQLite and Hub v2 `WorkLink` so Notion docs/folders (`LOO-1250`, `LOO-1093`) and Discord/Slack channels plug in later with zero schema migration or Hub v3 bump.
- **Telemetry & spend on `--work`:**
  - `lf session usage`, `lf session history`, and `lf activity` take `--work <selector>` over the downward subtree CTE (repo root when omitted; `--wave`/`--task` accepted as hidden aliases).
  - `lf work status <w>` rolls up recorded spend from `history.turns.cost_usd` (`Option<f64>`: `None` when nothing recorded, never `0.0`).
- **Hub Protocol v2:** exchanges `Work` (`short_name`, `title`, `description`, `settings`, `ended_at`, `end_reason`, `superseded_by_id`, etc.), `WorkLink`, `WorkMemory`, and `Comment`.
- **Desktop green; Desktop Vision D UX deferred:** `LOO-1199` updates wire DTOs and Swift models (`WorkId`, `shortName`, `pinned`, `WorkLink`) so Desktop builds and passes `DTOFixtureTests` + `ServerProtocolTests`. Desktop Vision D sidebar/detail redesign is tracked in `task_0af6af1348854b69aeda662f55a7b789` (`0af6af`, sibling under `LOO-1190`).

**Demo:**
```bash
lf work create --name platform
lf --work platform config set agent codex             # writes work_settings (syncs across your Machines via Hub v2)
lf memory add --work platform "Sync transport stays independent of SSH"
lf work create "Sync stability" --parent platform --name sync
git status --short                                    # empty — main untouched
lf --work sync config explain agent --json            # agent=codex (source: platform) — bare short_name works
lf --work platform/sync config explain agent --json   # path address resolves to the same Work
lf memory list --work platform/sync --json            # sync -> platform -> repository
PARENT=$(lf work create "Unify Work tree" --parent platform/sync --json | jq -r '.task.id')
lf --work "$PARENT" config set graph code
CHILD=$(lf work create "Nearest linked ancestor" --parent "$PARENT" --json | jq -r '.task.id')
lf --work "$CHILD" config explain graph --json        # graph=code (source: $PARENT)
lf work update "$PARENT" --name work-tree          # name syncs; UUID/children/links unchanged
lf work status work-tree --json                       # UUID, children, subtree spend, inherited Linear Project
lf work links work-tree --json                        # nearest linked ancestor Project
lf session usage --work platform                      # rolls up usage across platform, sync, work-tree, and child
```

## Done when

Arbitrary-depth store-native Work trees inherit memory, settings, telemetry rollups, and tracker projection through one CTE with zero new writes to `.lf/wave/`, expose `lf work` + `--work` everywhere (with builtin skills migrated off `lf wave`), support both bare and path-qualified `short_name` addressing, project cleanly onto Linear and Asana via `work_links`, and sync over Hub v2 as `Work`, `WorkLink`, `WorkMemory`, and `Comment`.

Repo bars: staged migration checks (`check_migrations.py`), populated upgrade fixture **and** smoke migration against a temporary copy of `~/.lf/loopflow.db`, `query_plans` at 10k rows, `store_revisions` triggers (`planning_update_triggers_compare_every_column`), `leaving_guard` with zero `LOO-1199` `STILL_READ` entries remaining, `schema_page.py --check`, `check_architecture.py`, DTO fixtures (Rust + Swift), `cargo fmt`, and `lf security-review`.

## Locked Decisions

All architectural forks are settled — do not reopen:

1. **One parent, parent Task wins:** Nine live Tasks (4 open: `LOO-787`, `LOO-1031`, `LOO-1132`, `MTG-538`) have a parent Task in a different Wave. On backfill and delta ingestion, `parent_id` = parent Task (`parentId` outranks `projectId`). `--wave` beside `--parent` is removed.
2. **Repository is the root Work:** One root `works` row per `repository_plans` (`id = repo_<hex>`, `parent_id = NULL`). `WorkRef` collapses to `WorkId`.
3. **`WorkId` spelling:** Keep existing row IDs (`repo_<hex>`, Wave UUID, `task_<hex>`) valid as `WorkId`s; mint newly created Work as canonical bare UUIDs.
4. **Filesystem-like `short_name` (and named-area signal):** `short_name` stores only the flat segment a person typed (never paths, never auto-copied from `external_identifier`; display falls back to tracker identifier, then hex prefix). Sibling-unique: `UNIQUE(parent_id, lower(short_name)) WHERE short_name IS NOT NULL AND ended_at IS NULL`. Both path (`platform/sync`, `runtime/release`) and bare/relative (`sync`, `release`) addresses resolve via `WorkSelector`. `short_name IS NOT NULL` is the synced named-area signal read by `lf work list --named` and operating skills (`s1`–`s5`, `capture-tasks`, `init`) — no separate `is_wave` column.
5. **`work_pins` is strictly Machine-local sidebar state:** Off Hub v2; never read by tracker, ending, or cross-Machine operating rules. Non-retired `waves` seed `work_pins` on upgrade.
6. **Single ended-state column set & operation-driven child handling:** Store `ended_at`, `end_reason`, `superseded_by_id` once on `works` (replacing `retired_*` and `abandoned_*` pairs). `lf work retire` lifts open children up to `ended.parent_id`; `lf work abandon` keeps children under the ended Work. `lf work complete` refuses with open children (`--children rehome | abandon`, today's Task behavior). **Challenged by the 2026-12-04 concept review (question 1, for `ship-review`):** it proposes two verbs, `complete` and `abandon`, both refusing with open children and asking `--children rehome | abandon`, no `retire`; `lf wave remove` becomes a hidden alias for `abandon --children rehome`. Store data supports it (all 6 retired Waves are also abandoned; 4 open Tasks sit under an ended parent). The verbs land in Pass 4, so the fence stays until a person picks; Pass 2 stores only what both designs share (one `ended_at`, `end_reason` as typed text, the word in `status`, `superseded_by_id`), so either choice ships on the same Hub v2 record.
7. **Tracker Project creation is explicit:** `lf work link <w> linear:project` or `lf work create --project` links a Linear/Asana Project. Plain `lf work create` and nested Work stay unlinked by default and project through their nearest linked ancestor.
8. **`lf work` everywhere:** Teach `lf work` first in CLI help, docs, and builtin skills (`s1`–`s5`, `capture-tasks`, `init`, `split-wave`, `repo-session`). Drop `lf wave create` from the public CLI; keep thin hidden compat aliases only where scripts still invoke `lf task` / `lf wave`, routing to the exact same handlers through one `WorkSelector`.
9. **Personal settings across your Machines (no team-wide split):** `lf config set` (with `--work <w>` or at repo root) writes `work_settings` and syncs across your Machines via Hub v2. Machine-only overrides use an explicit local flag (`.lf/config.local.yaml`); checked-in `.lf/config.yaml` uses repo-root `--shared`.
10. **`.lf/wave/` stays on `main` until `ee98b5`:** Import `.lf/wave/<path>/{GOAL.md,config.yaml}` once into SQLite, stop writing `.lf/wave/`, keep read-only fallback tagged `task_ee98b54cfeb64fe1bff4d6812a9bc41a` (`ee98b5`), and leave existing `.lf/wave/` files on `main` until `ee98b5` removes files and fallback together after release.
11. **One status vocabulary:** `backlog | planned | unstarted | started | paused | completed | canceled` for every Work (mapping old Wave `ready/done/abandoned`).
12. **Budgets:** Subtree spend rollup only in `LOO-1199` (`None` when nothing recorded, never `0.0`). `work_budgets` caps arrive with `LOO-1194`.
13. **`Comment` stays a fourth Hub v2 record:** Ownership claims and steers keep riding `task_comments`.
14. **Scaling seam for `LOO-1250` / `LOO-997` / `LOO-1093`:** `works.id` (immutable UUID) + `work_links(domain, provider, external_kind, config_json)` + `nearest_linked_ancestors(work_id, domain, provider)` ship now; Notion docs adapter, Git side-ref doc store (`refs/lf/work/<uuid>`), and Discord adapter stay out of `LOO-1199`.

## Model

**Tables** (expand migration `rust/loopflow-storage/src/migrations/unify_work_tree.sql`). **Physical shape (chosen in headless realign, pass 5; for `ship-review`): extend `tasks` in place, rename later.** The Work row *is* the `tasks` row; this release adds columns and rows only. The Work record will expose `title`, `parent_id`, and `ended_at` in protocol 2. SQL retains `tasks`, `issue_title`, `parent_task_id`, and `abandoned_at` until the contract Task renames them 30 days after merge. The column list below is the end state after that contract; this release maps onto existing columns where one exists.


- **`works`** — `id` (PK, immutable UUID / existing `repo_`/`task_`), `repo_id`, `parent_id` (`REFERENCES works(id)`, NULL only for repo root), `short_name` (nullable flat segment; never stores paths or copied `external_identifier`), `title` (1-sentence outcome), `description` (optional Markdown brief/goal; writable via `--description` or `--description -`), `rank`, `branch` (the saved branch name the Work ships on, synced on the Hub v2 `Work` record where `TaskBranch` rides today; backfilled from `tasks.planning_branch_name`; `task_checkouts.branch` stays what is checked out on this Machine — live store: 783 saved branches with no checkout, 842 of 1,273 checkouts on a different branch), `status` (the word: `completed | canceled` when over), `ended_at` (the time, for either ending; no separate `completed_at`), `end_reason`, `superseded_by_id`, `deleted_at`, `promoted_at`, `assignee`, `due_date`, `pull_request`, `planning_revision`, `created_at`, `updated_at`, `synced_at` (observation stamp). Indexes: `(repo_id)`, `(parent_id)`, partial unique `(parent_id, lower(short_name)) WHERE short_name IS NOT NULL AND ended_at IS NULL`, index `(repo_id, lower(short_name)) WHERE short_name IS NOT NULL AND ended_at IS NULL`.
- **`work_pins`** *(Machine-local, not synced over Hub v2)* — `work_id TEXT PRIMARY KEY REFERENCES works(id)`, `pinned_at INTEGER NOT NULL`. Backfilled from non-retired `waves` rows on upgrade.
- **`work_settings`** — `work_id REFERENCES works(id)`, `key`, `value_json`, `updated_at`, `PRIMARY KEY (work_id, key)`. Synced via Hub v2 across your own Machines; inherited root → leaf along `works.parent_id`.
- **`work_links`** — `id`, `repo_id`, `work_id REFERENCES works(id)`, `domain` (`tracker | docs | chat`), `provider` (`linear | asana | notion | git | discord | slack`), `external_kind` (`initiative | project | portfolio | issue | task | page | folder | channel | thread`), `external_id`, `external_identifier`, `external_url`, `external_scope_id`, `config_json`, `synced_at`, `unlinked_at` (tombstone), `created_at`, `updated_at`. Validated in Rust (no SQL `CHECK`). Partial uniques: `(work_id, domain, provider, external_kind) WHERE unlinked_at IS NULL AND domain = 'tracker'` (so a Work can hold both a Linear Project and an Initiative) and `(repo_id, domain, provider, external_id) WHERE unlinked_at IS NULL`.
- **`task_checkouts`** holds the Machine-local checkout and its `workspace_slug`. Retarget its FK and the other active execution FKs to `works(id)`. `planning_branch_name` goes to `works.branch`.
- **`task_completion_requests`** (already on the branch, `157b547d4e`) holds the Machine-local pending request and latest error by Task ID. Both the Graph `end` path and `lf task complete` can queue a request without a checkout. Retarget its FK to `works(id)` at cutover. Hub v2 carries neither checkout nor pending completion state.
- **Note owner is `work_memories.owner_id`** (no new `work_id` column): every live note's `owner_id` already names its Work row (211 Waves, 24 Tasks; NULL = repository root). New code reads `owner_id`, stops reading `owner_kind`, and keeps writing a kind the old `CHECK` accepts until the contract drops it. Hub v2 `WorkMemory`'s required owner is the same value. **`tracker_actions.work_id`** replaces `(wave_id, project_id, task_id)`.

**Backfill rules (settled by earlier review & live-store findings):**
- Backfill Waves by joining `projects.wave_id` (not `waves.current_project_id` — Dec 4 snapshot had 50 Project rows lacking a matching `waves.current_project_id`, including 13 tracker links and 141 Task associations).
- Extra Projects on one Wave (concept review 2026-12-04, finding 1): the held Project (`held_wave_project_in`) merges its fields and tracker link into the Wave's Work; Tasks of **every** Project on that Wave become children of that Work. No node is created for an unheld Project: its own tracker link is not carried (its `projects` row stays until the table drops) and its `proj_…` ID stops resolving, like merged ones. The board holds exactly the Tasks it held. Live store: 72 Projects on 72 Waves, zero extras.
- Ended state: a Task's `abandoned_at`/`abandon_reason` and a Wave's `retired_at`/`retirement_reason` (else `work_terminal_at`) become `ended_at`/`end_reason`; a completed Task's tracker completion time becomes `ended_at`; the word stays in `status` (what `task_state_sql` reads today).
- Repository roots (concept review 2026-12-04 #2, question 1 (a), headless choice for `ship-review`): **one root per `repository_plans` row (repository ID), not per checkout path**, as Locked Decision 2 reads. `works.repo_id` = the ID the row was filed under; a Task's parent is its parent Task, else its Wave, else its own ID's root. A rebind flips which root is selected; the old root and its Tasks stay reachable with `--repo-id`, so every list shows what it showed (the `68de5b3ff0` test keeps passing). Delete the rehearsal's "alternate locators hang under the selected root" rule and its cross-ID tracker-link repair. A Task whose Wave or parent sits under another ID goes under its own root (live store: none). Passed over: folding old IDs in so earlier Tasks reappear after a rebind (question 1 (b)/(c)); that is a behavior change the docs promise against and, if wanted, its own Task.
- Translate `plan_changes` and `plan_unsent` owners to `works` / `work_links` without republishing the plan. Refuse v1 peers with the existing mismatch error. A frozen v1 `plan_outgoing.page` is dropped at upgrade and current values go out under a new sequence (see Upgrade cutover).
- **Case-only twin names (fence kept, for `ship-review`):** the released index allowed open siblings `Platform` and `platform`; `lower()` uniqueness would refuse that store's migration. The backfill merges such twins with the same supersede operation as Hub arrival (below): the oldest survives, the others end with `superseded_by_id` and their open children, notes, settings and links move. Live store holds no case-only collision. Passed over (concept review 2026-12-04 finding 3, recommended there): an exact `(parent_id, short_name)` index with case-folded lookup in `WorkSelector`; it reverses the settled "case-insensitive" rule, so it waits for a person.
- **Root row** takes the repository's name as `title` and a real `created_at` (the rehearsal writes `Repository` / 0).
- **Description precedence** (one Work can inherit three texts): `.lf/wave/<path>/GOAL.md` wins where it exists; the linked Linear Project description fills `description` only where there is no goal file; the Linear short summary becomes `title`; a Wave with neither keeps its name as `title`. The first sync after upgrade must not push a goal file's charter into Linear or overwrite it from Linear.

Already-leaving Project columns (`krs`, `metric_targets`, `iteration`, `planning_initiatives`, `planning_provider_revision` → `LOO-995`/`LOO-877`) are not carried. `pm_projects.initiative_ids` stays an observation.

**Leaving `LOO-1199`:** `waves`, `projects`, `tasks`, replaced columns above, and unused legacy delivery tables (`project_changes`, `task_changes`, `task_state_deliveries`, `task_comment_deliveries`, `tracker_wave_sync` once verified unused). No drops or renames in this PR. No copying between tables. The contract removes the transition logic from the insert and standing-update triggers that fill a released writer’s missing parent, as well as the update trigger that carries `tasks.completion_request` into `task_completion_requests`. The repository-plan insert trigger creates a root for every new repository identity. The trigger requiring a `task_` ID on `tasks` is replaced to admit root and Wave IDs.

**One lineage walk** (`loopflow-storage::work::ancestry`):
- Upward CTE (`lineage`: root → leaf, preserving ended-node memory handoff).
- Downward CTE (`subtree` via `idx_works_parent`) — serves Task/Work lists, Sessions, spend rollup, and telemetry (`usage`, `history`, `activity`).
- `nearest_linked_ancestors(work_id, domain, provider)` returning nearest linked ancestor per `external_kind`.
- Cycles and cross-repo parents refused at write time (`planning_write.rs`).

**One supersede operation** (replaces `adopt_hub_waves`, concept review finding 4): when an arriving open Work has the parent and case-folded name of a different open Work here, the one here ends with `superseded_by_id` = the arrival, and its open children, notes, settings and links move to it; a tracker link both hold collapses to the arrival's; running Graphs keep their Task ID. The Project half of today's function disappears with the Project merge. Callers: Hub arrival, the upgrade's case-only twin merge, the `.lf/wave/` import (a directory with no `id:` matches the Work already at that path instead of minting one), and later the ending verbs that rehome children. Port `an_interrupted_first_read_keeps_tasks_notes_and_a_running_graph_under_the_hubs_wave` as it is.

**`WorkSelector` (`loopflow-model::id`):** resolves in deterministic order:
1. Exact `WorkId` (UUID)
2. Path containing `/` (e.g. `platform/sync`, `runtime/release`): walks `parent_id` segments from repo root (or relative to current scope)
3. Bare `short_name` (`sync`, `release`): relative to current scope first, then repo-wide if unique (else errors listing matching path addresses)
4. `work_links.external_identifier` (`LOO-1148`) → `work_links.external_id` → unambiguous hex prefix

## One derived role: area (concept review 2026-12-04, finding 1)

Supersedes the earlier "area / on the board / root" predicates. "On the board" asked two questions; only one must agree across Machines.

```
area  = short_name IS NOT NULL      (synced; the only cross-Machine role)
root  = parent_id IS NULL           (`lf work run` on it errors with a reason)
```

- **What Linear/Asana gets** reads only the name: an unnamed non-root Work becomes an issue; a named one gets no issue made for it and its children land in the nearest linked Project. A link a Work already holds stays whatever it is later named (a stored row, not a derived answer).
- **What I see** stays `TaskSection::of` over every non-root Work, as today: Backlog shows unnamed Work; Working shows what is running or claimed here or elsewhere, named or not. No start fact, no write point, no backfill for one.
- **Which Session skill opens** is local: a Work with a checkout here opens as a Task conversation (`task-session`), otherwise a named one opens as its area (`wave-session`). An area run to a PR therefore shows in Working without a rule of its own.
- Rehearsal check already matches: after upgrade the board holds the 2,111 unnamed non-root rows it held.

Known display difference: a named Work started with no claim shows in Working here and not on the peer. No path does that today (74 open checked-out Tasks, all with an ownership entry). Passed over: a synced `started_at` with a write point and backfill.

**The name selects no local reader (concept review 2026-12-04, question 1 (a), headless choice for `ship-review`).** List, status, show and update read every Work the same way; the name decides only the address and what a tracker gets at creation. Passed over: (b) areas without a checkout hidden from the plain list; (c) as built, plus a way to un-name.

**Vocabulary (headless choice, for `ship-review`; changed from (a) on review question 4):** Work everywhere in help, docs and agent text; "named" is an adjective, not a kind. Skill names (`wave-operate`, `task-session`, …) stay as role names. Passed over: (a) "A Wave is a Work you named; a Task is one you have not" (once the readers merge it names a difference that no longer exists); (b) "area" replacing Wave with a skill-rename Task.

## Upgrade cutover (chosen in headless realign, for `ship-review`)

Reverses the earlier plan to carry the frozen v1 page through v2 receipt reconciliation. At upgrade, drop `plan_outgoing.page` and send current values under a new sequence. This is exact when the hub never received the page (the ordinary offline case). It loses data only when the hub applied the page, the reply was lost, the hub then edited a field that page carried, and both Machines upgraded before the next exchange retried — then that one field reverts to the laptop's last value. None of the six carriers in the live store holds a frozen page. Passed over: a one-shot v1→v2 page translator tested forever. Release note: let the plan finish syncing (`lf repo tracker` shows nothing unsent), then upgrade both Machines. Keep `the_hub_keeps_disjoint_edits_and_acknowledges_only_the_value_sent` (`37fc2a0955`), ported to v2: a lost reply with edits on both sides is ordinary use.

### Shared-store transition (concept review 2026-12-04 #3, question 1 (a); headless choice for `ship-review`)

Replaces the build-beside rehearsal and the rename-now proposal. Pass 4 ran the checkout's v1 `lf` against the rehearsed cutover (`work_tree_cutover.sql`) on a private copy: it opened the store, listed Tasks, saved a memory note with `work_id` NULL (exit 0, zero FK violations), and `lf task create` failed on the narrowed plan-owner `CHECK`. `pending_migrations` admits a newer ledger and nothing excludes old writers, so any design that moves rows strands older writers' commits. `lf doctor` showed 24 `lf` processes on two older builds.

The review ran the in-place shape on a private live copy: one root per repository ID, Waves under their parent Wave or root, Tasks under parent Task, else Wave, else root — 2,265 rows (77 roots, 72 Waves, 2,116 Tasks), all reachable, depth 4, zero FK violations, 0.5 s, all 235 notes' `owner_id` resolving. The runtime migration now passes the staging checker. On the private upgrade, installed `lf task create --wave platform` and `lf memory add --wave platform` both succeeded, and the branch CLI read both under `platform`. The installed writer inserts first, then writes its optional Task parent, so the existing standing-update trigger restores the tree parent on that second write. The released list hydration also needs a non-null checkout slug on newly synthesized rows; the transition stores an empty slug there.

Accepted counterexamples: an older `lf task list` sees 149 extra rows (roots, Waves) as Tasks until its Desktop/CLI updates; an older `lf` editing a Wave writes `waves`, which nothing reads (fresh commands run the installed `lf`; speculative). Passed over: rename now (every older process fails its next Task write; exception to the staging rule); a `tasks` view with write triggers (SQLite views refuse upserts); requiring agents stopped before install (a gate, and install cannot see both Machines).

## Review targets

Concept review 2026-12-04 (at `03a5dcf5c5`, branch build in a private home, no tracker) checked the earlier Pass 2 targets: 1 mostly met (`tasks` not rebuilt; `plan_changes` is rebuilt to renumber the hub log, choice 13), 2 not re-run (triggers present), 3 partly (`WorkRef` still in 30 files, `wave_lineage`/`nearest_released_wave` still join `waves` — Pass 5 / `LOO-1261`), 4–6 met. Its main finding: storage collapsed but the commands did not. `short_name IS NOT NULL` chooses the reader in `lf work list`, `status`, `show` (`lf.rs:1036`) and `update`, so naming a running Task (the demo's own rename) drops it from the list and strips its status to three lines, irreversibly. That contradicts this plan's "What I see stays `TaskSection::of` over every non-root Work … named or not", so it is in the next pass.

What the next `concept-review` must verify (Pass 4b(ii)):

1. **A name changes the address and nothing else.** Replay the review transcript: create `"Unify Work tree"` under `platform/sync`, check it out, `lf work update <id> --name work-tree`. `lf work list` still shows it with state and owner (Active), `lf work status work-tree` shows worktree, branch, Graph and PR exactly as for its unnamed sibling, and `lf work update work-tree --name none` clears the name.
2. **One list.** `lf work list` is one query over the scope's subtree with one row shape; areas appear as parent rows (never as Backlog items to pick up); `--tree` indents; `--named`, `--pinned`, `--state`, `--closed`, `--work` only filter (none is ignored). The unnamed-row bytes of the Task list and `--subscribe --json` stay unchanged.
3. **One status/show reader.** Plan facts (label, title, parent path, brief, children, links) for every Work, execution facts when a checkout, Graph or PR exists. `--json` `parent` is the tree parent, including under an ended parent.
4. **Open children of an ended Work are drawn where they are.** After `lf work abandon scratch-a` with an open child, `lf work list --tree` does not place the child under an unrelated area. `retire` on an unnamed Work says what happened to its children.
5. **One label function** (path when named, else tracker identifier, else six-hex prefix) in every refusal and receipt; refusals teach `lf work …`, never `lf task …` or a 32-digit `lf-…` label. A case-twin create names the existing Work instead of printing `UNIQUE constraint failed`. A new area starts `unstarted` like any Work (Locked Decision 11), not `planned`/`ready`.
6. The 4b(ii) tracker items below either land or are recorded with the counterexample that held them.

## Deferred findings

- **Cross-repository Wave rename:** the pre-2c(i) branch CLI reported success moving `delivery/sync` from one private repository to another. The old Wave rows moved, but the Work rows stayed under the source repository ID and the destination list was empty. Keep repository location and Work placement together before publishing the unified command.
- **Shared-store transition (question 1, for `ship-review`):** extend `tasks` in place, contract renames in 30 days. See "Shared-store transition". Alternatives: rename now (one-time exception to the staging rule, older Graphs fail their next write); the rehearsed build-beside (older writers' commits silently unseen).
- **Pre-install completion requests:** chose the transition trigger. Alternative: accept and say in the release note that a Graph in flight leaves its Task open until `lf task complete`.
- **Creating an area (question 2, public spelling, headless choice for `ship-review`):** Pass 4 ships `lf work create --name platform` (title defaults to the name; help says "a named Work is an area"); the stored field stays `short_name`. `--pin` leaves `create` and the demo until Desktop reads pins; `lf work pin|unpin`, the table and its backfill stay. Passed over: `--short-name` (reads as a nickname for the flag that decides Linear and agent behavior); keeping `lf wave create` public (contradicts Concept Collapse).
- **Rebind carrying earlier Tasks (question 1 (c)):** if wanted, its own Task; not a migration side effect.
- **Case-only names (concept review question 3, for `ship-review`; challenges the settled "case-insensitive" rule).** Fence kept: `lower()` uniqueness, upgrade twins merged by the supersede operation. Review's recommendation: exact `(parent_id, short_name)` index so no released store can refuse the upgrade, case-folded lookup when unique, else the ambiguity error. Switching later is an index change plus one selector step.
- **Naming a Work that has an issue (question 2):** headless choice (a): the issue stays linked and syncs; only new named Work gets no issue.
- **State words (concept review #4 note, separate outcome):** one list row carries `lifecycle`, `runtime.status`, `execution.state`, `condition.state`, `section`, `working_group`, `selection_states`; the text row prints the group (`Active`) while `--state` filters on lifecycle (`idle`). Predates the branch. Pass 5c removes only `task.state`; picking the printed word and making `--state` take it is its own Task.
- **Ending verbs (concept review questions 1 and 2, for `ship-review`; asked again in review #4 as question 1, recommending (a)).** Fence kept (Locked Decision 6, retire lifts / abandon keeps — set in a person-settled memory). The second review repeats the two-verb proposal (`complete`/`abandon`, both ask `--children rehome | abandon`, no `retire`, `lf wave remove` = abandon + rehome) with a transcript: five endings, three child answers; 4 open Tasks already sit under an ended parent. Pass 4b(ii) only fixes how such children are drawn; the verb set waits for a person.
- **Migration checker edited with the migration:** `scripts/check_migrations.py` now treats `short_name IS NOT NULL AND (…)` as excluding older rows so the sibling-name index passes. Reasoning holds for this index; a person should see the rule changed here.
- **`plan_changes` rebuilt** to renumber the hub log (questions.md 13): the one exception to "no table rebuilt".
- **Unheld Project's Tasks in Linear** (speculative; no store holds the case): after the merge they sit under a Work linked to the held Project, so a later projection could move their issues there.
- **Ended names free at upgrade:** with `WHERE ended_at IS NULL` the 8 abandoned, never-removed Waves release their names. Harmless; bare names resolve to open Work first.
- `work_links.domain` is derivable from `external_kind`. Kept deliberately as the scaling seam (Locked Decision 14). The rehearsal uses the tracker Project link's `config_json.name` for its existing independent name and migrates the matching pending field. The v2 writer must exchange that value separately from Work title and link slug.
- **Legacy import:** receipts are local. A peer starting from old files can propose an unset setting again. On the tracker-carrying Machine, a Project refresh preserves an imported brief and import queues no tracker edit. A hub that receives the brief from a spoke before importing its own checkout can treat it as an authored edit and send it to the tracker.
- **Project actions and tracked membership delivery (ship-review).** Pass 4b(ii) repeated the Work-only `order` insert in a migrated private store. SQLite refused it with `CHECK((wave_id IS NOT NULL)+(project_id IS NOT NULL)+(task_id IS NOT NULL)=1)`. The released drain identifies the action by one of those columns. Its Task membership payload also names a released Project handle, so carrying a linked Work with no released Project row through that writer can encode a null destination. Introducing a Project on Work that carries an issue needs descendant-only membership delivery and must preserve the owner's existing issue placement. Defer that writer transition with the CHECK; keep sent destinations immutable. Explicit link changes and readback continue through Work links.
- **Filing ID rollout (ship-review).** New filings and tracker readback use a marked bare UUID. Upgraded Machines recover that ID even from a tracker-only observation. A released tracker reader could still independently import it under a `task_` prefix before upgrading. Revision 16 excludes older peers from the served read protocol. Exercise provider admission and upgrade the tracker-carrying Machines together before enabling new filings.
- **Desktop test finding.** The unchanged mounted creation presentation test fails in headless ViewInspector while locating its SwiftUI task modifier. It was excluded from the final focused run. DTOs, revision negotiation, creation recovery, backlog and Work navigation passed.
- Deleting `.lf/wave/` files on `main` (and removing Manabot's six Waves there) waits for `task_ee98b54cfeb64fe1bff4d6812a9bc41a` (`ee98b5`) after the release ships.
- **Scope-relative bare names** (surfaced for `ship-review`): resolving bare names relative to current scope first vs repo-wide unique-or-error. Kept per Locked Decision 4; surface at `ship-review`.
- Old `proj_…` IDs (held and unheld) no longer resolve through `WorkSelector` (no alias table).
- **Area with a PR**: settled by the single-role design — it shows in Working through `TaskSection` where it runs and, by its claim, on the peer. Passed over: making `run` on an area an operating pass over its children.
- "paused" has two meanings on one node: tracker `status: paused` vs `lf work pause` (execution hold). Print the tracker one as the tracker's; store the `ended_at` time and derive the words. Pass 4 output detail.
- Live store (2026-12-04): no Wave has a parent Wave; 70 Tasks are parents. Nested areas are unexercised; the demo's nested area is the new path.

## Passes

1. **Nested Wave lineage + parent-Task memory precedence** — *DONE (`eed309a2c3`, `2652f4bbe`, synced on `LOO-1197` at `f89319533b`).*
2a. **Extend `tasks` in place and switch Work readers** — *DONE (3ea14db0b6).* Runtime expand, released writers, named lookup, Work ancestry, Wave inventory and the supersede move. Checkout slug and pending completion stay Machine-local.
2b. **Read memory and scope tracker delivery by Work identity** — *DONE (3e948c4e41).* The upgraded Machine copy retained all 4,381 tracker actions with Work owners and zero foreign-key violations. Scoped memory and tracker delivery used indexed lookups at 10,000 added rows.
2c(i). **Write named placement and retirement through Work** — *DONE (40d4ca7492).* Hub v1 reads the Work row, replacement moves open children once, and the released Wave row still serves live foreign keys. Lost replies and interrupted first reads passed. The branch CLI created, renamed and retired nested Work in a private repository with zero foreign-key violations.
2c(ii-a). **Write held Project content and tracker links through Work** — *DONE (2f9343904b).* Tracker delivery reads the link, and the CLI keeps its URL after the observation is gone. Named Work keeps its address until it records an ending. Released Project rows still serve Hub v1.
2c(ii-b). **Ship Hub protocol 2** — *DONE (85390956e7).* Work, WorkLink, WorkMemory and comments exchange through v2. Pending edits and cursors survived a populated upgrade. Lost replies, relinks, interrupted first reads, and the served schema check passed. A private Machine copy migrated 11,225 plan records and eight cursors with zero foreign-key violations.
2c(iii). **Read tracker destinations and board order from Work** — *DONE (0f7478b7b6).* Twenty focused checks passed. Project rank and creation follow the nearest link, readback keeps inherited placement, and sent Project actions retain their original remote IDs. A 200-member order used indexes and took 0.47 ms median with 10,000 Work rows. The branch CLI found the two inherited members, excluded the separately linked area, and saved a reorder to the inherited Project in a private Machine with zero foreign-key violations.
3a. **Store and inherit Work settings** — *DONE (8e0f8b7172).* Twelve focused checks passed. A private linked checkout inherited root, area, and Machine-file overrides. A Task ran its saved Graph to end. Indexed lineage reads took 10 µs median at 10,000 Work rows.
3b. **Import legacy Wave files and retire their writers** — *DONE (1c0a5c8ce5, c6437d69b9).* Ten lifecycle and settings checks passed after Machine placement joined Work inheritance. A private checkout kept nested briefs, identity, initiative and root defaults through unset and rename with clean Git status and zero foreign-key violations. Both indexed lineage reads took about 15 µs median beside 10,000 rows. The fallback and local receipts leave with ee98b5.
3c. **Finish tracker delta placement** — *DONE (8841c21bd5).* Linear and Asana use Work links for placement and create Projects on request. Readback preserves inherited nesting and the imported brief on the tracker-carrying Machine. Focused tests passed. A private CLI checkout kept Git clean, and the indexed admission and placement queries took 1.42 ms for 200 arrivals and 8.84 ms with 200 additional children across 10,000 issues. Zero foreign-key violations.
4a. **Expose the Work tree through the CLI** — *DONE (10c0de87f7).* Named creation, nesting, briefs, pins and scoped memory use saved Work. The private CLI checked out a named node under the same UUID, left Git clean, and found zero foreign-key violations. Indexed reads returned 101 subtree rows beside 10,100 in 0.19 ms median.
4b(i). **Link tracker Projects and retire Work by Work ID** — *DONE (03a5dcf5c5).* Focused CLI and provider tests passed, including offline retry, direct Linear issue admission, existing Asana Project membership, and retirement and completion with child rehoming. The 10k-row fixture gave 5.4 µs median for external identity lookup and 3.9 µs for direct binding. The CLI acceptance left Git clean with zero foreign-key violations.
4b(ii). **Read and update named and unnamed Work together** — *DONE (3eefc8b6e9).* The private replay kept Active status and checkout through naming and clearing, drew an ended parent's open child correctly, and found zero foreign-key violations. Focused CLI, storage and wire checks passed. Project actions and membership delivery go to ship-review with the released outbox counterexample above.
4c(i). **Scope telemetry to Work** — *DONE (8561a7d73a).* Usage, history, and activity select the Work subtree. Status sums recorded costs from the answering Machine. Focused CLI and copied-rental checks passed. The private demo kept Git clean, returned $3.00 for platform, and found zero foreign-key violations. At 10,000 Work rows and turns, indexed spend took 0.42 ms median for 100 descendants. History candidate selection took 150 ms all time and 61 ms in the window fixture.
4c(ii). **Finish Work selection across commands and builtin skills** — *DONE (6a511ff8c0).* Open, steer, Session navigation, memory and transcript search select Work. Tree placement uses `update --parent`; `move` transfers Machines. The private nested demo, Session routing and steer ancestry, copied transcript search, documented commands, and prompt goldens passed.
5a. **Use one Work row in CLI receipts and status** — *DONE (2155a77f33).* The CLI reports the actual tree parent and publishes names and pins on the row. Swift reads CLI and served creation receipts. The nested demo, focused Rust checks, three headless Swift tests, and repository checks passed. Keep the saved recovery envelope until the Desktop identity cutover.
5b(i). **Carry Work IDs in memory and activity** — *DONE (ffba6b50b0).* CLI, served reads, Hub memory and Swift share the Work ID. The nested demo preserved note identity through rename and promotion. The private Machine copy kept 238 existing notes with no unresolved owners or foreign-key violations. Indexed reads beside 10,000 notes took about 61 µs median. Focused Rust checks, four headless Swift tests and repository checks passed.
5b(ii). **Carry Work IDs in Sessions and route named Work** — *DONE (eb90c574ed).* Named Work without a checkout keeps its primary across rename, and its Session has Work attribution without Task membership. The CLI replay covered capture, link replay and steers. The private upgrade preserved 34,759 Sessions and 60,283 events with zero foreign-key violations. The indexed primary lookup took 1.1 µs median beside 10,000 Sessions. Focused Rust and 28 headless Swift tests passed.
5b(iii). **Finish the Desktop planning projection and filing identity** — *DONE (6fda732124, a12a94e755).* Revision 16 serves direct Work placement, pins and links. Marked bare UUIDs survived a served retry and tracker-only replay into a second store. The nested demo, copied-store read, 67 focused Rust checks, 158 headless Swift tests and repository checks passed. See the filing rollout and Desktop test findings for ship-review.

5c. **One Work record out of the CLI and the last split readers** — *DONE (075aed8cfb, df44a62d8d).* Revision 17 shares Work planning fields, keeps Desktop placement and rank after naming, resolves ended names, and routes the surviving Wave aliases through Work. The private CLI replay, nested acceptance, 16 focused Rust checks, 13 headless Swift checks, and the generated schema check passed. See the Pass 5c notes for the released mirror and cached Desktop choices.

5d. **Move the surviving Wave compatibility checks onto their real surfaces** — *NEXT.* Convert coverage of retired Wave CLI readers or mutations to the Work command or the typed Desktop operation that still owns the behavior. Start with `rust/loopflow/tests/work/{status_tests,wave_resolution_matrix,wave_repository_ownership}.rs`, `rust/loopflow/tests/{wave_lifecycle,wave_setup_tests,served_reads}.rs`, and the released mock argv in `swift/Loopflow/Services/RegistryQuery.swift`. Delete tests of removed command spellings and preserve tests of tracker and relocation behavior on the typed server. Update tracker setup and retry help in `rust/loopflow-execution/src/{linear/mod,ops/linear,ops/wave_lifecycle}.rs` where it still names those spellings. Keep the original nested CLI demo as the acceptance check.

## Security

Validate `short_name` segments and legacy `.lf/wave/` fallback path segments (no `..`, absolute paths, NUL) strictly inside the repo root. Validate `WorkLink` IDs, domains, providers, and URLs at `WorkEdit::validate`. Never emit Machine-local state (`work_pins`, `task_checkouts`, sessions, local paths) or credentials into Hub v2 records.

## Follow-up Tasks (filed, out of scope for `LOO-1199`)

- `task_0af6af1348854b69aeda662f55a7b789` (`0af6af`, sibling under `LOO-1190`): Unify Desktop `WorkNavigator` and `WorkDetail` onto the fractal Work tree (Vision D Desktop UI).
- `task_ee98b54cfeb64fe1bff4d6812a9bc41a` (`ee98b5`, `flow`): Remove released-`lf` `.lf/wave/` files and read fallback together after store-native Work tree ships.
- `LOO-1250` / `LOO-997` / `LOO-1093`: Tree-level scratch (`refs/lf/work/<uuid>`), 3-way merge, and Notion docs/folders carrier over `work_links(domain='docs')`.
- `LOO-1194`: Budget caps (`work_budgets`) and run enforcement.
- `LOO-1216`: Hub-owned Work schedules (`cadence`).
- `LOO-1261` (`task_6a5958901ede430c8a2edd984e82d8b9`, `flow`): contract the Work schema 30 days after `LOO-1199` merges, including the legacy parent and completion bridges and the released Task pending-field trigger.
