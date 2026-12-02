# LOO-1145: Work Memory in SQLite Synced Over Git Refs

Move work memory out of `.lf/wave/<name>/MEMORY.md` on `main` into discrete SQLite entries synced via `plan_carriers` (`refs/loopflow/plan/<machine>` + hub) on both Linear/Asana-connected and trackerless repositories, exposed through `lf memory`, launch context assembly, server RPCs, and Desktop.

## User-visible outcome

- People and agents record, edit, search, retire, and promote memory on any work node (repository, Wave, sub-Wave, Task) with `lf memory` instead of editing committed Markdown files.
- A memory entry added in one worktree appears immediately in sibling worktrees on the same Machine and travels to other Machines via `refs/loopflow/plan/<machine>` and the hub—including in Linear/Asana-connected repositories—without touching `main` or Linear.
- Concurrent `lf memory add` calls across Machines create distinct rows and sync with zero merge conflicts; concurrent edits and retirements converge per field via HLC stamps.
- Agents launched on a Task, Wave, or repository receive assembled memory walked up the ancestor chain (`Task → parent Tasks → Wave → parent Waves → Repository`) in `lf __context-block` / `lf context`, and `realign` and `wave-session` curate memory through `lf memory`.
- Desktop renders a work node's memory (local vs. inherited) on Repository, Wave, and Task views with live updates and inline add, edit, retire, and promote actions.

## Demo & acceptance check

Two clones (`machine-a`, `machine-b`) of the same **Linear-connected** repository (with `.lf/config.yaml` configuring `planning.provider: linear`) sharing a bare Git `origin` remote, plus a second worktree `wt-2` on `machine-a`:

```bash
# 1. Immediate cross-worktree visibility on Machine A (no commit to main, no Linear write)
(cd machine-a && lf memory add --wave flow --title "Carrier scope" "Sync work_memories on all repos")
(cd wt-2 && lf memory list --wave flow --json)          # contains the new mem_* entry immediately
(cd machine-a && git status --short)                     # clean; HEAD unchanged

# 2. Second Machine reads the entry via refs/loopflow/plan/<machine-a> without touching main
(cd machine-b && lf memory list --wave flow --json)      # triggers before_first_read; returns the entry

# 3. Concurrent adds from both Machines sync cleanly with no conflict
(cd machine-a && lf memory add --wave flow "From A")
(cd machine-b && lf memory add --wave flow "From B")
(cd machine-a && lf memory sync && lf memory list --wave flow --json)   # has all 3 entries
(cd machine-b && lf memory sync && lf memory list --wave flow --json)   # has all 3 entries

# 4. Ancestor inheritance, promotion, and context assembly
(cd machine-a && lf memory add --task LOO-1145 "Task lesson")           # returns mem_X
(cd machine-a && lf context --task LOO-1145 --json)                     # includes Task + Wave + Repo memory tokens
(cd machine-a && lf memory promote mem_X --json)                        # moves mem_X from Task -> Wave flow
(cd machine-a && lf memory forget mem_X --json)                         # sets retired_at; excluded from default list

# 5. Tracker isolation: Linear-owned tables never leak onto refs/loopflow/plan/* on connected repos
git -C origin ls-tree -r --name-only refs/loopflow/plan/<machine-a-id>  # only `repository` and `memories/<shard>/<id>.json`
```

## Source of truth

SQLite table `work_memories` in the Machine's single store (`~/.lf/loopflow.db`, shared across all worktrees of a Machine via canonical repo path from `repository::discover`), replicated across Machines as `StampedRecord`s (`table = "work_memories"`) over `plan_carriers` (`refs/loopflow/plan/<machine_id>` and hub `plan.apply`/`plan.changes`) using `plan_changes` and per-field HLC stamps in `plan_stamps`.

### Schema (`work_memories`)

```sql
CREATE TABLE work_memories (
    id TEXT PRIMARY KEY,          -- mem_<32-hex> (MemoryId)
    repo TEXT NOT NULL,           -- canonical repository checkout path
    work_id TEXT NOT NULL,        -- "repository" | <WaveId> | <TaskId>
    title TEXT,                   -- optional short heading
    body TEXT NOT NULL,           -- Markdown block
    source TEXT NOT NULL,         -- provenance: "session:<id>", "person:<name>", "import:<path>", "cli"
    created_at INTEGER NOT NULL,  -- Unix seconds
    updated_at INTEGER NOT NULL,  -- Unix seconds
    retired_at INTEGER            -- Unix seconds, NULL while active
);
CREATE INDEX work_memories_repo_work ON work_memories(repo, work_id, retired_at, created_at);
CREATE INDEX work_memories_repo_active ON work_memories(repo, retired_at);
```

Design notes grounded in the current store:

- **Why `repo TEXT NOT NULL` and no SQL FK on `work_id`:** On Linear-connected repos, `plan_carriers` runs independently of Linear sync, so a memory for a Linear Task or Wave may arrive before the local store has synced that Task/Wave from Linear. Keeping `repo` directly on `work_memories` makes `plan_carriers::owner_repo` O(1) (`SELECT repo FROM work_memories WHERE id=?1`), makes `plan_carriers::needs` empty (never blocked as `not_taken`), keeps `relocate_repository` (`rust/loopflow-storage/src/sqlite/repositories.rs:136`) simple, and requires zero re-keying when `LOO-1000` unifies Waves onto Tasks.
- **Why `work_id = "repository"` for repository-scoped entries:** `repository/location.rs` mints a distinct random `RepositoryId` per clone; `plan_git` learns only direct peers' `REPOSITORY` blobs (`locate_repository`), so across 3+ Machines a peer's `repo_<hex>` can be unknown to a third Machine. Using `"repository"` (already scoped by `work_memories.repo` locally and by the repository's Git ref on the wire) guarantees every Machine agrees on repository-root memory without `RepositoryId` aliasing. DTOs still expose the local `RepositoryId` in `MemoryScope.id` so Desktop's `WorkWorkspaceKey` matches seamlessly.
- **Wave identity across Machines on Linear-connected repos:** `lf wave add` writes `id: <WaveId>` into `.lf/wave/<name>/config.yaml` (`rust/loopflow-execution/src/work/wave/bootstrap.rs:142`), so committed Waves (`growth`, `infrastructure`, `product`) already share one `WaveId` across Machines. Store-only Waves without a committed `config.yaml` `id` (`intelligence` lacks one today; `flow` has no directory on `main`) will share `WaveId` once `LOO-1000` moves Wave rows onto `plan_carriers`. Tasks (`task_<external_issue_id>`) and repositories (`"repository"`) always share identity across Machines today.
- **Per-field LWW sync (`WorkValue` variants in `rust/loopflow-storage/src/work/edit.rs`):**
  - `MemoryWorkId("memory_work_id", String)` — mutable (`lf memory promote`)
  - `MemoryTitle("memory_title", Option<String>)` — mutable (`lf memory edit --title` / `--clear-title`)
  - `MemoryBody("memory_body", String)` — mutable (`lf memory edit`)
  - `MemorySource("memory_source", String)` — set on create, preserved across promote
  - `MemoryCreatedAt("memory_created_at", i64)` — set on create
  - `MemoryRetiredAt("memory_retired_at", Option<i64>)` — mutable (`lf memory forget`)
  - `updated_at` is set on write (`unixepoch()`, or max winning stamp seconds on import) rather than carried as a separate conflicting field.
  - Because `MemoryWorkId`, `MemoryTitle`, `MemoryBody`, and `MemoryRetiredAt` are distinct stamped fields, editing `body` on Machine A and promoting `work_id` (or editing `title`) on Machine B concurrently both survive.
- **`plan_changes` migration & `store_revisions`:**
  - `plan_changes` (`rust/loopflow-storage/src/migrations/plan_hub.sql:12`) currently has `CHECK(owner_table IN ('waves','projects','tasks','task_comments'))`. The migration (`uv run python scripts/new_migration.py work_memories`) rebuilds `plan_changes` keeping all columns and indexes (additive per `scripts/check_migrations.py`) to add `'work_memories'`, creates `work_memories`, and adds `store_revision_work_memories_{insert,update,delete}` triggers incrementing `domain = 'planning'` in `store_revisions` (satisfying `store_revisions_cover_every_table` in `rust/loopflow-storage/src/sqlite/revisions.rs:212`).
- **Filtered `plan_carriers` on tracker-connected repos (`CarrierScope`):**
  - Today `planning_write::write_record` (`rust/loopflow-storage/src/sqlite/planning_write.rs:255`) already logs `waves`/`projects`/`tasks`/`task_comments` into `plan_changes` even on Linear/Asana repos, while 11 call sites gate `plan_carriers` off on `ops::tracker::connected(repo)`. Simply removing those gates would sync Linear-owned tables over Git refs and fight Linear (including `comments_arrived` calling `reassert_in(tx, task, false)` at `sqlite/plan_carriers.rs:652`).
  - Introduce `CarrierScope::{Full, LoopflowOnly}` resolved from `!ops::tracker::connected(repo)`:
    - `Full` (trackerless repos): carries `waves`, `projects`, `tasks`, `task_comments`, `work_memories`.
    - `LoopflowOnly` (Linear/Asana-connected repos): filters outgoing (`plan_records_since`, `plan_unsent`) AND incoming (`apply_plan_records`) strictly to `work_memories` (future-proofed for `LOO-1000` non-issue groupings/settings). Never calls `comments_arrived` on filtered records; never queues `tracker_actions` for `work_memories`.
    - When `files.is_empty()` and `mine.is_none()`, `plan_git::publish` (`rust/loopflow-execution/src/ops/plan_git.rs:760`) already skips pushing, so Linear-connected repos with no memories create no empty `refs/loopflow/plan/*` ref.
    - When switching tracker connection mode (`lf repo tracker` connect/disconnect), reset `plan_carriers` cursors (`sent_seq = 0, seen_seq = NULL`) so newly in-scope tables exchange cleanly.
  - **Backward compatibility with older `lf` builds:** Verified against `rust/loopflow-storage/src/sqlite/plan_carriers.rs:526-568` and `planning_write.rs:385`: on a trackerless repo, an older `lf` fetching `memories/<shard>/<id>.json` fails the whole-batch savepoint on `unknown Work table`, falls back to iterating its `WORK_TABLES`, silently skips `work_memories`, applies all known tables cleanly, and advances `plan_refs.tip` with `skipped = []`. On a Linear-connected repo, older `lf` does not run `plan_carriers` at all. In this change, `planning_write::apply` also logs and skips unknown `record.table` values directly so future tables never even trigger the per-unit fallback.

## Choices made for review

1. **Optional `title` column on `work_memories` (nullable `TEXT`).**
   - *Why:* All 5 existing `.lf/wave/**/MEMORY.md` files (118 H2 sections total, up to 75 KB each) are organized as short titled Markdown blocks. A nullable `title` preserves H2 headings on import, gives Desktop and `lf memory list` a scannable one-line label without fragile first-line heuristics, and makes the over-budget context index (`id`, `scope`, `title`, `bytes`) immediately readable to agents, while `--title` stays optional for quick one-line `lf memory add "..."` calls.
   - *Passed over:* Body-only (forces heuristic title extraction in Desktop and manifests); mandatory titles + tags/categories (unneeded friction for quick agent adds).
2. **Reuse `refs/loopflow/plan/<machine_id>` + `plan_carriers` with `CarrierScope::{Full, LoopflowOnly}` rather than a second `refs/loopflow/memory/*` ref namespace.**
   - *Why:* Matches the Task brief directly and builds the exact filtered-`plan_carriers` seam that `LOO-1000` needs next for non-issue parents, groupings, and settings alongside Linear. Avoids duplicating lock files, Git fetch/push plumbing, hub RPCs, backoff state, and `plan_carriers` status reporting.
   - *Passed over:* A dedicated `refs/loopflow/memory/<machine>` ref and parallel carrier tables (cleaner short-term isolation from older builds, but duplicates carrier machinery and still leaves `LOO-1000` needing filtered `plan_carriers`).
3. **Complete entry-index + command fallback when assembled memory exceeds `HOOK_CONTEXT_BYTES` (10 KB).**
   - *Why:* Existing `.lf/wave/infrastructure/MEMORY.md` (71 KB) and `product/MEMORY.md` (75 KB) far exceed the 10 KB hook ceiling (`context_block.rs:21`). Following `AGENTS.md` ("give the agent the whole index ... and the command that reads any piece. lf never cuts, ranks or picks"), when total memory fits, all entries inline; when it exceeds remaining hook budget, `lf __context-block` emits the complete index of active ancestor-chain entries (`id`, `scope`, `title`, `bytes`, `updated_at`) plus `lf memory show <id>` / `lf memory search <query>`, and inlines nearest-scope entries that fit. `lf context` / `measure_context` still reports full `cl100k_base` tokens and bytes against `context.budgets.memory_tokens` (16,000) / `memory_bytes` (128 KiB).
   - *Passed over:* Automatic LLM compaction or embedding/relevance ranking at launch (adds latency/nondeterminism and violates the no-ranking rule).
4. **No `visibility` column yet for Slice 3 (`--personal` / `lf wave publish`).**
   - *Why:* In `ccffe4e9e4:scratch/plan.md`, personal vs. shared is a property of the Work node. Adding an unused column violates `AGENTS.md`; `work_memories` and `StampedRecord` (`known_fields`) allow adding a column or node-visibility sync filter additively in Slice 3.
   - *Passed over:* Adding a placeholder `visibility` column now.
5. **Deterministic `MemoryId` during `lf memory import` and per-scope legacy fallback.**
   - *Why:* Deriving `mem_<sha256(work_id + "\0" + rel_path + "\0" + section_key)[..16]>` makes `lf memory import` idempotent across re-runs and prevents duplicate rows if two Machines import the same `.lf/wave/**/MEMORY.md` before syncing. Context assembly reads legacy `.lf/wave/<slug>/MEMORY.md` / root `MEMORY.md` ONLY for scopes that have **zero** rows in `work_memories` (active or retired), so retiring all entries on a Wave never resurrects the old file.
   - *Passed over:* Random UUIDs on import (duplicates across Machines) or always merging legacy `MEMORY.md` alongside SQLite entries (duplicates and unretirable legacy lines).

## Affected surfaces and consumers

### Storage (`rust/loopflow-storage/`)
- New migration via `scripts/new_migration.py work_memories`: creates `work_memories`, indexes, `store_revisions` (`planning`) triggers, and rebuilds `plan_changes` CHECK constraint to include `'work_memories'`.
- `rust/loopflow-model/src/durable.rs`: `MemoryId` (`mem_<32-hex>`) + `MemoryScopeKind` (`repository | wave | task`).
- `rust/loopflow-storage/src/work/edit.rs`: `WorkValue::Memory{WorkId, Title, Body, Source, CreatedAt, RetiredAt}`.
- `rust/loopflow-storage/src/sqlite/planning_write.rs`: add `"work_memories"` to `WORK_TABLES`, `read`, `write_record`, `ensure_record`; ignore unknown `record.table` in `apply` with warning; never enqueue `tracker_actions` for `"work_memories"`.
- `rust/loopflow-storage/src/sqlite/plan_carriers.rs`: `CarrierScope::{Full, LoopflowOnly}` parameter on `plan_records_since`, `plan_unsent`, `apply_plan_records`; `owner_repo` and `needs` (empty) for `"work_memories"`.
- `rust/loopflow-storage/src/sqlite/work_memories.rs` (new): CRUD, ancestor-chain walk (`Task → parent_task_id* → Wave → parent_wave_id* → "repository"` with cycle guard), prefix ID resolution, case-insensitive search, `has_any_memory_for_scope` (for fallback gating), and `promote_wave_memories` (for `lf wave remove`).
- `rust/loopflow-storage/src/sqlite/repositories.rs`: add `"work_memories"` to `relocate_repository` and `active_plan_repository_paths`.
- `rust/loopflow-storage/src/query_plans.rs`: `EXPLAIN QUERY PLAN` assertions for `work_memories` lookups and filtered `plan_changes`.
- `rust/loopflow-storage/SCHEMA.md` (regenerated via `uv run python scripts/schema_page.py`).

### Sync & Operations (`rust/loopflow-execution/`)
- `src/ops/plan_carriers.rs`, `src/ops/plan_git.rs`, `src/ops/plan_hub.rs`, `src/ops/planning_sync.rs`, `src/ops/tracker_events.rs`:
  - Remove `tracker::connected(repo)` blanket early returns; pass `CarrierScope::for_repo(repo)` (`LoopflowOnly` when connected, `Full` when trackerless) through `exchange`, `send`, `read`, `before_first_read`, `after_command`, `poll_owned`, `exchange_unowned`, `plan_hub::{exchange, apply_here, changes_here}`.
  - Add `plan_git::record_path` arm: `"work_memories" => format!("memories/{shard}/{id}.json")`.
  - Add `plan_carriers::send_after_save(store, repo)` so memory mutations push via carriers on ALL repos without touching Linear/Asana; keep Task/Project writes on connected repos draining only Linear/Asana.
  - Run `plan_carriers::sync` alongside tracker sync in `lf task sync` (`ops/task.rs`) and `lf wave status --sync` (`lf/commands/tracker.rs`), and run `plan_carriers::read` alongside `tracker_events::sync_repository` in `planning_sync::check_directory`.
- `src/ops/memory.rs` (new): target resolution (`--task` > `--wave` > `--repository` > checkout owner / `LF_AS` > `LF_WAVE_ID` > repository root), `add`, `list`, `show`, `search`, `edit`, `forget`, `promote`, `import` (Markdown parser handling H1 variants, preamble text, H2/H3 nesting, fenced code blocks, blank templates), `sync`, and `MemoryEntry` / `MemoryList` / `MemoryScope` / `MemoryImportResult` wire DTOs (no defaults, `Option::deserialize` on nullable fields).
- `src/work/wave/bootstrap.rs` (`seed_wave_files`): stop writing `.lf/wave/<slug>/MEMORY.md` for new Waves.
- `src/ops/wave_lifecycle.rs` (`remove_authored`): promote active SQLite memories of removed Wave + descendants to parent Wave (or `"repository"`); run legacy `fold_memory` only if legacy `MEMORY.md` exists with zero SQLite rows (tagged with removal Task).

### Context Assembly & Budgets (`rust/loopflow-execution/`)
- `src/prompt/mod.rs`, `src/context_block.rs`, `src/prompt/context_budget.rs`, `src/prompt/attribution.rs`, `src/context_usage.rs`:
  - Carry resolved `task_id` / `wave_id` into `GatherSpec` and `ContextDelivery` (fixing the current gap where `tasks.parent_task_id` is not walked during context assembly).
  - Gather active `work_memories` across the ancestor chain (`Task → parent Tasks → Wave → parent Waves → Repository`), emitting per-scope virtual documents (`DocumentSource::WorkMemory` / `RepoMemory` / `Wave`) with exact `ContextScope` (`Task`, `Wave`, `Repo`) and `ContextAssetKind::Memory` attribution.
  - Per-scope legacy fallback: read `.lf/wave/<slug>/MEMORY.md` or root `MEMORY.md` ONLY when `work_memories` has zero rows (active or retired) for that `(repo, work_id)`, marked with the follow-up removal Task ID.
  - In `ContextDelivery::render_block`: keep `scratch/plan.md` priority ahead of large memory bodies; when active memory exceeds remaining `HOOK_CONTEXT_BYTES` (10 KB), include the full entry index (`id`, `scope`, `title`, `bytes`, `updated_at`) + `lf memory show <id>` / `lf memory search <query>` and inline nearest-scope entries that fit.
  - Keep `measure_context` counting `cl100k_base` tokens and UTF-8 bytes across all assembled memory entries (SQLite + any fallback files) against `context.budgets.memory_tokens` (16,000) and `memory_bytes` (128 KiB).

### CLI, Server Protocol & DTO Fixtures (`rust/loopflow/`, `tests/fixtures/dto/`)
- `rust/loopflow/src/lf/mod.rs` & `rust/loopflow/src/lf/commands/memory.rs` (new) + `bin/lf.rs` + `mutation.rs`:
  - `lf memory add [<body...>] [--title <t>] [--file <p>] [--source <s>] [--repository] [--json]` (also inherits top-level `--task`, `--wave`, `--repo`)
  - `lf memory list [--local] [--retired] [--repository] [--json] [--subscribe]`
  - `lf memory show <id> [--json]`
  - `lf memory search <query> [--local] [--retired] [--repository] [--json]`
  - `lf memory edit <id> [<body...>] [--title <t>] [--clear-title] [--file <p>] [--json]`
  - `lf memory forget <id> [--json]`
  - `lf memory promote <id> [--to-wave <w> | --to-task <t> | --to-repository] [--json]`
  - `lf memory import [--dry-run] [--json]`
  - `lf memory sync [--json]`
- `rust/loopflow/src/lf/commands/tracker.rs`: show `plan` carrier status in `lf repo tracker` for tracker-connected repos too (labelled as memory/plan carrier so unsent/error states remain visible).
- `rust/loopflow/src/lf/commands/read.rs`: add `Read::MemoryList` (`"memory.list"`, subscribable on `Watch::State`) and `Read::MemorySearch` (`"memory.search"`).
- `rust/loopflow/src/lf/commands/write.rs`: add `Write::MemoryAdd` (`"memory.add"`), `Write::MemoryEdit` (`"memory.edit"`), `Write::MemoryForget` (`"memory.forget"`), `Write::MemoryPromote` (`"memory.promote"`).
- `tests/fixtures/dto/`: add `memory_entry.json`, `memory_list.json`, regenerate `server_schema.json`, add round-trip + missing-key tests in `rust/loopflow/tests/dto_fixtures.rs`.

### Desktop (`swift/Loopflow/`, `swift/LoopflowMac/`, `swift/LoopflowTests/`)
- `swift/Loopflow/Models/MemoryModels.swift` (new): strict-decoding `MemoryScopeKind`, `MemoryScope`, `MemoryEntry`, `MemoryList` (no init defaults; explicit `decode(T?.self, forKey:)` for nullable keys).
- `swift/Loopflow/Services/RegistryQuery.swift`: `ServedRead.{memoryList, memorySearch}` and `ServedWrite.{memoryAdd, memoryEdit, memoryForget, memoryPromote}` matching exact lowerCamelCase schema kinds.
- `swift/Loopflow/Services/WorkObservation.swift`: add `WorkPart.memory(WorkWorkspaceKey)` subscribing to `memory.list`.
- `swift/LoopflowMac/Views/WorkMemoryView.swift` (new): renders Local vs. Inherited memory entries with scope badges, inline add composer, inline edit (title + body), retire (`forget`), promote (when parent exists), search filter, and carrier sync status/error notice.
- Mount `WorkMemoryView` in `BacklogView.swift` (Repository & Wave header beside `"Objective"`), `WaveDetailPane.swift` (Portfolio Waves detail), and `WorkSurfaceView.swift` (Task detail).
- Tests: `swift/LoopflowTests/DTOFixtureTests.swift` and `swift/LoopflowTests/ServerProtocolTests.swift` (`everyEncodedOperationIsTheDescribedOperation`).

### Builtin Skills & Docs
- Update `rust/loopflow-definitions/src/builtins/task/skill/{realign.md, kickoff.md, prompt.md}` and `builtins/wave/skill/{wave_session.md, split-wave.md, wave_operate.md}` so `realign` and Wave skills read launch context / `lf memory list` and write/compact via `lf memory add|edit|forget|promote` instead of editing `.lf/wave/**/MEMORY.md`.
- Update `docs/work.md`, `docs/agent-api.md`, `docs/config.md`, `docs/glossary.md`, `README.md`, `docs/dev/reference.md`.

## Absent and error states

| Condition | Behavior |
|---|---|
| No memory entries on a node or its ancestors | `lf memory list` prints empty state / `entries: []`; context assembly omits the memory section; Desktop shows "No memory entries yet" + Add button. |
| Fresh clone on Machine B before any sync | First `lf memory list`/`search` runs `before_first_read` (5s cap) to fetch `refs/loopflow/plan/*` and hub before reading; without creating `~/.lf/loopflow.db` if remote has no plan refs. |
| Offline remote or unreachable hub | Local SQLite reads and writes succeed immediately; `plan_carriers` records `error`/`failing_since`, retries on next sync/poll with 2m→1h backoff (`BACKOFFS`); CLI prints diagnostic pointing to `lf repo tracker`; Desktop shows non-blocking pending/error notice. |
| `lf memory add` / `edit` with empty body (and terminal stdin) | Fails with clear usage error without hanging on stdin. |
| `lf memory show`/`edit`/`forget`/`promote` with unknown, ambiguous prefix, or other-repo ID | Fails with explicit error naming whether the ID was not found, matched multiple entries, or belongs to another repository. |
| `lf memory promote` on a repository-scoped entry (or non-ancestor `--to-*`) | Fails with clear message ("entry is already at repository scope" / "target is not an ancestor of this entry's work node"). |
| `lf memory edit` on a retired entry | Fails with clear message naming that the entry is retired. |
| `lf memory import` on empty/template/missing `MEMORY.md` | Skips template files cleanly, reports `{ imported: 0, skipped: N }`, writes nothing. |
| Legacy `.lf/wave/**/MEMORY.md` present with zero SQLite rows for that scope | Context assembly falls back to reading the file until the follow-up removal release ships. |
| Corrupt/unparseable `memories/*.json` in a peer's Git ref | `plan_git::parse_record` logs warning and skips the blob without blocking other entries or peers. |

## Operational boundary

- **Local cross-worktree visibility:** immediate on SQLite commit (< 5 ms, zero network).
- **Save sync latency:** bounded by `plan_carriers::WAIT` (5 s) on CLI, deferred via `journal::request::after_reply` on served/Desktop mutations; `git_until` enforces deadline with process-group `SIGKILL`.
- **Idle server overhead (LOO-1110 constraint):** 0 `git` forks when a repo has no remote (`plan_git::remote` uses `observe::derived` `.git/config` parsing), `planning_scope_checks` deduplicates 30 s owned-work polls across server + Graphs, `BACKOFFS` backs off unreachable remotes 2 min → 1 hr, and empty Linear repos never push an empty plan ref.
- **Scale:** 10,000+ Tasks and tens of thousands of `work_memories` rows in one shared SQLite store; all repo/work lookups use indexed queries verified by `EXPLAIN QUERY PLAN` in `query_plans.rs`, and `plan_git` diffs only changed blobs since `plan_refs.tip` via `git diff-tree` + `git cat-file --batch`.
- **Hook context ceiling:** rendered `lf __context-block` stays strictly within `HOOK_CONTEXT_BYTES` (10,000 UTF-8 bytes) regardless of Wave memory size, without silently dropping entries from the index.

## Security and privacy

- **Remote visibility:** `work_memories` syncs to `refs/loopflow/plan/<machine_id>` on the Git remote and over SSH to the hub, and enters agent launch prompts. Secrets must never be written into memory (same boundary as `AGENTS.md` and `docs/security.md`).
- **Untrusted peer refs & input validation:** `plan_git::record_path` enforces `[A-Za-z0-9_-]` on IDs (preventing path traversal); `MemoryId` parser strictly validates `mem_<32-hex>`; all SQLite queries (`work_memories`, search) use bound parameters only.
- **Cross-repository isolation:** `memory.show`/`edit`/`forget`/`promote` verify `work_memories.repo == canonical_repo(directory)` so a command or Desktop request in one repo cannot read or modify entries from another repo in the shared `~/.lf/loopflow.db`.
- **Tracker isolation:** `CarrierScope::LoopflowOnly` rejects non-memory tables on both send and apply for tracker-connected repos so a peer ref cannot overwrite Linear/Asana Task state or trigger ownership reassertion.
- **Security review:** Run `lf security-review` before delivery to audit cross-repo isolation, `CarrierScope::LoopflowOnly` enforcement, and untrusted ref parsing.

## Exclusions

- Long-form collaborative Markdown docs needing 3-way text merge (`LOO-997`).
- Unifying Waves onto Tasks and retiring `.lf/wave/<name>/{GOAL.md, config.yaml}` (`LOO-1000`).
- Personal vs. shared memory visibility (`--personal` / `lf wave publish`, Slice 3).
- Removing the legacy `.lf/wave/**/MEMORY.md` read fallback (deferred to a follow-up Task filed in this change, removable after the release carrying `LOO-1145` ships).
- Semantic/vector search or automatic LLM compaction at launch.

## What goes

### Removed in this change
- Creating `.lf/wave/<slug>/MEMORY.md` in `seed_wave_files` (`rust/loopflow-execution/src/work/wave/bootstrap.rs:294`).
- `tracker::connected(repo)` blanket bypasses across `plan_carriers`, `plan_git`, `plan_hub`, `planning_sync`, `tracker_events`, and `lf repo tracker` (replaced by `CarrierScope`).
- Instructions in builtin skills (`realign.md`, `wave_session.md`, `split-wave.md`, `wave_operate.md`, `kickoff.md`, `prompt.md`) telling agents to edit/commit `.lf/wave/**/MEMORY.md`.
- Superseded backlog Task `LOO-652` (one file per entry under `.lf/wave/`) — close/retire once this lands.

### Retained temporarily (with follow-up removal Task filed in this change)
- Per-scope read fallback to `.lf/wave/<slug>/MEMORY.md` and root `MEMORY.md` in `gather_documents` / `ContextDelivery` (active only when `work_memories` has zero rows for that `(repo, work_id)`), and legacy `fold_memory` fallback in `wave_lifecycle.rs` when a removed Wave has no SQLite entries.
- Existing `.lf/wave/**/MEMORY.md` files in this repository stay intact for released `lf` until the follow-up removal Task runs after release (we verify `lf memory import` against them; actual deletion of `.lf/wave/**/MEMORY.md` happens after release).

### Must survive
- All existing `.lf/wave/**/MEMORY.md` content (imported losslessly into `work_memories`, including H1 variants, preambles, H2/H3 structure, tables, and links).
- Existing trackerless `plan_carriers` behavior for `waves`, `projects`, `tasks`, `task_comments`, and `task_ownership`.
- Existing Linear/Asana sync behavior untouched by `plan_carriers`.
- `context.budgets.memory_tokens` (16,000) and `memory_bytes` (128 KiB) settings and `lf usage --context` reporting.

## Passes

### Pass 1 — Storage schema, `work_memories` writer, and filtered `plan_carriers` sync
Proves the riskiest core: SQLite storage, HLC per-field CRDT merge, and universal `plan_carriers` syncing `work_memories` on **both** Linear-connected and trackerless repos without leaking tracker-owned tables.
- Add `MemoryId` / `MemoryScopeKind` in `loopflow-model`.
- Create `work_memories.sql` migration (`scripts/new_migration.py`), `work_memories.rs` storage module, `WorkValue::Memory*`, `planning_write` support, `relocate_repository` + `active_plan_repository_paths` updates, `query_plans.rs` checks, and `SCHEMA.md` regeneration.
- Implement `CarrierScope::{Full, LoopflowOnly}` across `sqlite/plan_carriers.rs`, `ops/plan_carriers.rs`, `ops/plan_git.rs` (`memories/<shard>/<id>.json`), `ops/plan_hub.rs`, `ops/planning_sync.rs`, and `ops/tracker_events.rs`.
- **Verification:** `check_migrations.py`, `store_revisions_cover_every_table`, `query_plans`, plus end-to-end Rust tests proving: (a) two-Machine Git ref + Hub sync on a Linear-connected repo syncs only `work_memories` and never touches Linear tables or `main`; (b) concurrent adds from two Machines converge with zero conflict; (c) concurrent `body` edit + `work_id` promote preserve both; (d) 3-Machine repository-root memory sync works across differing `RepositoryId`s; (e) unknown table records do not break older/newer sync.

### Pass 2 — `lf memory` CLI, ancestor resolution, wave lifecycle, and one-time import
Makes the full memory workflow runnable from the CLI across worktrees and Machines.
- Implement `ops/memory.rs` and `lf/commands/memory.rs`: `add`, `list`, `show`, `search`, `edit`, `forget`, `promote`, `import`, `sync`, plus `before_first_read` and `send_after_save` wiring.
- Expose carrier status in `lf repo tracker` for connected repos too; wire `plan_carriers::sync` into `lf task sync` and `lf wave status --sync`.
- Update `seed_wave_files` (stop creating `MEMORY.md`) and `wave_lifecycle::remove_authored` (promote SQLite entries on Wave removal).
- Implement idempotent deterministic-ID `lf memory import` and test against fixtures modeled on all 5 real `.lf/wave/**/MEMORY.md` files (including `# Release memory`, preambles, H3 subsections, fenced `## ` blocks, blank templates).
- **Verification:** CLI integration tests covering the full Demo & Acceptance Check (cross-worktree visibility, two-Machine Linear-connected Git ref sync, concurrent adds, promote, forget, import idempotency).

### Pass 3 — Ancestor-chain context assembly, token budgets, fallback, and skills/docs
Switches agents and `lf context` to read SQLite memory and updates skills to write through `lf memory`.
- Wire SQLite ancestor-chain memory (`Task → parent Tasks → Wave → parent Waves → Repository`) into `prompt/mod.rs`, `context_block.rs`, `lf context`, `prompt/context_budget.rs`, and `prompt/attribution.rs`, with full-index + command fallback past `HOOK_CONTEXT_BYTES` and per-scope legacy `MEMORY.md` fallback marked with the follow-up removal Task.
- Update builtin skills (`realign.md`, `wave_session.md`, `split-wave.md`, `wave_operate.md`, `kickoff.md`, `prompt.md`) and user/dev docs (`docs/work.md`, `docs/agent-api.md`, `docs/config.md`, `docs/glossary.md`, `README.md`, `docs/dev/reference.md`).
- **Verification:** `context_tests.rs`, `context_block_tests.rs`, `context_launch_tests.rs`, `wave_lifecycle.rs`, and a test confirming a child Task inherits parent Task + Wave + parent Wave + Repo memory in `lf context` and `lf __context-block` without any `MEMORY.md` on disk.

### Pass 4 — Server RPCs, DTO fixtures/schema, and Desktop Swift UI
Brings live work memory to Desktop across Repository, Wave, and Task surfaces.
- Add `Read::{MemoryList, MemorySearch}` (with `memory.list` subscription) and `Write::{MemoryAdd, MemoryEdit, MemoryForget, MemoryPromote}` to the server protocol; add DTO fixtures (`memory_entry.json`, `memory_list.json`) and regenerate `tests/fixtures/dto/server_schema.json`.
- Add Swift models (`MemoryModels.swift`), `ServedRead`/`ServedWrite` cases, `WorkPart.memory` live subscription, and `WorkMemoryView` mounted on Repository/Wave (`BacklogView`, `WaveDetailPane`) and Task (`WorkSurfaceView`).
- **Verification:** `cargo test -p loopflow --test dto_fixtures`, schema drift tests, Swift `DTOFixtureTests` and `ServerProtocolTests/everyEncodedOperationIsTheDescribedOperation`, and live subscription update check (adding/editing/retiring/promoting via CLI updates subscribed `memory.list` stream).

## Done when

- `lf memory add` in one worktree is immediately visible in another worktree and on a second Machine (including in a Linear-connected repo) via `refs/loopflow/plan/<machine>` and hub without committing to `main` or writing to Linear.
- Concurrent `lf memory add` calls from two Machines sync cleanly with no conflict, and concurrent edits/retirements/promotions converge deterministically.
- `lf context` and `lf __context-block` assemble inherited memory up `Task → parent Tasks → Wave → parent Waves → Repository` with provenance, token accounting, and per-scope fallback for unmigrated `.lf/wave/**/MEMORY.md` (with the follow-up removal Task filed).
- `realign` and Wave builtin skills curate memory through `lf memory` instead of `.lf/wave/**/MEMORY.md`.
- Desktop renders a work node's local and inherited memory entries live with add, edit, retire, and promote.
