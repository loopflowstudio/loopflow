# Greenfield Loopflow Design (From Zero Existing Code)

Goal: Design Loopflow's SQLite schema, core Rust data structures, connector boundary, and API surface from scratch — starting from one recursive `Work` primitive, externalized tool connections (`Linear`, `Asana`, `GitHub`, `Notion`, `Chat`), and one durable `Session` primitive — then map a staged migration path from `LOO-1199`.

## 1. Proposed SQLite Schema (14 + 1 tables, down from 121)

### A. Shared Planning Graph (`loopflow.db` — replicated across your own Machines via Hub)

1. **`work`** — Single recursive planning entity. Root = repository. Same schema at every depth.
   - `id TEXT PRIMARY KEY` (UUIDv7, immutable, stamped on external tracker items)
   - `parent_id TEXT REFERENCES work(id)` (`NULL` only on root)
   - `root_id TEXT NOT NULL REFERENCES work(id)` (`= id` on root)
   - `name TEXT` (optional mutable slug; sibling-unique while open)
   - `title TEXT NOT NULL`
   - `description TEXT` (optional Markdown brief/spec)
   - `rank TEXT` (fractional index among siblings)
   - `status TEXT NOT NULL DEFAULT 'open'` (`open | done | retired | abandoned`)
   - `ended_at INTEGER`, `end_reason TEXT`, `superseded_by_id TEXT REFERENCES work(id)`
   - `created_at INTEGER NOT NULL`, `updated_at INTEGER NOT NULL`
   - Indexes: `UNIQUE(parent_id, lower(name)) WHERE name IS NOT NULL AND ended_at IS NULL`; `INDEX(root_id, lower(name)) WHERE name IS NOT NULL`; `INDEX(parent_id, rank)`

2. **`work_ancestors`** — Maintained closure table replacing all recursive CTEs on hot reads.
   - `ancestor_id TEXT NOT NULL REFERENCES work(id)`
   - `descendant_id TEXT NOT NULL REFERENCES work(id)`
   - `depth INTEGER NOT NULL` (`0 = self`)
   - `PRIMARY KEY (ancestor_id, descendant_id) WITHOUT ROWID`, plus `INDEX(descendant_id, depth)`

3. **`work_links`** — The ONLY seam to external systems.
   - `id TEXT PRIMARY KEY`, `work_id TEXT NOT NULL REFERENCES work(id)`, `root_id TEXT NOT NULL REFERENCES work(id)`
   - `domain TEXT NOT NULL` (`tracker | code | docs | chat`)
   - `provider TEXT NOT NULL` (`linear | asana | github | notion | slack | discord`)
   - `kind TEXT NOT NULL` (`project | issue | task | initiative | pr | page | folder | thread`)
   - `external_id TEXT NOT NULL`, `identifier TEXT`, `url TEXT`
   - `meta_json TEXT NOT NULL DEFAULT '{}'` (provider read cache: status label, team, head sha, checks)
   - `synced_at INTEGER`, `unlinked_at INTEGER`, `created_at INTEGER NOT NULL`, `updated_at INTEGER NOT NULL`
   - Partial indexes (`WHERE unlinked_at IS NULL`):
     - `UNIQUE(work_id, domain, provider, kind) WHERE domain = 'tracker'`
     - `UNIQUE(root_id, domain, provider, external_id)`
     - `INDEX(root_id, identifier)`
     - `INDEX(work_id, domain, provider, kind)`

4. **`work_settings`** — Personal inherited preferences (`WITHOUT ROWID`, `PRIMARY KEY(work_id, key)`).
   - Keys include `agent`, `model`, `graph`, `machine`, `children_machine`, `capacity`.
   - Synced across your Machines via Hub; Machine-only overrides live in `.lf/config.local.yaml`; repo defaults in `.lf/config.yaml`.

5. **`work_memory`** — Durable notes inherited root-to-leaf (`id`, `work_id`, `body`, `retired_at`, `created_at`, `updated_at`).

6. **`work_feed`** — Unified ordered timeline on a Work: steers, teammate tracker comments, agent reports.
   - `seq INTEGER PRIMARY KEY AUTOINCREMENT`, `id TEXT UNIQUE NOT NULL`, `work_id TEXT NOT NULL`, `kind TEXT NOT NULL` (`steer | comment | report`), `author_json TEXT NOT NULL`, `body TEXT NOT NULL`, `external_id TEXT`, `created_at INTEGER NOT NULL`
   - `INDEX(work_id, seq)`
   - Replaces `steers`, `steer_delivered`, `task_comments`, `task_comment_deliveries`.

7. **`work_claims`** — Append-only ownership log (`id`, `work_id`, `person_key`, `machine_id`, `kind`: `claim | release | move`, `at`). Replicated across your Machines so Machine A knows Machine B owns a Work.

### B. Machine-Local Work & Runtime State (`loopflow.db` — NEVER replicated on Hub)

8. **`workspaces`** (`WITHOUT ROWID`, `work_id PK`, `path UNIQUE`, `slug`, `branch`, `base_commit`, `stack_parent_work_id`, `updated_at`) — Local Git worktree placement acquired lazily on checkout/run.

9. **`work_runs`** (`WITHOUT ROWID`, `work_id PK`, `graph_name`, `compiled_json`, `cursor`, `auto`, `paused_at`, `active_proc_id`, `pending_complete`, `updated_at`) — Replaces `task_graphs`, `task_auto`, `task_pauses`, `task_completion_requests`.

10. **`work_pins`** (`WITHOUT ROWID`, `work_id PK`, `pinned_at`) — Local sidebar UI bookmarks.

11. **`sessions`** — Durable conversations (`id PK`, `work_id` write-once nullable, `role`: `primary | review | adhoc`, `interactive`, `title`, `provider`, `model`, `provider_thread_id`, `cwd`, `status`: `open | idle | closed`, `held_terminal_id`, `provider_proc_id`, `attachment_token`, `attached_proc_id`, `steer_cursor_seq`, `created_at`, `updated_at`, `closed_at`).
    - Pending steers for a Session = `SELECT * FROM work_feed WHERE work_id = ? AND seq > sessions.steer_cursor_seq`.

12. **`processes`** — Unified birth-validated OS process registry (`id PK`, `kind`: `command | provider | graph | holder`, `pid`, `os_started_at`, `parent_id`, `session_id`, `work_id`, `via_agent`, `meta_json`, `started_at`, `ended_at`, `exit_code`, `error`). Replaces `lf_processes`, `agent_processes`, `graph_processes`, `graph_process_steps`. Partial index `(kind) WHERE ended_at IS NULL`.

13. **`held_terminals`** (`id PK`, `holder_build`, `viewer_hold`, `created_at`, `ended_at`, `exit_code`).

14. **`machines`** (`id PK`, `name`, `is_local`, `person_key`, `ssh_route`, `last_seen`) + **`connector_state`** (`id PK`, `provider`, `kind`: `cursor | outbox | landing`, `work_id`, `scope_key`, `payload_json`, `retry_at`, `error`, `updated_at`) — Connector-private queue & cursors replacing `tracker_actions`, `task_changes`, `project_changes`, `pm_*`, `tracker_*`, `pr_landings`, `ci_incidents`.

### C. Separate History Store (`history.db`, separate write lock, deletable anytime)

- **`turns`** (`id`, `session_id`, `work_id`, `provider`, `model`, `input_tokens`, `output_tokens`, `cost_usd`, `started_at`, `ended_at`, `status`, `payload_path`). Large prompts/transcripts live as immutable files on disk.

### D. Machine Inheritance Rule
- `machine` setting inherits down the tree via `work_ancestors`.
- If unset on all ancestors, a child defaults to its parent's active `work_claims` Machine (falling back to `local_machine` only when the parent isn't claimed).
- `children_machine` (or `capacity`) on a parent overrides where descendants launch without moving the parent's own Session.

## 2. Core Rust Types & Connector Boundary
- Five core types: `Work`, `WorkLink`, `Session`, `OsProcess`, `trait Connector`.
- Core `Work` storage never imports Linear, Asana, GitHub, or Notion types.
- `Connector` translates inbound deltas into `Work`/`WorkLink`/`WorkFeed` mutations and drains its own `connector_state` outbox.

## 3. Unified API Surface (CLI = Server RPC = Desktop = Hub)
- `work.*` (`create`, `get`, `list`, `update`, `end`, `pin`, `link`, `unlink`, `links`, `memory.*`, `steer`, `checkout`, `run`, `pause`, `move`, `deliver`)
- `session.*` (`open`, `list`, `bind`, `history`, `usage`)
- `config.*` (`get`, `set`)
- `machine.*` (`list`, `status`)
- `sync.*` (`push`, `pull`, `watch`)
- `subscribe(Read)` — any read op subscribes by `(domain, revision)`.

## 4. Proposed 5-Stage Migration from LOO-1199
- **Stage 0:** Fix `named_matches` ended-name scan + add `work_links`/`work_settings`/`work_pins` to `query_plans::GROWING`, land `LOO-1199` (PR #2101).
- **Stage 1:** Unified `work.*` server RPCs + Desktop Vision D (`0af6af`) + `children_machine`/runtime parent-Machine fallback.
- **Stage 2:** Add `work_ancestors` closure table; drop `.lf/wave/` + `legacy_wave_imports` (`ee98b5`) + dual-writes to `waves`/`projects`; contract `tasks` → `work` and `task_graphs`/`task_auto`/`task_pauses`/`task_completion_requests` → `work_runs`.
- **Stage 3:** Externalize connector tables (`pm_*`, `tracker_*`, `task_prs`, `pr_landings`, `ci_incidents`, `tracker_actions`, `task_changes`, `project_changes`) into `work_links.meta_json` + `connector_state`.
- **Stage 4:** Collapse `steers`/`steer_delivered`/`task_comments` → `work_feed` + `sessions.steer_cursor_seq`, and collapse process tables → `processes`.
