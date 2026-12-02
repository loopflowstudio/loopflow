# LOO-1145: Work Memory in SQLite Synced Over Git Refs

Move work memory out of `.lf/wave/<name>/MEMORY.md` on `main` into discrete SQLite entries attached to a portable Work identity and synced via `plan_carriers` (`refs/loopflow/plan/<machine>` + hub) on both Linear/Asana-connected and trackerless repositories, exposed through `lf memory`, launch context, server RPCs and Desktop.

The concept review at 69da30f012 (`scratch/concept-review.html`) settles the receipt rule the previous pass found broken: a Wave's identity is established before it takes a name here, and an older unconfirmed registration never occupies a live address. No runtime or schema code exists yet; the next pass builds Pass 1 on this rule.

## User-visible outcome

- People and agents record, edit, search, retire and promote memory on any work node (repository, Wave, sub-Wave, Task) with `lf memory` instead of editing committed Markdown.
- An entry added in one worktree appears immediately in sibling worktrees and travels to other Machines over `refs/loopflow/plan/<machine>` and the hub, including in Linear/Asana-connected repositories, without touching `main` or the tracker. It lands on the *same* Wave or Task there: a Wave registered after this change shares one ID, and an older pair registered separately is matched once by a person.
- Concurrent adds create distinct rows; concurrent edit, promote and retire converge per stamped field.
- Agents on a Task, Wave or repository receive memory inherited up `Task → parent Tasks → Wave → parent Waves → Repository` in `lf __context-block` / `lf context`; `realign` and `wave-session` curate through `lf memory`.
- Desktop shows a node's local and inherited memory live, with add, edit, retire and promote, and says where an entry travels.

## Demo & acceptance check

Two independent stores (`machine-a`, `machine-b`) on clones of one **Linear-connected** repository sharing a bare `origin`, each with a store-only, Linear-linked Wave `flow` that it registered itself (so the two `WaveId`s differ, as on this Machine today), confirmed once as the same Wave, plus a sibling worktree `wt-2` on `machine-a`:

```bash
# 1. Immediate sibling visibility; main and Linear untouched
(cd machine-a && lf memory add --wave flow --title "Carrier scope" "Sync work_memories on all repos")
(cd wt-2 && lf memory list --wave flow --json)            # contains the mem_* entry
(cd machine-a && git status --short)                       # clean; HEAD unchanged

# 2. Before the match the note is pending, not on B's flow; after it, it is
(cd machine-b && lf memory list --wave flow --json)        # entries: [], unresolved: 1 (pending match)
(cd machine-b && lf wave match <A's flow id> flow)
# The other Machine sees it on ITS flow Wave and in a child Task's context
(cd machine-b && lf memory list --wave flow --json)        # same mem_* id, source, owner = flow
(cd machine-b && lf context --task <child of flow> --json) # includes the entry with its origin

# 3. Concurrent adds converge
(cd machine-a && lf memory add --wave flow "From A")
(cd machine-b && lf memory add --wave flow "From B")
(cd machine-a && lf memory sync && lf memory list --wave flow --json)   # 3 entries
(cd machine-b && lf memory sync && lf memory list --wave flow --json)   # 3 entries

# 4. Promote and retire
(cd machine-a && lf memory add --task LOO-1145 "Task lesson")           # mem_X
(cd machine-a && lf memory promote mem_X --json)                        # Task -> Wave flow, same id and source
(cd machine-a && lf memory retire mem_X --json)                         # excluded from default list

# 5. Tracker isolation on the plan ref
git -C origin ls-tree -r --name-only refs/loopflow/plan/<machine-a-id>  # only repository, waves/*, memories/*
```

## Source of truth

SQLite in the Machine's one store (`~/.lf/loopflow.db`), replicated as `StampedRecord`s over `plan_carriers` with per-field HLC stamps in `plan_stamps`. Two record tables travel in every carrier scope: `waves` (Loopflow's Wave registration and lifecycle) and `work_memories` (entries attached to a Wave, Task or the repository). No second identity hierarchy.

### Shared Wave registration (drawn forward from LOO-1000)

Why: on a Linear-connected repo Wave rows do not travel today. `flow` is store-only and Linear-linked (`.lf/wave/flow/config.yaml` has no `id`), so each Machine minted its own `WaveId`. A live-address binding cannot tell a peer of a live Wave from a peer of a Wave that used to hold that address: the SQLite probe in the previous plan (B registers `flow` at 10, retires at 30, reuses at 40; A's first note arrives at 50) put A's note on B's replacement whether A had registered at 20 (old Wave) or 45 (replacement). The tracker Project cannot settle it either: `linear_events.rs:839-854` retires one Wave and relinks its Project to another.

- **Carry `waves` in every scope.** The registration (`WaveName`, `WaveParent`, `WaveRetired`, new `WaveRetiredInto`) is Loopflow-owned, so `LoopflowOnly` carries it too. Project, Task and comment rows stay tracker-owned and stay home.
- **One ID per Wave lifetime.** An authored `config.yaml` `id` is used where present. A new store-only Wave's minted ID becomes its shared registration as soon as it is published. Rename keeps the ID; reusing a name after removal mints another (`bootstrap.rs:95-124` already does this locally).
- **Receipt is by ID, placement comes after identity** (review 69da30f012). Incoming changes to a known Wave ID apply to that lifetime, retirement included, so replaying a known retirement leaves it retired. Each carried registration says whether its ID is *established* (minted when someone created the Wave under shared registration, or authored in `config.yaml`) or *legacy* (minted independently by a store before this change). An established registration takes its address if free. A legacy one is stored as its own row **outside the live-address lookup** and stays pending while any row, live or retired, has held that address here; `add_local`/`ensure_wave_inner` never see it. This closes both gaps the replay found: remove-receive-reuse and rename-receive-reuse (the original now called `focus`). A store with no history at the address adopts the legacy ID instead of minting a third (marked for review: *passed over* keeping it pending there too, which would make every fresh clone confirm).
- **Resolving a pending registration** (question 1, answer A; recommended, marked for review). `lf wave match <peer-id> <wave>` confirms it is the same Wave, by ID, even if that Wave is renamed or retired; `lf wave match <peer-id> --distinct <name>` makes it its own Wave under a free name through the registry. Local adds proceed while it waits. *Passed over:* B, keep every independent registration separate with no shared history.
- **Matches converge.** A confirmed match is a stamped, carried, undirected pair. Matched IDs form one class; selection, Project linkage and inheritance use a deterministic representative (smallest ID among live members, else among all). Opposite confirmations on two Machines yield the same class. A peer ID confirmed against two Waves that are not themselves matched is a *conflict*: its notes stay pending and both targets show until one confirmation is withdrawn. A directed `same_as` with a cycle check is out: peers can end with different effective owners. `superseded_by_wave_id` is out too: its CHECK requires a retired source and a fixture uses it for relocation. New table `wave_matches` (or columns, implement's call).
- **Offline collision.** Two established `flow` Waves created offline both arrive established; the second to arrive here finds the address taken and is stored pending like a legacy one, resolved by `match` or `--distinct`.
- **Tasks: carried issue link** (review 69da30f012). Tracker import keeps existing local IDs, so A's offline Task and B's imported Task hold different IDs for one issue. Carry a Loopflow-owned Task link record in every scope: `(TaskId, provider, provider issue ID)`, written when a Task gets its issue. The resolver maps an owner TaskId → issue → local Task, so a note that arrives before either the link or B's import resolves later from local state, keeping entry ID, source and any promotion. Tracker-owned Task rows still stay home. Prove with Linear's creation-ID path and Asana-assigned issue IDs (marked for review: *passed over* rewriting the entry's owner on linkage, which loses the original attachment).
- **Resolver at the Work boundary** (`rust/loopflow-storage/src/work/selection.rs` neighbourhood, not the memory module): `owner → local Work` (following `WaveSameAs`), the ancestor walk (`Task → parent_task_id* → Wave → parent_wave_id* → repository`, cycle-guarded, following `retired_into` transitively). List, search, promote, import, launch context and Desktop all go through it.
- **Unresolved owners:** a received note whose Wave or Task is unknown or pending a match stays stored. Readings report `unresolved: <count>` with what each waits for; once the Work arrives or the match is confirmed the same note appears, with no second write or Git replay. This is separate from delivery state (unacknowledged sends).

### Schema

```sql
CREATE TABLE work_memories (
    id TEXT PRIMARY KEY,          -- mem_<32-hex> (MemoryId)
    repo TEXT NOT NULL,           -- canonical checkout path: local lookup key only
    owner_kind TEXT NOT NULL,     -- repository | wave | task
    owner_id TEXT,                -- WaveId/TaskId; NULL for repository
    title TEXT,
    body TEXT NOT NULL,
    source TEXT NOT NULL,         -- session:<id> | person:<name> | import:<work>/<role>#<section> | cli
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    retired_at INTEGER
);
CREATE TABLE memory_imports (repo, owner_kind, owner_id, role, source_blob, completed_at);  -- carried with entries
-- waves: + retired_into, + same-as (or reuse superseded_by_wave_id)
```

Indexes checked with `EXPLAIN QUERY PLAN` in `query_plans.rs`. One migration (`uv run python scripts/new_migration.py work_memories`) creates these, adds `store_revision_*` triggers (`planning` domain), extends `waves`, and rebuilds `plan_changes` with `'work_memories','memory_imports'` in its `owner_table` CHECK (additive rebuild). It clears `plan_refs` tips and hub `seen_seq` once, so records an older build skipped are replayed (see Carrier).

Repository-scoped entries carry no owner ID: `repository/location.rs` mints a `RepositoryId` per clone, and the carrier's repository already scopes them. DTOs expose the local `RepositoryId` for Desktop's `WorkWorkspaceKey`.

### Stamped fields (`WorkValue` in `rust/loopflow-storage/src/work/edit.rs`)

- `MemoryOwner` — `(owner_kind, owner_id)`; promote changes it.
- `MemoryText` — `(title, body)` as one revision, so concurrent rewrites converge on one whole revision, never one's title with the other's body.
- `MemoryRetiredAt` — independent: an edit arriving after a retirement leaves the entry retired.
- `MemorySource`, `MemoryCreatedAt` — set on create; promote keeps the original source.
- `updated_at` is derived on write (max winning stamp seconds on import).

### Carrier: one eligibility rule

- `CarrierScope::{Full, LoopflowOnly}` from the repository's planning authority (configured tracker, `ops::tracker::queued_tracker`), never from tracker reachability. An outage or unreadable setting yields `LoopflowOnly`: memory stays mobile and tracker-owned records never widen in.
  - `Full` (trackerless): `waves`, `projects`, `tasks`, `task_comments`, `work_memories`, `memory_imports`.
  - `LoopflowOnly` (Linear/Asana): `waves` (registration fields only), `work_memories`, `memory_imports`. No `comments_arrived`/`reassert_in`, no `tracker_actions`.
- The same rule filters export (`plan_records_since`, `plan_unsent`), import (`apply_plan_records`), counts and acknowledgments in `sqlite/plan_carriers.rs`, `ops/plan_carriers.rs`, `ops/plan_git.rs`, `ops/plan_hub.rs`, `ops/planning_sync.rs`, `ops/tracker_events.rs`, replacing the 11 `tracker::connected` early returns.
- **Scope change** (connect/disconnect a tracker): the Git reader skips an unchanged peer tip (`plan_git.rs:482`) and the writer builds on the previous tree (`plan_git.rs:744-775`), so resetting `sent_seq`/`seen_seq` alone misses newly eligible records and keeps stale tracker blobs. On a scope change, clear that repo's `plan_refs` tips and republish our tip as a fresh tree of eligible records only.
- **Unknown records stay retryable.** `apply_plan_records` reports an unknown `table` as skipped (the tip is not recorded), replacing today's whole-batch fallback that skips silently and records the tip. An older build that already advanced past memory blobs gets them again via the migration's one-time tip reset. A hub that cannot take memory yet leaves those records unsent, not acknowledged.
- `plan_git::record_path`: `work_memories → memories/<shard>/<id>.json`, `memory_imports → imports/<shard>/<id>.json`; `waves` keeps its existing path. A Linear repo with nothing eligible publishes no ref (`plan_git.rs:760`).

### Wave removal

The removal transaction in `ops/wave_lifecycle.rs:477-505`, after open Tasks are moved or deleted, stamps `retired_into` (the surviving parent, or repository) on the Wave row and carries it. Readings follow it by ID, transitively if that parent is removed later, so a note that arrives offline after removal still lands on the survivor, and retrying file cleanup or replaying a batch changes nothing. No bulk rewrite, nothing in `remove_authored`. `lf wave remove` previews where active entries go, using the same reading as import (so legacy sections of an unimported Wave survive once; today's `fold_memory` only folds when there is a parent Wave, `wave_lifecycle.rs:535-548`). Retired entries stay in history; an explicitly promoted entry follows its new owner. Completed or withdrawn Tasks keep their notes.

### Import and cutover

- `lf memory import [--dry-run]` previews each source's resolved owner, then imports a pinned source (`source_blob`) and records completion in `memory_imports`, carried with the entries.
- A source is identified by its Work and role (`memory`), not its path. Section IDs are `mem_<sha256(class representative, role, section key)[..32]>`, computed only once the owning Wave's identity is settled; a source whose Wave is pending stays on the legacy read path. A later match whose representative changes keeps the imported rows (they are already carried) and suppresses the second import's duplicate sections by `(role, section key)` within the class. Repository sources need a key shared across clones and distinct per repository (`RepositoryId` is per clone; implement finds the carrier's repository key).
- Cutover is the completion record, not row presence. Until a scope's source is completely imported (a fresh receiver needs the completion record and every imported entry, retirements included), list, search and launch read the legacy file alongside SQLite entries without duplicating present sections. After cutover they stop reading it.
- A different checkout version after cutover surfaces in `lf memory list` / `import --dry-run` for reconciliation; reimport inserts only missing sections and never restores retired text or overwrites edits.
- An unresolved owner (nested `.lf/wave/infrastructure/release/MEMORY.md`) is reported and its source stays readable.
- The legacy read path is shared by `lf memory`, launch and Wave removal, and is marked with the follow-up removal Task.

### Context assembly

- Gather active entries along the resolver's ancestor chain as per-scope documents with `ContextScope` (`Task`/`Wave`/`Repo`) and `ContextAssetKind::Memory`.
- Hook (`HOOK_CONTEXT_BYTES` = 10,000): inline every entry while all fit after the plan; otherwise inline none and put the complete index (`id`, owner, `title`, `bytes`, `updated_at`) plus `lf memory show <id>` / `lf memory search <query>` in the existing overflow manifest (`context_block.rs:474-495`) with the same reference-context treatment as files. Measured: 100 small entries at one ancestor is 10,401 bytes of compact JSON index alone, so the index cannot live in the hook. No nearest-scope subset.
- The launch receipt keeps exact submitted bytes plus the index metadata (`id`, revision stamp), so Run evidence distinguishes text delivered inline from text available by reference that may since have been edited.
- `measure_context` keeps counting all assembled memory against `context.budgets.memory_tokens` (16,000) / `memory_bytes` (128 KiB).

## Choices made for review

1. **Shared Wave registration carried in every scope, received by ID, legacy registrations pending until confirmed once or declared distinct; matches are undirected classes** (concept-review question 1, answer A; hard to undo once shipped; also in `scratch/questions.md`). Sub-choices marked for review: fresh stores adopt a legacy ID at an address with no history; deterministic class representative is the smallest live ID; Task linkage is a carried link record. *Passed over:* memory-specific `work_identities` + `work_bindings` by live address (sends a late old-Wave note to a replacement); sender-local IDs deferred to LOO-1000 (stored keys need reconciling after peers have them); keying by tracker Project (relinkable); keeping colliding Waves separate (answer B); the full LOO-1000 one-tree conversion (separate outcome that builds on this).
2. **Wave removal carries active memory to the surviving parent** via `retired_into` on the Wave row. *Passed over:* keep notes with the removed Wave's history and promote individually.
3. **Explicit preview-and-import cutover**, source keyed by Work + role, completion carried. *Passed over:* migrate on first save (an interrupted import looks finished).
4. **Unscoped `lf memory search` searches the whole repository** (concept-review question 2, answer A); `--task`/`--wave`/`--repository`/`--local` narrow. `list` keeps the ancestor walk. *Passed over:* B, repository memory only from `main`. Docs need the matching example (Pass 2).
5. **Optional `title`**, title+body as one stamped revision. All 5 existing `MEMORY.md` files (118 H2 sections) are titled blocks.
6. **Reuse `refs/loopflow/plan/<machine>` + `plan_carriers`** rather than a second ref namespace.
7. **Complete index in the overflow manifest past the hook limit**; no compaction or ranking.
8. **One retirement name: `retire`.**
9. **No `visibility` column**; private Work is Slice 3.
10. **`promote` targets `--to-task`/`--to-wave`/`--to-repository`** (bare `promote` steps up one level), avoiding root `--task`/`--wave`.

## Affected surfaces

- **Model:** `MemoryId`, `MemoryOwner` in `loopflow-model/src/durable.rs`.
- **Storage:** migration; `sqlite/work_memories.rs` (CRUD, prefix resolution, search); Wave registration carried in `LoopflowOnly`, `WaveSameAs`/`WaveRetiredInto`, resolver under `work/`; `planning_write.rs` (`WORK_TABLES`, `read`, `write_record`, `ensure_record`, unknown table → skipped); `plan_carriers.rs` (`CarrierScope`, `owner_repo`, empty `needs`); `repositories.rs` (`relocate_repository`, `active_plan_repository_paths`); `query_plans.rs`; regenerated `SCHEMA.md`.
- **Execution:** carrier files above; `ops/memory.rs` (target resolution `--task` > `--wave` > `--repository` > checkout owner / `LF_AS` > `LF_WAVE_ID` > repository; add/list/show/search/edit/retire/promote/import/sync; DTOs with no defaults); `plan_carriers::send_after_save` for memory on every repo; `plan_carriers::sync` beside tracker sync in `lf task sync`, `lf wave status --sync`, `planning_sync::check_directory`; `work/wave/bootstrap.rs` stops seeding `MEMORY.md`; `wave_lifecycle.rs` writes `retired_into` and previews; `lf wave match` (or equivalent) for pending matches; context files `prompt/mod.rs`, `context_block.rs`, `prompt/context_budget.rs`, `prompt/attribution.rs`, `context_usage.rs`.
- **CLI/server:** `lf memory {add,list,show,search,edit,retire,promote,import,sync}`; `lf repo tracker` shows the plan carrier for connected repos; `Read::{MemoryList (subscribable), MemorySearch}`, `Write::{MemoryAdd, MemoryEdit, MemoryRetire, MemoryPromote}`; list DTO returns each entry's owning Work and its relation (`local`/`inherited`) to the selected Work plus `unresolved`; DTO fixtures + `server_schema.json`.
- **Desktop:** `MemoryModels.swift`, `ServedRead`/`ServedWrite` cases, `WorkPart.memory`, `WorkMemoryView` on `BacklogView`, `WaveDetailPane`, `WorkSurfaceView`; DTO and `everyEncodedOperationIsTheDescribedOperation` tests.
- **Audience copy** (command help, composer, docs): entries travel through the repository's Git remote and configured hub and appear in descendant agents' context; earlier text can remain in Git history and on peers; retiring stops future inclusion.
- **Skills/docs:** `realign.md`, `kickoff.md`, `prompt.md`, `wave_session.md`, `split-wave.md`, `wave_operate.md`; `docs/work.md`, `docs/agent-api.md`, `docs/config.md`, `docs/glossary.md`, `README.md`, `docs/dev/reference.md`.

## Absent and error states

| Condition | Behavior |
|---|---|
| No entries on a node or ancestors | Empty list / `entries: []`; no memory section in context; Desktop "No memory entries yet" + Add. |
| Fresh Machine before any sync | First `list`/`search` runs `before_first_read` (5 s cap); no store created if the remote has no plan refs. |
| Offline remote / hub | Local write succeeds; carrier records `error`/`failing_since`, backs off 2 min → 1 h; CLI points to `lf repo tracker`; Desktop shows pending. |
| Entry received before its Work, or on a Wave pending a match | Stored; readings report `unresolved` and what it waits for; appears once the Wave arrives or the match is confirmed. No note lands on a same-named Wave unconfirmed. |
| Two Machines create `flow` offline | Both IDs kept; collision shown as a pending match. |
| Peer ID confirmed against two unmatched Waves | Conflict: its notes stay pending; both targets shown until one confirmation is withdrawn. |
| Empty body with terminal stdin | Usage error, no hang. |
| Unknown, ambiguous or other-repo ID | Error naming which. |
| Promote at repository scope / to a non-ancestor | Error naming which. |
| Edit on a retired entry | Error naming that it is retired (a late edit from a peer still leaves it retired). |
| Import of empty/template/missing source | `{ imported: 0, skipped: N }`, nothing written, no completion recorded. |
| Import source with unresolved owner | Reported; source kept and still read. |
| Corrupt peer blob | Warning; skipped without blocking others. |

## Operational boundary

- Sibling worktrees: immediate on commit, no network.
- Save sync: bounded by `plan_carriers::WAIT` (5 s) on CLI; `journal::request::after_reply` for served mutations.
- Idle overhead (LOO-1110): no `git` forks without a remote; `planning_scope_checks` dedupes owned-work polls; no empty ref on Linear repos.
- Scale: 10,000+ Tasks and tens of thousands of entries; indexed lookups verified by `EXPLAIN QUERY PLAN`.
- Hook stays within 10,000 bytes regardless of memory size, with the complete index reachable.

## Security and privacy

- Entries go to the Git remote, the hub and agent prompts; never write secrets.
- `record_path` limits IDs to `[A-Za-z0-9_-]`; `MemoryId` parses `mem_<32-hex>`; bound parameters only.
- `show`/`edit`/`retire`/`promote` check `repo == canonical_repo(directory)`.
- `LoopflowOnly` rejects non-memory/identity tables on send and apply.
- Run `lf security-review` before delivery.

## Exclusions

- Long-form co-edited docs with text merge (LOO-997).
- Full Wave/Task one-tree conversion and retiring `.lf/wave/<name>/{GOAL.md,config.yaml}` (LOO-1000, which builds on this); only shared Wave registration is drawn forward here.
- Private memory (Slice 3).
- Removing the legacy `MEMORY.md` read path (follow-up Task filed in this change).
- Semantic search, automatic compaction.

## What goes

- Removed: `MEMORY.md` seeding in `seed_wave_files` (`bootstrap.rs:294`); the `tracker::connected` carrier bypasses; skill text telling agents to edit `.lf/wave/**/MEMORY.md`; backlog LOO-652 (superseded; close once landed).
- Retained with removal Task: the legacy `MEMORY.md` read path (until cutover per scope) and legacy `fold_memory` for Waves whose source is not imported; the committed `.lf/wave/**/MEMORY.md` files until after release.
- Must survive: all existing `MEMORY.md` content (H1 variants, preambles, H2/H3, fenced `## `, tables, relative links); trackerless carrier behavior for `waves`/`projects`/`tasks`/`task_comments`/`task_ownership`; Linear/Asana sync; memory budgets and `lf usage --context`.

## Passes

### Pass 1 — A lesson lands on the right Wave on another Machine

Pass 1 history: the first attempt wrote no code. Its two-store SQLite replay showed a live-only collision rule lets A's legacy `flow` claim B's vacant address (remove, receive, reuse → A's old note visible on B's new `flow`); checking retired rows still left the rename gap. The 69da30f012 review's replay of the rule above kept the old registration pending in both orders for both gaps. That replay modeled placement and reading only.

Delivers: migration (`work_memories`, `memory_imports`, `waves` established/legacy marker + `retired_into`, `wave_matches`, Task link record, `plan_changes` CHECK, one-time tip reset); Wave registration and Task links carried in `LoopflowOnly`; receipt by ID with legacy/collided registrations outside the live-address lookup; `lf wave match` (`<wave>` and `--distinct <name>`) with convergent classes and conflict reading; `retired_into` written in the removal transaction; resolver and ancestor walk at the Work boundary; `CarrierScope` as one eligibility rule across export/import/counts/acks, unknown records retryable, scope-change re-read; `lf memory add` and `lf memory list`; child-Task context reading through the same resolver.

Verification, two stores on a Linear-connected repo through the commands:
- Existing pair with independently registered `flow` IDs: note pending on B, no inheritance by B's `flow` until `match`; then same ID and source on B and in a child Task's `lf context`.
- New Wave registered after the change: one shared ID, no match needed.
- Fresh reception: an established registration on a fresh store takes its address; the note appears when both records are present, delivered separately in either order.
- Remove, receive, reuse and rename, receive, reuse, each in both arrival orders: A's old note stays pending and `add` creates a new `flow`; `match` to the removed original puts it at the retirement destination, `match` to `focus` puts it on `focus`. A first note from a peer of the replacement reaches the replacement. Replaying a known retirement leaves it retired.
- Opposite confirmations on A and B converge to one owner; a conflicting second target stays visible. `--distinct` gives the incoming Wave a free name.
- Two established offline creations at one address keep both IDs. A Task note saved before linkage resolves on B after B imports the issue (Linear creation-ID and Asana-assigned IDs). A child Task's launch context before and after confirmation.
- Branch and tracker tables unchanged; plan ref holds only `repository`, Wave registrations, memories; a repo that already published trackerless records switching scope with an unchanged peer tip; `check_migrations.py`, `store_revisions_cover_every_table`, `query_plans`.

Teaches: whether the established/legacy split and convergent matches hold through the real carrier and commands, and how Task linkage behaves with Asana's assigned IDs.

### Pass 2 — Full command set
`show`, `search` (whole-repository default, choice 4; update the `docs/work.md`/`docs/agent-api.md` example), `edit`, `retire`, `promote`, `sync`; stamped `MemoryOwner`/`MemoryText`/`MemoryRetiredAt` with concurrency tests (edit vs promote, edit after retire, two rewrites); `lf wave remove` preview of where active entries go; carrier status in `lf repo tracker`; sync in `lf task sync` / `lf wave status --sync`; mixed-version hub leaves memory unsent; audience text in help.

### Pass 3 — Import, cutover and launch context
`lf memory import` with preview, Work+role-keyed source, pinned blob and carried completion record; rename of a source keeps section IDs; shared legacy read path until cutover; tests on fixtures modeled on all 5 real files (nested `release`, relative links), a note added before import, retry after retirement, two branch versions; hook inline-or-manifest index; launch receipt records delivered vs referenced entries; budgets; `bootstrap.rs` stops seeding; skills and docs; follow-up removal Task filed.

### Pass 4 — Server RPCs and Desktop
Reads/writes, DTO fixtures and schema, Swift models and `WorkMemoryView` on Repository/Wave/Task with owner + relation from the API (no inference from badges), `unresolved` and pending notices, audience copy in the composer; live subscription updates on add/edit/retire/promote.

## User docs (written ahead of implementation)

Edited user-facing docs:
- `docs/work.md` (new `## Memory` guide, updated Wave goal/removal, Git/hub/tracker sync)
- `docs/agent-api.md` (`lf memory` commands, `--json`, `--subscribe`)
- `docs/surfaces.md` (Desktop Memory panel, `lf memory list --subscribe --json`)
- `docs/config.md` (context assembly, 10,000-byte hook vs overflow manifest, SQLite vs files)
- `docs/security.md` (carrier scope, history/retirement semantics, no secrets)
- `docs/glossary.md` (`Wave`, `Memory`, `Hub`)
- `docs/troubleshooting.md` (`lf memory retire` for context size)
- `README.md` and `docs/index.md` (Wave summary, `What it touches`, `Where files live`, `Context at a glance`)

Contributor/internal docs (`docs/dev/reference.md`, `docs/dev/planning.md`, `docs/dev/reference-code.md`) wait for Pass 3 when the new Rust modules and tables exist.

`docs/work.md` (realign after 69da30f012 review): carrier paragraph says Wave registrations and Task issue links travel, and a separately registered Wave waits, even at a free name, for `lf wave match <id> <wave>` or `--distinct <name>`. Pass 1 renames the command there if it changes.

## Deferred findings

- **LOO-1000 one-tree conversion** — convert Waves to the nestable Task-shaped record and carry goals and inherited settings; builds on this Task's shared registration.
- **Remove legacy `MEMORY.md` reads** — after the compatible release, once retained sources are resolved or exported; filed in Pass 3.

## Done when

- `lf memory add` in one worktree is immediately visible in another and on a second Machine (including a Linear-connected repo with independently registered Waves), on the same Work, without touching `main` or the tracker.
- Concurrent adds sync with no conflict; concurrent edits, retirements and promotions converge.
- `lf context` / `lf __context-block` assemble inherited memory with provenance, token accounting and an explicit per-scope import cutover (removal Task filed).
- `realign` and Wave skills curate through `lf memory`.
- Desktop shows local and inherited entries live with add, edit, retire and promote.
