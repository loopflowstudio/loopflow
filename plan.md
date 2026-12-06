# Step 4 Plan: Single Writer for Run, Session, Steers, Context, Checkpoint Move, and MachineState/ReadyList

## Outcome & demo

One machine-local single writer owns each execution domain on the target contract types (`loopflow-model::contract`) without dual-writable tables:
- **`ops/run` (`runs`, `run_steps`, `work_local`):** at most one live primary `Run` ("may advance the branch", held across checkpoints and recovery) per `Workspace`, frozen compiled Named and Ephemeral agent-authored Flows, typed stops (`checkpoint` | extensible `external_wait`) with atomic `(run_step_id, generation)` CAS answer+advance, and locked binary `open | closed` + Flow-defined checkpoint routing (zero fake-human `auto` stand-ins).
- **`ops/session` (`agent_sessions`, `session_inputs`, `provider_session_accounts`):** one `(work_id?, workspace_id?)` loader replacing `ops/human_session*`, bind-once `work_id` enforced in SQL, resumable inputs kept in main DB (`session_inputs`, never disposable `history.db`), authoritative thread ownership in `provider_session_accounts` (`1 Session → N sequential threads`; never 2 Sessions claiming 1 thread), and `HarnessKind::ALL` live normalized transcript streaming (`session.transcript`).
- **Steers & Context:** `(work_id XOR session_id)` steers with cross-Machine `origin_id`, pre-claim `retracted_at`, `delivery_mode` (`immediate | after_turn`), and one resolver shared by reach preview, delivery, and aggregated receipts; one root→leaf `WorkContextWalk` uniting `prompt/` and `config/` with Workspace-owned `.lf/scratch`.
- **Checkpoint move (`ops/work_move.rs`, `work_moves`):** cross-harness move (including non-portable `agy`) fencing source writers, pushing branch + checked scratch manifest + pending Work steers + `open`/`pause` state + frozen Run/checkpoint + compact prior-step summary, settling source only on exact target `ArrivalReceipt` (lost-reply idempotent).
- **Served reads & subscriptions:** `machine.state` (`MachineState` / `WorkState`), Flow-driven `ready.list` (`ReadyList` / `ReadyItem`: `Checkpoint`, `LandingBlocked`, `QuotaLimit` — never Session turn completions), `run.get`, `session.get`, `steer.get`, `steer.preview`, `checkpoint.reply`, `steer.retract`, and `work.open`, wrapped in `Remote<T>` (`Unreachable` never collapses to `stopped`).

### Headless acceptance demo

Run one focused Rust integration test exercising the entire vertical slice end-to-end on two temporary stores (laptop + `mini-heart` fixture transport) with `history.db` deleted mid-test to prove resume independence:

```bash
cargo test -p loopflow --test step4_single_writer_e2e -- --nocapture
```

The test proves:
1. **Primary Run + Ephemeral Flow + Binary `open | closed` + CAS race:** Admit an ephemeral Flow (`implement` → `- checkpoint: review` → `verify`) onto a `Workspace`, verify a concurrent second primary Run admission fails with `Stale` naming the active `run_id`, and confirm a checkpoint-free ephemeral Flow runs straight to `ended` without any `auto` flag.
2. **Ancestor vs human routing:** Hit `- checkpoint: review` while the child Work is `closed` under an `open` parent → checkpoint routes to the parent's `Session` and stays off `ready.list`. Flip child `open` (`work.open`) → checkpoint appears in `ready.list` and `machine.state`. Race two `checkpoint.reply` calls on `(run_step_id, generation)` from two connections → exactly one receives `Accepted` and advances the Run cursor; the loser receives `AlreadyAnswered` naming the winning `(answered_at, answered_value, answered_from)`.
3. **Session ownership & disposable history:** Capture an input on an unbound Session, delete `history.db`, bind `work_id` once (second bind fails in SQL), switch provider threads (`1 Session → 2 threads`), assert a second Session cannot claim either thread in `provider_session_accounts`, and read `session.transcript` across `HarnessKind::ALL`.
4. **Steer reach, retraction & move:** Preview reach on a subtree spanning two Machines, steer with one `origin_id`, retract a second unclaimed steer before claim, then run checkpoint move for an `agy` Work carrying pending steers + waiting checkpoint + scratch manifest + `open`/`pause` state + prior-step summary. Drop the arrival reply, retry the exact `move_id`, and verify the target returns the identical `ArrivalReceipt` with no duplicated Workspace/Run/Session/Steers and a fresh `agy` seed carrying the checkpoint summary.

## Source of truth & affected surfaces

| Fact | Canonical store / API | Consumers | Absent / error semantics |
|---|---|---|---|
| Primary & non-primary `Run`, frozen Flow | `runs`, `run_steps` via `ops/run` (`sqlite/runs.rs`) | `machine.state`, `ready.list`, `run.get`, `checkpoint.reply`, `ops/work_move`, legacy `lf task/graph` readers | No live primary → `primary_run: null`. Stale `(run_step_id, generation)` → `Stale`; already answered → `AlreadyAnswered { answer }`. Dead carrier PID ≠ stopped (`Interrupted`). |
| Binary `open \| closed`, `pause`, `completion` | `work_local` via `ops/work` / `ops/run` (`sqlite/work_local.rs`) | `machine.state`, `ready.list` checkpoint router, `work.open`, `ops/work_move` | Missing row = `closed`, unpaused, no completion request. Flipping `open_at` never bumps `runs` or `sessions` revision domains. |
| `Session` lifecycle, bind-once `work_id`, `workspace_id` | `agent_sessions` via `ops/session` (`sqlite/sessions.rs`) | `session.get`, `session.list`, `session.transcript`, `machine.state`, `ops/run`, `ops/work_move`, `engine/steer` | Unbound → `work_id: null`. Second bind to a different `work_id` aborts in SQL (`Session work_id is bind-once`). Missing `history.db` degrades `Usage` fields to `null` (never `0`) and logs `RecordingGap`. |
| Resumable inputs | `session_inputs` (main DB) | `ops/session`, `ops/run`, `ops/work_move`, `transcript/page` | Survives deletion/lock of `history.db`. Absent capture → `NoConversation`. |
| Historical thread ownership | `provider_session_accounts` (`-- keeping: ... LOO-1274`) | `ops/session`, `provider_conversation`, `with_provider_context`, `transcript/page` | `(provider, provider_session_id)` PK with immutable `session_id` trigger; nullable `account_id` for native-home threads; `isolated` retained for LOO-928 adoption. |
| `Steer` & delivery receipts | `steers`, `steer_delivered`, `steer_wake_reading` via `sqlite/steers.rs` + `engine/steer.rs` | `steer.preview`, `steer.get`, `steer.retract`, hooks, server wake loop, `ops/work_move` | Strictly `work_id XOR session_id`. `retract` succeeds only when `retracted_at IS NULL` and zero `steer_delivered` rows exist. Unreachable peer in subtree fan-out reports partial reach explicitly, never silent drop. |
| Work lineage context & config | Shared `WorkContextWalk` (`ops/context_walk.rs`) used by `prompt/` and `config/` | Prompt assembly, `config.explain`, `lf context`, `ops/run` | Walks `My Work → Org → Repo (.lf/config.yaml + MEMORY.md) → Area → Work`. `.lf/scratch` resolves strictly from Workspace checkout root (fallback `repo_root` for unbound/bare launches). Strict YAML parse on `.lf/config.yaml`; never mutates it. |
| Cross-Machine checkpoint move | `work_moves` via `ops/work_move.rs` (above `ops/work` + `ops/workspace`) | `lf task/work move`, `ops/session_move.rs`, `machine.state` | Unreachable target after `state='sent'` keeps source fenced/stopped (`sent, arrival unknown`). Lost reply retries the same `move_id` and gets the stored `ArrivalReceipt`. |
| `MachineState` & `ReadyList` | Derived projections in `ops/machine_state.rs` served via `lf/commands/read.rs` + `server/subscriptions.rs` | Desktop, Mobile, CLI (`--json` / `--subscribe`) | Unreachable peer → `Remote::Unreachable { observed_at }`, never `stopped`. `ReadyList` includes only unresolved `stop_kind='checkpoint'` with `stop_target_session_id IS NULL`, blocked `pr_landings`, and exhausted `agent_limit_recoveries`; excludes `external_wait` and Session turn completions. |

### Sibling harness & launch-mode matrix (`HarnessKind::ALL`)

| Harness | `provider_session_accounts` | Live `session.transcript` (`HarnessKind::ALL`) | Checkpoint `move` | Chat (interactive) vs Work (headless) launch |
|---|---|---|---|---|
| `claude` | `(claude, thread_id) → session_id`, nullable `account_id` | JSONL file tail + chunk paging; never resizes PTY | Portable files (`MovedSessionHistory::PortableFiles`) + log fallback if unreadable on target | Interactive uses inbox/socket/PTY wake + `delivery_mode` (`immediate` vs `after_turn`); headless streams through `lf` process boundary. |
| `codex` | `(codex, thread_id) → session_id`, nullable `account_id` | Rollout JSONL tail + chunk paging; never resizes PTY | Portable files + log fallback | Interactive uses app-server / native turn hooks (`yielded` gates `after_turn`); headless streams through `lf`. |
| `opencode` | `(opencode, thread_id) → session_id`, nullable `account_id` | Provider store/file reader + chunk paging | Portable files + log fallback | Same `interactive` flag separation; `SessionStatus.availability` stays off `ReadyList`. |
| `agy` | `(agy, thread_id) → session_id`, nullable `account_id` | Live transcript reader via agy store/socket without PTY resize | **Checkpoint seed (`MovedSessionHistory::CheckpointSeed`)** — fresh provider conversation on target seeded with checkpoint summary + conversation log (never bails on missing transcript file) | Interactive requires `open_tools == 0` when `yielded == 1` before idle wake or `after_turn` steer delivery. |
| `lfharness` | `(lfharness, thread_id) → session_id` | Fixture/harness transcript reader | Portable files or checkpoint seed | Used in deterministic conformance tests across both interactive and headless modes. |

## Boundaries & security

- **Query-plan & write bounds:** Every hot read (`machine.state`, `ready.list`, `run.get`, `session.get`, `steer.preview`, `claim_steers`, `admit_primary_run`, `answer_checkpoint`) must have zero `SCAN` on any table in `query_plans::GROWING` (extended with `runs`, `run_steps`, `session_inputs`, `provider_session_accounts`, `work_local`, `work_moves`) both unanalyzed and under `MEASURED` `sqlite_stat1`, and pass `assert_no_empty_writes`.
- **Single commit boundaries (no DB write lock across I/O):**
  - Primary Run admission + receipt commits before worktree/process spawn.
  - `(run_step_id, generation)` CAS answer + Run cursor advance commits before spawning the next step.
  - `work_moves` persists `state='sent'` + immutable `packet_json` before SSH transfer; target commits single admission + `ArrivalReceipt` before replying; source settles only on exact receipt.
  - Steer claim lease remains 15 s (`CLAIM_SECS`); retraction is atomic before claim only.
- **Scale & crash limits:**
  - Scratch transfer retains the 2,000-entry bound (`git::scratch::ENTRY_LIMIT`) and symlink rejection; `.lf/scratch` exclusion stays in `.git/info/exclude` (no new `.gitignore` or checkout path claims).
  - Transcript pages stay within `PAGE_BYTES` / `PAGE_ITEMS` with expired cursors returning `ErrorCode::Invalid("cursor_expired")`.
  - Ephemeral Flow compilation enforces identical recursion/step-count bounds as repo Flows and freezes `compiled_json` at admission so recovery never re-reads `.lf/scratch/flow.yaml`.
  - `history.db` stays on its own write lock and WAL; missing or locked `history.db` never blocks Run admission, checkpoint replies, Session resume, steers, or `machine.state`/`ready.list`.
- **Revision-domain isolation:** `work_local.open_at` updates bump `planning` only (never `runs` or `sessions`). `session_activity` heartbeats continue to bump `sessions` only on availability transitions. `runs`/`run_steps` mutations bump `runs` (and `ready.list` / `machine.state` subscribe to `runs` without polling, keeping stop-to-client delivery event-driven under ~5 s).
- **Security and privacy:**
  - **Auth & transport:** `machine.state`, `ready.list`, `checkpoint.reply`, `steer.retract`, and `work.open` travel through the existing authenticated server boundary (local loopback + Mobile/Tailscale ticket auth + SSH peer forwarding with explicit target Machine identity check). No new unauthenticated endpoints, no Modal/Daytona credential forwarding changes, no outbound telemetry, and no install/release publishing changes.
  - **Secrets & untrusted input:** `work_moves.packet_json`, `runs.compiled_json`, `MachineState`, `ReadyList`, and `history.db` never include provider tokens, Doppler secrets, or Hub-leaked local paths (guarded by `hub_serialization_never_leaks_machine_local_facts`). `CheckpointReplyRequest` validates `(run_step_id, generation)` and `value` strictly under `deny_unknown_fields`; `Checkpoint.page_path` stays confined to the owning Workspace's `.lf/scratch` via `checked_path` (no path traversal). Provider callbacks remain fenced by `(agent_process_id, capability)`.
  - **`lf security-review`:** Run before publishing the PR because Step 4 introduces served `checkpoint.reply`, ephemeral Flow compilation from scratch/wire input, and cross-Machine `work_moves` packets carrying scratch files and steers.

## What goes

### Deleted in this change
- `rust/loopflow-execution/src/ops/task_execution.rs` — superseded by `ops/run` (`ops/run/status.rs` + `ops/run/projection.rs`), with its unit tests migrated onto `ops/run`.
- `rust/loopflow-execution/src/ops/wave_lifecycle.rs` and `rust/loopflow-execution/src/ops/wave_lifecycle/recovery.rs` — Work add/rename/remove routes through `ops/work` + tracker sync; `AuthoredFiles`/`commit_authored` moves into its sole caller `ops/linear.rs`; `register_authored` moves into `work/wave/bootstrap.rs`.
- `rust/loopflow-execution/src/ops/human_session.rs` and superseded submodules (`primary.rs`, `workspace.rs`, `setup.rs`, `moves.rs`, `moves_bulk.rs`, `turns.rs`, `provider_conversation.rs`, `conversation_log.rs`, `resume_explanation.rs`, `tests.rs`) — replaced by the collapsed `ops/session/` + `ops/work_move.rs` (moving all live tests into `ops/session/tests.rs` and `ops/work_move/tests.rs`).
- Obsolete entries in `scripts/check_architecture.py`:
  - Remove `("provider_session_accounts", ...)` from `LEAVING_REFERENCES` and `leaving_guard::STILL_READ` (retracted via `-- keeping: provider_session_accounts LOO-1274`).
  - Remove produced Step 4 contract types (`Checkpoint`, `CheckpointAnswer`, `CheckpointOption`, `CheckpointReplyRequest`, `CheckpointReplyResult`, `FlowSource`, `MachineState`, `ReadyItem`, `ReadyItemKind`, `ReadyList`, `Run`, `RunStatus`, `RunStep`, `RunStepState`, `Session`, `SessionStatus`, `Steer`, `SteerTarget`, `Usage`, `Viewers`, `WorkState`) from `UNPRODUCED_CONTRACTS`.

### Explicit exclusions (owned by Steps 5–6, not Step 4)
- No `git mv .lf/graphs .lf/flows`, no CLI verb rename (`lf work` / `lf ws` / `lf flow` / `lf run`), and no Desktop/iOS Swift UI cutover (Step 5).
- No dropping of leaving tables (`task_graphs`, `task_pauses`, `task_completion_requests`, `work_pins`, `task_moves`, `task_auto`, `session_events`, `graph_processes`, `graph_process_steps`) — Step 4 marks superseded tables/columns `-- leaving: ... LOO-1274` only where every production reader/writer has moved; physical drops happen in Step 6's coordinated cutover.
- Untouched rails: `loopflow-terminal`, `transport/`, `loopflow-harness` core launchers (beyond any transcript reader gap found across `HarnessKind::ALL`), `provider_auth/`, `machine/`, `installation.rs`, and `ops/tracker.rs::Tracker` concrete enum.

## Passes

### Pass 1 — Schema migration + Single writer `ops/run` (`runs`, `run_steps`, `work_local`, typed stop CAS, ephemeral Flows, binary `open | closed`)
*Proves the plan wrong first: migration replay, revision triggers, leaving-guard retraction, primary-Run uniqueness, and concurrent CAS races.*
1. Generate one migration via `uv run python scripts/new_migration.py single_writer_run_session_steer_move`:
   - Add `runs` (with unique live primary partial indexes on `workspace_id` and unplaced `work_id`), `run_steps` (with `session_id`, typed stop columns including `stop_kind IN ('checkpoint','external_wait')`, `stop_target_session_id`, `stop_generation`, `answered_*`, and partial index `run_steps_open_stops`), `work_local` (`open_at`, `paused_*`, `completion_*`, backfilled from `work_pins`/`task_pauses`/`task_completion_requests`), `work_moves` (keyed by `move_id`, `packet_json`, `arrival_receipt_json`), and `session_inputs` (backfilled from `session_events` where `kind='captured'`).
   - Evolve `agent_sessions` (`workspace_id`, `routed_agent`, `actual_agent`, `fallback_reason`; replace `validate_conversation_ancestry_update` so `work_id` is bind-once for any `Work` node).
   - Retract leaving mark (`-- keeping: provider_session_accounts LOO-1274`) and rebuild `provider_session_accounts` with `session_id`, nullable `account_id`, `profile_id`, `isolated`, and immutability trigger forbidding reassignment to another `Session`.
   - Evolve `steers` with `work_id`, `origin_id`, `retracted_at`, `delivery_mode` (`immediate | after_turn`), backfilled to `work_id XOR session_id` with partial indexes.
   - Add `runs` domain to `store_revisions` + 3 triggers per new table; ensure `work_local.open_at` bumps `planning` only, never `runs` or `sessions`.
   - Bump `history.db` v4→v5 adding `routed_agent`, `actual_agent`, `fallback_reason`, `workspace_id` to `turns`.
2. Implement `rust/loopflow-storage/src/sqlite/runs.rs` and `work_local.rs`:
   - Primary Run admission (reusing Step 1's `creation_receipts` idempotency, writing to `runs` + `run_steps`), non-primary Run admission, ephemeral Flow freezing (`FlowSource::Ephemeral`), step lifecycle, typed stop parking, and atomic `(run_step_id, generation)` CAS answer+advance.
3. Extend `graph/` parser/compiler to accept `- checkpoint:` syntax alongside `- breakpoint:` and compile ephemeral Flows from inline YAML/JSON or `.lf/scratch/flow.yaml`.
4. Implement `ops/run` single writer with locked binary `open | closed` + Flow-defined checkpoint routing (`open` → human; `closed` under `open` ancestor → nearest `open` ancestor's Session + steer/notice carrying `(run_step_id, generation)` so parent answers via CAS; `closed` with no `open` ancestor → `ReadyList`; checkpoint-free Flows run hands-off with zero fake-human stand-ins).
5. Delete `ops/task_execution.rs` and `ops/wave_lifecycle.rs` (+ `recovery.rs`), updating callers to `ops/run`, `ops/work`, `ops/linear`, and `work/wave/bootstrap`.
6. **Verify:** migration replay + `leaving_guard` + `store_revisions` tests + multi-connection primary-Run race & dual-answer CAS race tests.

### Pass 2 — Single writer `ops/session`, durable `session_inputs`, authoritative `provider_session_accounts`, and `HarnessKind::ALL` transcript streaming
1. Collapse `ops/human_session*` into `rust/loopflow-execution/src/ops/session/` with one `(work_id: Option<WorkId>, workspace_id: Option<WorkspaceId>)` loader, bind-once conditional SQL update (`WHERE id=?1 AND task_id IS NULL`), and `contract::Session` / `SessionStatus` / `Viewers` / `Usage` projection.
2. Route all capture persistence and resume lookups (`input_provider_session`, `record_answered_turn_end`, `resume_input`) through main-DB `session_inputs`; record `routed_agent`, `actual_agent`, `fallback_reason`, and `workspace_id` on `agent_sessions` and `history.turns`.
3. Wire atomic `provider_session_accounts` thread registration into `with_provider_context`, `record_session_agent_session`, and `provider_conversation::select` (`1 Session → N sequential threads`; concurrent adoption race rejects a second Session).
4. Verify and fill any gaps in `transcript/page.rs` + `transcript/watch.rs` so live normalized transcript streaming works identically across `HarnessKind::ALL` (`claude`, `codex`, `opencode`, `agy`, `lfharness`) without resizing PTYs.
5. Delete `ops/human_session.rs` and superseded submodules; migrate callers and tests to `ops/session`.
6. **Verify:** `session` unit/concurrency tests, missing/locked `history.db` resume test, and `HarnessKind::ALL` transcript streaming conformance test.

### Pass 3 — Steers collapse, unified root→leaf `WorkContextWalk`, and cross-harness Checkpoint Move coordinator
1. Collapse `sqlite/steers.rs` and `engine/steer.rs` to `(work_id XOR session_id)` with `origin_id`, `retracted_at`, and `delivery_mode` (`immediate | after_turn` — `after_turn` steers hold until `yielded = 1` and `open_tools = 0`).
2. Extract one shared SQL eligibility resolver powering reach preview (`steer.preview`), hook/wake delivery, and aggregated `contract::Steer` receipts across cross-Machine subtree fan-out (`origin_id`).
3. Collapse `prompt/` and `config/` lineage gathering onto one shared `WorkContextWalk` (`My Work → ... → Repo (.lf/config.yaml + MEMORY.md) → ... → Work`), binding `.lf/scratch` explicitly to the Workspace checkout path (`workspace_root`).
4. Build `rust/loopflow-execution/src/ops/work_move.rs` (sibling of `ops/session_move.rs`, strictly above `ops/work` and `ops/workspace`) backed by `sqlite/work_moves.rs`:
   - Preflight → fence source writers → commit/push Workspace branches + checked scratch manifest + pending Work steers + `open`/`pause` state + frozen Run/waiting Checkpoint + compact prior-step summary + portable history or `CheckpointSeed` (for `agy`) → persist immutable `packet_json` → target single-admission `ArrivalReceipt` → settle source only on exact receipt (lost-reply idempotent).
5. **Verify:** steer reach-equals-delivery parity tests, pre/post-claim retraction tests, `after_turn` vs `immediate` delivery tests, `WorkContextWalk` precedence/scratch tests, and cross-harness move tests (including `agy` seed + lost-reply retry + unreachable target).

### Pass 4 — Server `MachineState` + Flow-driven `ReadyList` subscriptions, contract RPCs, and architecture/query-plan gates
1. Implement `rust/loopflow-execution/src/ops/machine_state.rs` producing `contract::MachineState`, `contract::WorkState`, and strictly Flow-driven `contract::ReadyList` (`Checkpoint` with `stop_target_session_id IS NULL`, blocked `Landing`, exhausted `QuotaLimit` — never Session turn completions) in pinned SQLite snapshots, wrapped in `Remote<T>` for peer reads (`Unreachable` ≠ `stopped`).
2. Wire new served `Read` and `Write` variants in `rust/loopflow/src/lf/commands/{read,write}.rs` and `rust/loopflow/src/server/subscriptions.rs`:
   - Reads & subscriptions: `machine.state`, `ready.list`, `run.get`, `session.get`, `steer.get`, `steer.preview`.
   - Writes: `checkpoint.reply`, `steer.retract`, `work.open`.
   - Extend `read_stream::Watch` so `machine.state` and `ready.list` wake on `runs`/`workspaces`/`planning`/`sessions` transitions without polling.
3. Update `rust/loopflow-storage/SCHEMA.md` (`uv run python scripts/schema_page.py`), `docs/dev/reference.md`, `tests/fixtures/dto/server_schema.json`, `rust/loopflow-storage/src/query_plans.rs` (new `GROWING` tables + hot-path assertions unanalyzed and under `MEASURED` `sqlite_stat1`), and `scripts/check_architecture.py` (single-writer guards for `runs`/`run_steps`/`work_moves`/`sessions`, updated `UNPRODUCED_CONTRACTS` and `LEAVING_REFERENCES`).
4. Add and run the end-to-end headless acceptance test (`step4_single_writer_e2e`) plus `check_architecture.py --behavioral`, `check_migrations.py`, `check_repo_rules.py`, and focused crate test suites.
