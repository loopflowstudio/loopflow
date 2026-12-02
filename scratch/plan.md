# LOO-1145: Work Memory in SQLite Synced Over Git Refs

Move work memory out of `.lf/wave/<name>/MEMORY.md` on `main` into discrete SQLite entries attached to a portable Work identity and synced via `plan_carriers` (`refs/loopflow/plan/<machine>` + hub) on both Linear/Asana-connected and trackerless repositories, exposed through `lf memory`, launch context, server RPCs and Desktop.

**Pass 1 needs realignment before the migration.** A Wave address cannot distinguish an independently registered peer of a live Wave from a peer of a Wave that used to occupy that address. Review how Wave registration establishes the same identity across Machines before using that identity as a memory owner. The counterexample is under Pass 1.

## User-visible outcome

- People and agents record, edit, search, retire and promote memory on any work node (repository, Wave, sub-Wave, Task) with `lf memory` instead of editing committed Markdown.
- An entry added in one worktree appears immediately in sibling worktrees and travels to other Machines over `refs/loopflow/plan/<machine>` and the hub, including in Linear/Asana-connected repositories, without touching `main` or the tracker. It lands on the *same* Wave or Task there even when that Machine minted its own ID for it.
- Concurrent adds create distinct rows; concurrent edit, promote and retire converge per stamped field.
- Agents on a Task, Wave or repository receive memory inherited up `Task → parent Tasks → Wave → parent Waves → Repository` in `lf __context-block` / `lf context`; `realign` and `wave-session` curate through `lf memory`.
- Desktop shows a node's local and inherited memory live, with add, edit, retire and promote, and says where an entry travels.

## Demo & acceptance check

Two independent stores (`machine-a`, `machine-b`) on clones of one **Linear-connected** repository sharing a bare `origin`, each with a store-only, Linear-linked Wave `flow` that it registered itself (so the two `WaveId`s differ, as on this Machine today), plus a sibling worktree `wt-2` on `machine-a`:

```bash
# 1. Immediate sibling visibility; main and Linear untouched
(cd machine-a && lf memory add --wave flow --title "Carrier scope" "Sync work_memories on all repos")
(cd wt-2 && lf memory list --wave flow --json)            # contains the mem_* entry
(cd machine-a && git status --short)                       # clean; HEAD unchanged

# 2. The other Machine sees it on ITS flow Wave and in a child Task's context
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
git -C origin ls-tree -r --name-only refs/loopflow/plan/<machine-a-id>  # only repository, identities/*, memories/*
```

## Source of truth

SQLite in the Machine's one store (`~/.lf/loopflow.db`), replicated as `StampedRecord`s over `plan_carriers` with per-field HLC stamps in `plan_stamps`. Two record tables travel: `work_identities` (which Work exists, by portable ID) and `work_memories` (entries attached to a portable ID). A local `work_bindings` table maps each portable ID to this store's Wave or Task.

### Portable Work identity (prerequisite drawn from LOO-1000)

Why: on a Linear-connected repo, Wave rows do not travel. `flow` is store-only and Linear-linked, so each Machine mints its own `WaveId` (`lf wave add` without a committed `config.yaml` `id`). A small SQLite check in the concept review returned zero entries when the incoming entry carried the sender's Wave ID. Tasks are mostly portable already (`TaskId::from_issue`, `rust/loopflow-model/src/durable.rs:73`: a Linear issue UUID is the creation UUID), but an Asana gid or an adopted issue can attach to a Task that already has its own local ID.

- **`work_identities`** (record table, Loopflow-owned, carried in every scope): `id` (portable `WaveId`/`TaskId`), `repo`, `kind` (`wave|task`), `name` and `parent` (portable ID) for Waves, `issue` (tracker issue ID) for Tasks, `retired_at`, `retired_into` (portable ID of the Work that inherits active memory; see Wave removal). Each Machine publishes an identity for every Wave and Task that has memory attached or is an ancestor of one.
- **`work_bindings(repo, portable_id, kind, local_id, bound_at)`** (local only, never carried): own Work binds portable = local. A received identity binds once, then by ID forever:
  - Wave: to the live local Wave at the same address (bound parent + `name`). Two portable IDs for one address (A and B each minted `flow`) both bind to the same local Wave; entries written under either resolve.
  - Task: to the local Task with the same tracker issue, else the same ID.
  - A retired identity never binds to a live Wave, so a new Wave at a former address starts with its own memory; a rename updates the identity's `name` and the binding stands.
  - The tracker Project is not a key: it can be relinked after removal.
- **Resolver at the Work boundary** (`rust/loopflow-storage/src/work/selection.rs` neighbourhood, not the memory module): `owner → local Work`, `local Work → bound portable IDs`, and the ancestor walk (`Task → parent_task_id* → Wave → parent_wave_id* → repository`, cycle-guarded, following `retired_into`). List, search, promote, import, launch context and Desktop all go through it.
- **Unresolved owners:** a received entry whose identity has not bound yet stays stored. Readings report `unresolved: <count>`; when the Work arrives the same entry appears with no second write or Git replay.

### Schema

```sql
CREATE TABLE work_memories (
    id TEXT PRIMARY KEY,          -- mem_<32-hex> (MemoryId)
    repo TEXT NOT NULL,           -- canonical checkout path: local lookup key only
    owner_kind TEXT NOT NULL,     -- repository | wave | task
    owner_id TEXT,                -- portable WaveId/TaskId; NULL for repository
    title TEXT,
    body TEXT NOT NULL,
    source TEXT NOT NULL,         -- session:<id> | person:<name> | import:<path>#<section> | cli
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    retired_at INTEGER
);
CREATE TABLE work_identities (...);  -- fields above
CREATE TABLE work_bindings (...);    -- fields above, PRIMARY KEY(repo, portable_id)
CREATE TABLE memory_imports (repo, source_path, owner_kind, owner_id, source_blob, completed_at);
```

Indexes checked with `EXPLAIN QUERY PLAN` in `query_plans.rs`. One migration (`uv run python scripts/new_migration.py work_memories`) creates these, adds `store_revision_*` triggers (`planning` domain) for the read tables, and rebuilds `plan_changes` with `'work_memories','work_identities'` in its `owner_table` CHECK (additive rebuild). It also clears `plan_refs` tips and hub `seen_seq` once, so records an older build skipped are replayed (see Carrier).

Repository-scoped entries carry no owner ID: `repository/location.rs` mints a `RepositoryId` per clone, and the carrier's repository already scopes them. DTOs expose the local `RepositoryId` for Desktop's `WorkWorkspaceKey`.

### Stamped fields (`WorkValue` in `rust/loopflow-storage/src/work/edit.rs`)

- `MemoryOwner` — `(owner_kind, owner_id)`; promote changes it.
- `MemoryText` — `(title, body)` as one revision, so concurrent rewrites converge on one whole revision, never one's title with the other's body.
- `MemoryRetiredAt` — independent: an edit arriving after a retirement leaves the entry retired.
- `MemorySource`, `MemoryCreatedAt` — set on create; promote keeps the original source.
- `updated_at` is derived on write (max winning stamp seconds on import).

### Carrier: one eligibility rule

- `CarrierScope::{Full, LoopflowOnly}` from the repository's planning authority (configured tracker, `ops::tracker::queued_tracker`), never from tracker reachability. An outage or unreadable setting yields `LoopflowOnly`: memory stays mobile and tracker-owned records never widen in.
  - `Full` (trackerless): `waves`, `projects`, `tasks`, `task_comments`, `work_identities`, `work_memories`.
  - `LoopflowOnly` (Linear/Asana): `work_identities`, `work_memories`. No `comments_arrived`/`reassert_in`, no `tracker_actions`.
- The same rule filters export (`plan_records_since`, `plan_unsent`), import (`apply_plan_records`), counts and acknowledgments in `sqlite/plan_carriers.rs`, `ops/plan_carriers.rs`, `ops/plan_git.rs`, `ops/plan_hub.rs`, `ops/planning_sync.rs`, `ops/tracker_events.rs`, replacing the 11 `tracker::connected` early returns.
- **Scope change** (connect/disconnect a tracker): the Git reader skips an unchanged peer tip (`plan_git.rs:482`) and the writer builds on the previous tree (`plan_git.rs:744-775`), so resetting `sent_seq`/`seen_seq` alone misses newly eligible records and keeps stale tracker blobs. On a scope change, clear that repo's `plan_refs` tips and republish our tip as a fresh tree of eligible records only.
- **Acknowledgment means understood.** `apply_plan_records` reports an unknown `table` as skipped (the tip is not recorded), replacing today's whole-batch fallback that skips silently and records the tip. An older build that already advanced past memory blobs gets them again via the migration's one-time tip reset. A hub that cannot take memory yet leaves those records unsent, not acknowledged.
- `plan_git::record_path`: `work_memories → memories/<shard>/<id>.json`, `work_identities → identities/<shard>/<id>.json`. A Linear repo with nothing eligible publishes no ref (`plan_git.rs:760`).

### Wave removal

Removal records `retired_into` (the surviving parent, or repository) on the Wave's identity, carried with it. Reads derive where active entries surface from that destination, so an entry that arrives offline after removal still lands on the parent, and retrying file cleanup or replaying a batch changes nothing. No bulk rewrite, nothing in `remove_authored` (`ops/wave_lifecycle.rs`, which skips Waves without authored files). `lf wave remove` previews where active entries go. Retired entries stay in history; an explicitly promoted entry follows its new owner. Completing a Task keeps its memory on the Task until someone promotes it.

### Import and cutover

- `lf memory import [--dry-run]` previews each source's resolved owner, then imports a pinned source (`source_blob`) and records completion in `memory_imports`. Section IDs are deterministic: `mem_<sha256(owner portable key, canonical source path, section key)[..32]>`, so retries and two Machines importing the same file produce the same rows.
- Cutover is the completion record, not row presence. Until a scope's source is completely imported, list, search and launch all read the legacy file alongside SQLite entries (sections whose IDs are already present are not duplicated). After cutover they stop reading it.
- A committed source change after cutover surfaces in `lf memory list` / `import --dry-run` for reconciliation; reimporting inserts only missing sections and never overwrites SQLite edits or retirements.
- An unresolved owner (e.g. nested `.lf/wave/infrastructure/release/MEMORY.md`, which resolves to no registered Wave here) is reported and its source kept.
- The legacy read path is shared by `lf memory` and launch, and is marked with the follow-up removal Task.

### Context assembly

- Gather active entries along the resolver's ancestor chain as per-scope documents with `ContextScope` (`Task`/`Wave`/`Repo`) and `ContextAssetKind::Memory`.
- Hook (`HOOK_CONTEXT_BYTES` = 10,000): inline every entry while all fit after the plan; otherwise inline none and put the complete index (`id`, owner, `title`, `bytes`, `updated_at`) plus `lf memory show <id>` / `lf memory search <query>` in the existing overflow manifest (`context_block.rs:474-495`) with the same reference-context treatment as files. Measured: 100 small entries at one ancestor is 10,401 bytes of compact JSON index alone, so the index cannot live in the hook. No nearest-scope subset.
- `measure_context` keeps counting all assembled memory against `context.budgets.memory_tokens` (16,000) / `memory_bytes` (128 KiB).

## Choices made for review

1. **Portable identity via carried `work_identities` + local `work_bindings`** (open, hard to undo once shipped; also in `scratch/questions.md`). *Passed over:* sender-local IDs deferred to LOO-1000 (entries land on no Wave; stored keys need later reconciliation); keying Waves by slug (confuses successive Waves at one address) or tracker Project (relinkable); full LOO-1000 one-tree conversion (separate outcome).
2. **Wave removal carries active memory to the surviving parent** via `retired_into` (concept-review question 1, answer A; matches today's nested removal). *Passed over:* B, keep notes with the removed Wave's history and promote individually — the parent's other work loses lessons until someone acts.
3. **Explicit preview-and-import cutover** (concept-review question 2, answer B). *Passed over:* A, migrate on first save — an interrupted import looks finished, and the first ordinary add would hide legacy memory under a row-presence rule.
4. **Optional `title`**, with title+body as one stamped revision. All 5 existing `MEMORY.md` files (118 H2 sections) are titled blocks.
5. **Reuse `refs/loopflow/plan/<machine>` + `plan_carriers`** rather than a second ref namespace; builds the filtered-carrier seam LOO-1000 needs.
6. **Complete index in the overflow manifest past the hook limit**; no LLM compaction or ranking (AGENTS.md: lf never cuts, ranks or picks).
7. **One retirement name: `retire`** (`lf memory retire`, `memory.retire`, Desktop "Retire"); "forget" implied shared copies were erased.
8. **No `visibility` column**; private Work is Slice 3 and must govern carrier export and context before a private entry travels.

## Affected surfaces

- **Model:** `MemoryId`, `MemoryOwner` in `loopflow-model/src/durable.rs`.
- **Storage:** migration; `sqlite/work_memories.rs` (CRUD, prefix resolution, search); identity/binding + resolver under `work/`; `planning_write.rs` (`WORK_TABLES`, `read`, `write_record`, `ensure_record`, unknown table → skipped); `plan_carriers.rs` (`CarrierScope`, `owner_repo`, empty `needs`); `repositories.rs` (`relocate_repository`, `active_plan_repository_paths`); `query_plans.rs`; regenerated `SCHEMA.md`.
- **Execution:** carrier files above; `ops/memory.rs` (target resolution `--task` > `--wave` > `--repository` > checkout owner / `LF_AS` > `LF_WAVE_ID` > repository; add/list/show/search/edit/retire/promote/import/sync; DTOs with no defaults); `plan_carriers::send_after_save` for memory on every repo; `plan_carriers::sync` beside tracker sync in `lf task sync`, `lf wave status --sync`, `planning_sync::check_directory`; `work/wave/bootstrap.rs` stops seeding `MEMORY.md`; `wave_lifecycle.rs` writes `retired_into` and previews; context files `prompt/mod.rs`, `context_block.rs`, `prompt/context_budget.rs`, `prompt/attribution.rs`, `context_usage.rs`.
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
| Entry received before its Work | Stored; readings report `unresolved`; appears once the identity binds. |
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
- Full Wave/Task one-tree conversion and retiring `.lf/wave/<name>/{GOAL.md,config.yaml}` (LOO-1000); only the identity piece is drawn forward here.
- Private memory (Slice 3).
- Removing the legacy `MEMORY.md` read path (follow-up Task filed in this change).
- Semantic search, automatic compaction.

## What goes

- Removed: `MEMORY.md` seeding in `seed_wave_files` (`bootstrap.rs:294`); the `tracker::connected` carrier bypasses; skill text telling agents to edit `.lf/wave/**/MEMORY.md`; backlog LOO-652 (superseded; close once landed).
- Retained with removal Task: the legacy `MEMORY.md` read path (until cutover per scope) and legacy `fold_memory` for Waves whose source is not imported; the committed `.lf/wave/**/MEMORY.md` files until after release.
- Must survive: all existing `MEMORY.md` content (H1 variants, preambles, H2/H3, fenced `## `, tables, relative links); trackerless carrier behavior for `waves`/`projects`/`tasks`/`task_comments`/`task_ownership`; Linear/Asana sync; memory budgets and `lf usage --context`.

## Passes

### Pass 1 — A lesson lands on the right Wave on another Machine (needs realignment)

SQLite probe at `f8eea4b085` used the repository's `waves` table and live-address index with the proposed binding rule. B registered `flow` at 10, retired it at 30, and reused the address at 40. A first wrote a note at 50. When A registered at 20, its note belonged to the old Wave and should follow the retirement destination. When A registered at 45 on the replacement, its note should appear on B's replacement. B received the same live identity and note in both histories. The join returned one entry on B's replacement in both cases. B had never seen A's ID, so retiring B's old identity could not retire that alias. Rejecting first-time bindings at every reused address would also hide the valid note in the second history.

The next plan needs a shared identifier for each Wave lifetime, or a way to establish a binding when that identifier is missing. The acceptance fixture should deliver the old peer's first note only after removal and reuse, alongside a note from a peer of the replacement. Also keep the original two-Machine test with independently registered `flow` Waves. No runtime changes were made for this pass.

Delivers: migration (`work_memories`, `work_identities`, `work_bindings`, `memory_imports`, `plan_changes` CHECK, tip reset); the resolver and ancestor walk at the Work boundary; `CarrierScope` as one eligibility rule across export/import/counts/acks with unknown-table-as-skipped and scope-change re-read; `lf memory add` and `lf memory list`; child-Task context reading through the same resolver.
Verification: two independent stores on a Linear-connected repo, each with its own store-only `flow` ID: entry appears on B's `flow` and in a child Task's `lf context` with the same ID and source; Git branch and tracker tables unchanged; plan ref holds only `repository`, `identities/*`, `memories/*`; entry received before its Wave stays stored, reports `unresolved`, then appears; new Wave at a retired `flow` address starts empty; rename keeps the binding; repo that already published trackerless records switching scope with an unchanged peer tip; `check_migrations.py`, `store_revisions_cover_every_table`, `query_plans`.
Teaches: whether carried identities + bindings are enough, or whether Task adoption (Asana) needs more.

### Pass 2 — Full command set and Wave removal
`show`, `search`, `edit`, `retire`, `promote`, `sync`; stamped `MemoryOwner`/`MemoryText`/`MemoryRetiredAt` with concurrency tests (edit vs promote, edit after retire, two rewrites); `retired_into` on Wave removal with preview and late-arrival test; carrier status in `lf repo tracker`; sync in `lf task sync` / `lf wave status --sync`; mixed-version hub leaves memory unsent; audience text in help.

### Pass 3 — Import, cutover and launch context
`lf memory import` with preview, pinned source and completion record; shared legacy read path until cutover; tests on fixtures modeled on all 5 real files (nested `release`, relative links), a note added before import, retry after retirement, two branch versions; hook inline-or-manifest index; budgets; `bootstrap.rs` stops seeding; skills and docs; follow-up removal Task filed.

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

Open design question exposed by writing the docs (for Pass 2):
- **Unscoped `lf memory search <query>` at repository root:** should `lf memory search` match `list`'s ancestor walk (so from `main` it only searches repository-level entries unless `--all` is passed), or search across the whole repository (repo + Waves + Tasks) when no `--task`/`--wave`/`--repository`/`--local` filter is given? Docs currently scope the example with `--task LOO-14` and settle `promote` destination flags as `--to-task`, `--to-wave`, `--to-repository` (avoiding collision with root `--task`/`--wave`) plus `--local`/`--retired` on `list` and `search`.

## Deferred findings

None yet.

## Done when

- `lf memory add` in one worktree is immediately visible in another and on a second Machine (including a Linear-connected repo with independently registered Waves), on the same Work, without touching `main` or the tracker.
- Concurrent adds sync with no conflict; concurrent edits, retirements and promotions converge.
- `lf context` / `lf __context-block` assemble inherited memory with provenance, token accounting and an explicit per-scope import cutover (removal Task filed).
- `realign` and Wave skills curate through `lf memory`.
- Desktop shows local and inherited entries live with add, edit, retire and promote.
