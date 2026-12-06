# Step 4 Plan: Single Writer for Run, Session, Steers, Context, Checkpoint Move, and MachineState/ReadyList

## Outcome & demo

One machine-local single writer owns each execution domain on the target contract types (`loopflow-model::contract`) without dual-writable tables:
- **`ops/run` (`runs`, `run_steps`, `work_local`):** at most one live primary `Run` ("may advance the branch", held across checkpoints and recovery) per `Workspace`, frozen compiled Named and Ephemeral agent-authored Flows, typed stops (`checkpoint` | extensible `external_wait`) with atomic `(run_step_id, generation)` CAS answer+advance, and locked binary `open | closed` + Flow-defined checkpoint routing derived at read time (no `auto` in any new type; the legacy `task_auto` stand-in survives as one branch until Step 5).
- **`ops/session` (`agent_sessions`, `session_inputs`, `session_threads`):** one `(work_id?, workspace_id?)` loader replacing `ops/human_session*`, bind-once `work_id` enforced in SQL, resumable inputs kept in main DB (`session_inputs`, never disposable `history.db`), authoritative thread ownership in `session_threads` (`1 Session → N sequential threads`; never 2 Sessions claiming 1 thread), and `HarnessKind::ALL` live normalized transcript streaming (`session.transcript`).
- **Steers & Context:** `(work_id XOR session_id)` steers with cross-Machine `origin_id`, pre-claim `retracted_at`, `delivery_mode` (`immediate | after_turn`), and one resolver shared by reach preview, delivery, and aggregated receipts; one root→leaf `WorkContextWalk` uniting `prompt/` and `config/` with Workspace-owned `.lf/scratch`.
- **Checkpoint move (`ops/work_move.rs`, `work_moves`):** cross-harness move (including non-portable `agy`) fencing source writers, pushing branch + checked scratch manifest + pending Work steers + `open`/`pause` state + frozen Run/checkpoint + compact prior-step summary, settling source only on exact target `ArrivalReceipt` (lost-reply idempotent).
- **Served reads & subscriptions:** `machine.state` (`MachineState` / `WorkState`), Flow-driven `ready.list` (`ReadyList` / `ReadyItem`: `Checkpoint`, `LandingBlocked`, `QuotaLimit` — never Session turn completions), `run.get`, `session.get`, `steer.get`, `steer.preview`, `checkpoint.reply`, `steer.retract`, and `work.open`, wrapped in `Remote<T>` (`Unreachable` never collapses to `stopped`).

### Headless acceptance demo

Run one focused Rust integration test exercising the entire vertical slice end-to-end on two temporary stores (laptop + `mini-heart` fixture transport) with `history.db` deleted mid-test to prove resume independence:

```bash
cargo test -p loopflow --test step4_single_writer_e2e -- --nocapture
```

The test proves:
1. **Primary Run + Ephemeral Flow + Binary `open | closed` + CAS race:** Admit an ephemeral Flow (`implement` → `- checkpoint: review` → `verify`) onto a `Workspace`, verify a concurrent second primary Run admission fails with `conflict` (`ErrorCode::Conflict`) naming the active `run_id`, and confirm a checkpoint-free ephemeral Flow runs straight to `ended` without any `auto` flag. The same test first opens a store fixture migrated from today's schema holding one Task parked at a `breakpoint` (`task_graphs` + `graph_processes` rows) and answers it through `checkpoint.reply`: live Runs survive the migration.
2. **Ancestor vs human routing:** Hit `- checkpoint: review` while the child Work is `closed` under an `open` parent → the derived addressee is the parent's `Session` (`Checkpoint.addressee`), the parent gets one notice steer, and the checkpoint stays off `ready.list`. Flip child `open` (`work.open`, one `work_local` write and nothing else) → `WorkState.open` turns true, the same checkpoint appears in `ready.list` addressed to the person, and a late reply from the parent Session is refused with `conflict`. Race two `checkpoint.reply` calls on `(run_step_id, generation)` from two connections → exactly one receives `Accepted` and advances the Run cursor; the loser receives `AlreadyAnswered` naming the winning `(answered_at, answered_value, answered_from, answered_by)`.
3. **Session ownership & disposable history:** Capture an input on an unbound Session, delete `history.db`, bind `work_id` once (second bind fails in SQL), switch provider threads (`1 Session → 2 threads`), assert a second Session cannot claim either thread in `session_threads`, and read `session.transcript` across `HarnessKind::ALL`.
4. **Steer reach, retraction & move:** Preview reach on a subtree spanning two Machines, steer with one `origin_id`, retract a second unclaimed steer before claim, then run checkpoint move for an `agy` Work carrying pending steers + waiting checkpoint + scratch manifest + `open`/`pause` state + prior-step summary. Drop the arrival reply, retry the exact `move_id`, and verify the target returns the identical `ArrivalReceipt` with no duplicated Workspace/Run/Session/Steers and a fresh `agy` seed carrying the checkpoint summary.

## Source of truth & affected surfaces

| Fact | Canonical store / API | Consumers | Absent / error semantics |
|---|---|---|---|
| Primary & non-primary `Run`, frozen Flow | `runs`, `run_steps` via `ops/run` (`sqlite/runs.rs`) | `machine.state`, `ready.list`, `run.get`, `checkpoint.reply`, `ops/work_move`, legacy `lf task/graph` readers | No live primary → `primary_run: null`. Stale `(run_step_id, generation)` → `ErrorCode::Conflict` (no new `Stale` code); already answered → `AlreadyAnswered { answer }`. Dead carrier PID ≠ stopped (`Interrupted`). |
| Binary `open \| closed`, `pause`, `completion` | `work_local` via `ops/work` / `ops/run` (`sqlite/work_local.rs`) | `machine.state`, `ready.list` checkpoint router, `work.open`, `ops/work_move` | Missing row = `closed`, unpaused, no completion request. Flipping `open_at` never bumps `runs` or `sessions` revision domains. |
| `Session` lifecycle, bind-once `work_id`, `workspace_id` | `agent_sessions` via `ops/session` (`sqlite/sessions.rs`) | `session.get`, `session.list`, `session.transcript`, `machine.state`, `ops/run`, `ops/work_move`, `engine/steer` | Unbound → `work_id: null`. Second bind to a different `work_id` aborts in SQL (`Session work_id is bind-once`). Missing `history.db` degrades `Usage` fields to `null` (never `0`) and logs `RecordingGap`. |
| Resumable inputs | `session_inputs` (main DB) | `ops/session`, `ops/run`, `ops/work_move`, `transcript/page` | Survives deletion/lock of `history.db`. Absent capture → `NoConversation`. |
| Historical thread ownership | `session_threads` (new; `provider_session_accounts` stays on its LOO-928 leaving path, still read for account-home adoption) | `ops/session`, `provider_conversation`, `with_provider_context`, `transcript/page` | `(provider, provider_thread_id)` PK, `session_id NOT NULL` with a trigger forbidding reassignment, `started_at`. A thread nobody recorded has no row: resume by thread reports `NoConversation`, never guesses an owner. |
| `Steer` & delivery receipts | `steers`, `steer_delivered`, `steer_wake_reading` via `sqlite/steers.rs` + `engine/steer.rs` | `steer.preview`, `steer.get`, `steer.retract`, hooks, server wake loop, `ops/work_move` | Strictly `work_id XOR session_id`. `retract` succeeds only when `retracted_at IS NULL` and zero `steer_delivered` rows exist. Unreachable peer in subtree fan-out reports partial reach explicitly, never silent drop. |
| Work lineage context & config | Shared `WorkContextWalk` (`ops/context_walk.rs`) used by `prompt/` and `config/` | Prompt assembly, `config.explain`, `lf context`, `ops/run` | Walks `My Work → Org → Repo (.lf/config.yaml + MEMORY.md) → Area → Work`. `.lf/scratch` resolves strictly from Workspace checkout root (fallback `repo_root` for unbound/bare launches). Strict YAML parse on `.lf/config.yaml`; never mutates it. |
| Cross-Machine checkpoint move | `work_moves` via `ops/work_move.rs` (above `ops/work` + `ops/workspace`) | `lf task/work move`, `ops/session_move.rs`, `machine.state` | Unreachable target after `state='sent'` keeps source fenced/stopped (`sent, arrival unknown`). Lost reply retries the same `move_id` and gets the stored `ArrivalReceipt`. |
| `MachineState` & `ReadyList` | Derived projections in `ops/machine_state.rs` served via `lf/commands/read.rs` + `server/subscriptions.rs` | Desktop, Mobile, CLI (`--json` / `--subscribe`) | Unreachable peer → `Remote::Unreachable { observed_at }`, never `stopped`. `ReadyList` includes only unresolved `stop_kind='checkpoint'` whose derived addressee is the person (see Checkpoint addressee), blocked `pr_landings`, and exhausted `agent_limit_recoveries`; excludes `external_wait` and Session turn completions. |

### Sibling harness & launch-mode matrix (`HarnessKind::ALL`)

| Harness | `session_threads` | Live `session.transcript` (`HarnessKind::ALL`) | Checkpoint `move` | Chat (interactive) vs Work (headless) launch |
|---|---|---|---|---|
| `claude` | `(claude, thread_id) → session_id` | JSONL file tail + chunk paging; never resizes PTY | Portable files (`MovedSessionHistory::PortableFiles`) + log fallback if unreadable on target | Interactive uses inbox/socket/PTY wake + `delivery_mode` (`immediate` vs `after_turn`); headless streams through `lf` process boundary. |
| `codex` | `(codex, thread_id) → session_id` | Rollout JSONL tail + chunk paging; never resizes PTY | Portable files + log fallback | Interactive uses app-server / native turn hooks (`yielded` gates `after_turn`); headless streams through `lf`. |
| `opencode` | `(opencode, thread_id) → session_id` | Provider store/file reader + chunk paging | Portable files + log fallback | Same `interactive` flag separation; `SessionStatus.availability` stays off `ReadyList`. |
| `agy` | `(agy, thread_id) → session_id` | Live transcript reader via agy store/socket without PTY resize | **Checkpoint seed (`MovedSessionHistory::CheckpointSeed`)** — fresh provider conversation on target seeded with checkpoint summary + conversation log (never bails on missing transcript file) | Interactive requires `open_tools == 0` when `yielded == 1` before idle wake or `after_turn` steer delivery. |
| `lfharness` | `(lfharness, thread_id) → session_id` | Fixture/harness transcript reader | Portable files or checkpoint seed | Used in deterministic conformance tests across both interactive and headless modes. |

## Legacy cutover (one writer per fact)

A target table added beside a legacy table is two stores for one fact unless the legacy writer stops in the same change. Every pair below backfills in the migration and moves every production writer and reader in this PR; the legacy table then carries `-- leaving: <table> LOO-1274` and nothing writes it. The live laptop store holds 1,023 `task_graphs` rows (52 on open Tasks) and 10 unended `graph_processes`, so the backfill is exercised against a real store copy, not only a fresh database.

| Target | Legacy source | Backfill | Writers and readers that move in this change |
|---|---|---|---|
| `runs`, `run_steps` | `task_graphs` (cursor, `run_id`, `breakpoint`), `graph_processes` (`compiled`, carrier PID), `graph_process_steps` | Every Run on an open Task, including one waiting at a `breakpoint` (becomes an unanswered `checkpoint` stop, generation 1) and ended Runs that `lf task status` or trace still reads | `sqlite/{run_admission,task_work,graph_inventory,processes,task_started,task_details,retention,selections,children}.rs`, `graph_process.rs`, `engine/steer.rs`, `harness/{exit,task_updates}.rs`, `server/wake.rs`, `lf/navigation.rs` |
| `work_local` | `work_pins`, `task_pauses`, `task_completion_requests` | One sparse row per Work with any of the three | `sqlite/{task_pause,work_tree,wave_definitions,children,task_content}.rs`, `lf/commands/waves.rs` |
| `work_moves` | `task_moves` | In-flight moves only (`state` not settled) | `sqlite/task_moves.rs`, `ops/human_session/moves*.rs`, `ops/session_move.rs::move_task` |
| `session_inputs` | `session_events` where `kind='captured'` | Every capture a live Session can still resume | `sqlite/{session_events,sessions,session_recovery}.rs` capture paths |
| `steers.work_id` | `steers.task_id` / `wave_id` / `project_id` / `repo` (13,806 Task, 2 Wave, 1 Project, 768 Session rows on the laptop) | All rows; the old columns are marked leaving | `sqlite/steers.rs`, `engine/steer.rs` |
| `session_threads` | `session_events` captures, `agent_sessions.provider_thread` | See migration item | `ops/session`, `provider_conversation` |

**`task_auto` keeps its writer until Step 5.** Auto is on for 448 of the 475 Tasks in the laptop store and is how `lf -b task run` and Auto-Ship get past interactive steps today. Until Step 5 ships checkpoint-free Flows and retires `lf task auto`, `ops/run` reads `task_auto` in exactly one place: when a stop parks and `task_auto.state = 'on'`, the legacy stand-in answers it through the same `(run_step_id, generation)` CAS, recorded with `answered_by` naming the stand-in. No contract type, `work_local` column, or new RPC mentions auto, and that one branch is what Step 5 deletes.

## Checkpoint addressee and answer (derived, on the wire)

**The addressee is a function, not a column.** `checkpoint_addressee(work lineage, work_local.open_at, live Sessions)` returns `Person` or `Session(id)`: the Work is `open` → `Person`; else the nearest `open` ancestor that has a live Session on this Machine → that Session; else `Person`. `ready.list`, `machine.state`, the notice loop, and reply authorization all call it inside their own snapshot. Nothing stores the result, so opening or closing a Work, reparenting, or an ancestor Session ending needs no fan-out write to `run_steps`, and `work.open` stays a `planning`-only bump as the revision rule already requires.

- **Notice:** when the addressee of an unanswered checkpoint is a Session with no notice yet, the wake loop inserts one steer with `(source, revision) = ("checkpoint:<run_step_id>", generation)`; steer uniqueness makes it once-only. A change of addressee to another Session sends that Session its own notice.
- **Who may answer:** a person may always answer. A Session's `checkpoint.reply` is accepted only while it is the derived addressee in the answering transaction; otherwise `conflict`, which is what stops a parent talking over a child the person just opened.
- **`open` is this Machine's fact.** `work.open` addresses the Machine holding the Work's Run through the existing forwarding, and checkpoint move carries it. An `open` ancestor whose Session lives on another Machine is not visible here, so the checkpoint goes to the person: it errs toward asking.
- **What an answer is:** a `- checkpoint:` step may declare `options:` (`value` + `label`); without them the only option is `continue`, and `question` is the step name. `value` must be a declared option or free text; it is recorded on the step and handed to the next step's prompt as the checkpoint answer. It never selects an `xor:` branch in Step 4.

**Contract additions (the #2104 fixtures change; nothing produces these types yet, Swift mirrors and `tests/fixtures/dto/` move in the same commit):**
- `WorkState.open: bool`: no frozen type carries `open`, and the sidebar and `work.open` have nothing to read back without it.
- `Checkpoint.addressee`: `{kind: person}` or `{kind: session, session_id}`, so a client can tell "parked for you" from "with the parent".
- `CheckpointAnswer.answered_by` and `Checkpoint.answered_by` (required-nullable on `Checkpoint`): the existing `Person | Integration | Session` author shape, beside `answered_from: MachineId`. A Machine id alone cannot say whether the person, the parent Session, or the legacy stand-in answered.

## Boundaries & security

- **Query-plan & write bounds:** Every hot read (`machine.state`, `ready.list`, `run.get`, `session.get`, `steer.preview`, `claim_steers`, `admit_primary_run`, `answer_checkpoint`) must have zero `SCAN` on any table in `query_plans::GROWING` (extended with `runs`, `run_steps`, `session_inputs`, `session_threads`, `work_local`, `work_moves`) both unanalyzed and under `MEASURED` `sqlite_stat1`, and pass `assert_no_empty_writes`.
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
  - Remove produced Step 4 contract types (`Checkpoint`, `CheckpointAnswer`, `CheckpointOption`, `CheckpointReplyRequest`, `CheckpointReplyResult`, `FlowSource`, `MachineState`, `ReadyItem`, `ReadyItemKind`, `ReadyList`, `Run`, `RunStatus`, `RunStep`, `RunStepState`, `Session`, `SessionStatus`, `Steer`, `SteerTarget`, `Usage`, `Viewers`, `WorkState`) from `UNPRODUCED_CONTRACTS`.

### Explicit exclusions (owned by Steps 5–6, not Step 4)
- No `git mv .lf/graphs .lf/flows`, no CLI verb rename (`lf work` / `lf ws` / `lf flow` / `lf run`), and no Desktop/iOS Swift UI cutover (Step 5).
- No dropping of legacy tables (`task_graphs`, `task_pauses`, `task_completion_requests`, `work_pins`, `task_moves`, `session_events`, `graph_processes`, `graph_process_steps`): each stops being written in this change and is marked `-- leaving: ... LOO-1274` (see Legacy cutover); physical drops happen in Step 6. `task_auto` is the one exception and keeps its writer until Step 5.
- Untouched rails: `loopflow-terminal`, `transport/`, `loopflow-harness` core launchers (beyond any transcript reader gap found across `HarnessKind::ALL`), `provider_auth/`, `machine/`, `installation.rs`, and `ops/tracker.rs::Tracker` concrete enum.

## Passes

- **Implemented `7158edc199`:** `work_local` backfills and owns pin/open, pause and completion. Existing CLI consumers use it. Migration replay, revision isolation, leaving guard and indexed pause reads passed. Next cut over the Run and step lifecycles in the same migration.

### Pass 1 — Schema migration + Single writer `ops/run` (`runs`, `run_steps`, `work_local`, typed stop CAS, ephemeral Flows, binary `open | closed`)
*Proves the plan wrong first: migration replay, revision triggers, leaving-guard retraction, primary-Run uniqueness, and concurrent CAS races.*
1. Extend the existing `rust/loopflow-storage/src/migrations/single_writer_run_session_steer_move.sql` as each writer cuts over:
   - Add `runs` (with unique live primary partial indexes on `workspace_id` and unplaced `work_id`), `run_steps` (with `session_id`, typed stop columns including `stop_kind IN ('checkpoint','external_wait')`, `stop_generation`, `answered_*` (no stored addressee column), and partial index `run_steps_open_stops`), `work_moves` (keyed by `move_id`, `packet_json`, `arrival_receipt_json`), and `session_inputs` (backfilled from `session_events` where `kind='captured'`).
   - Evolve `agent_sessions` (`workspace_id`, `routed_agent`, `actual_agent`, `fallback_reason`; replace `validate_conversation_ancestry_update` so `work_id` is bind-once for any `Work` node).
   - Add `session_threads(provider, provider_thread_id, session_id NOT NULL, started_at)` with a trigger forbidding reassignment, backfilled from `session_events` captures and `agent_sessions.provider_thread`. The laptop store holds 2 threads captured by more than one Session: the migration gives each to its earliest Session and the migration test pins that rule. `provider_session_accounts` is untouched and keeps its LOO-928 mark.
   - Evolve `steers` with `work_id`, `origin_id`, `retracted_at`, `delivery_mode` (`immediate | after_turn`), backfilled to `work_id XOR session_id` with partial indexes.
   - Add `runs` domain to `store_revisions` + 3 triggers per new table; keep the existing `work_local` triggers in `planning`.
   - Bump `history.db` v4→v5 adding `routed_agent`, `actual_agent`, `fallback_reason`, `workspace_id` to `turns`.
2. Implement `rust/loopflow-storage/src/sqlite/runs.rs`:
   - Primary Run admission (reusing Step 1's `creation_receipts` idempotency, writing to `runs` + `run_steps`), non-primary Run admission, ephemeral Flow freezing (`FlowSource::Ephemeral`), step lifecycle, typed stop parking, and atomic `(run_step_id, generation)` CAS answer+advance.
3. Extend `graph/` parser/compiler to accept `- checkpoint:` syntax alongside `- breakpoint:` and compile ephemeral Flows from inline YAML/JSON or `.lf/scratch/flow.yaml`.
4. Implement `ops/run` single writer with locked binary `open | closed` + Flow-defined checkpoint routing through the one derived `checkpoint_addressee` function (see Checkpoint addressee): `open` → person; `closed` under `open` ancestor with a Session → that Session, told by one notice steer; otherwise → person. Checkpoint-free Flows run hands-off. The legacy stand-in stays as one branch keyed on `task_auto` until Step 5 (see Legacy cutover).
5. Delete `ops/task_execution.rs` and `ops/wave_lifecycle.rs` (+ `recovery.rs`), updating callers to `ops/run`, `ops/work`, `ops/linear`, and `work/wave/bootstrap`.
6. Repoint every production writer and reader of `task_graphs`, `graph_processes`, and `graph_process_steps` onto `sqlite/runs.rs`. Start with `sqlite/{run_admission,task_work,graph_inventory}.rs` and `ops/run/admission.rs`: a parked cursor and its execution attempts are distinct, and `agent_limit_recoveries.lf_process_id` still references `graph_process_steps`. Repoint that foreign key to the new step identity during cutover so quota recovery never needs an old step write.
7. Serve the Run slice now, not in Pass 4: `ops/machine_state.rs` (`machine.state`, `ready.list`), `run.get`, `checkpoint.reply`, and `work.open`, with the contract additions under Checkpoint addressee. Demo steps 1–2 pass at the end of this pass.
8. **Verify:** migration replay (including the parked-Task fixture) + `leaving_guard` + `store_revisions` tests + multi-connection primary-Run race & dual-answer CAS race tests + `lf task run` on a fixture Task leaves zero new rows in the legacy tables.

### Pass 2 — Single writer `ops/session`, durable `session_inputs`, authoritative `session_threads`, and `HarnessKind::ALL` transcript streaming
1. Collapse `ops/human_session*` into `rust/loopflow-execution/src/ops/session/` with one `(work_id: Option<WorkId>, workspace_id: Option<WorkspaceId>)` loader, bind-once conditional SQL update (`WHERE id=?1 AND task_id IS NULL`), and `contract::Session` / `SessionStatus` / `Viewers` / `Usage` projection.
2. Route all capture persistence and resume lookups (`input_provider_session`, `record_answered_turn_end`, `resume_input`) through main-DB `session_inputs`; record `routed_agent`, `actual_agent`, `fallback_reason`, and `workspace_id` on `agent_sessions` and `history.turns`.
3. Wire atomic `session_threads` thread registration into `with_provider_context`, `record_session_agent_session`, and `provider_conversation::select` (`1 Session → N sequential threads`; concurrent adoption race rejects a second Session).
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

### Pass 4 — Remaining served reads (`session.get`, `steer.*`), cross-Machine `Remote<T>`, and architecture/query-plan gates
1. Extend `rust/loopflow-execution/src/ops/machine_state.rs` (started in Pass 1) with Sessions and peers, producing `contract::MachineState`, `contract::WorkState`, and strictly Flow-driven `contract::ReadyList` (`Checkpoint` whose derived addressee is the person, blocked `Landing`, exhausted `QuotaLimit` — never Session turn completions) in pinned SQLite snapshots, wrapped in `Remote<T>` for peer reads (`Unreachable` ≠ `stopped`).
2. Wire new served `Read` and `Write` variants in `rust/loopflow/src/lf/commands/{read,write}.rs` and `rust/loopflow/src/server/subscriptions.rs`:
   - Reads & subscriptions: `machine.state`, `ready.list`, `run.get`, `session.get`, `steer.get`, `steer.preview`.
   - Writes: `checkpoint.reply`, `steer.retract`, `work.open`.
   - Extend `read_stream::Watch` so `machine.state` and `ready.list` wake on `runs`/`workspaces`/`planning`/`sessions` transitions without polling.
3. Update `rust/loopflow-storage/SCHEMA.md` (`uv run python scripts/schema_page.py`), `docs/dev/reference.md`, `tests/fixtures/dto/server_schema.json`, `rust/loopflow-storage/src/query_plans.rs` (new `GROWING` tables + hot-path assertions unanalyzed and under `MEASURED` `sqlite_stat1`), and `scripts/check_architecture.py` (single-writer guards for `runs`/`run_steps`/`work_moves`/`sessions`, updated `UNPRODUCED_CONTRACTS` and `LEAVING_REFERENCES`).
4. Add and run the end-to-end headless acceptance test (`step4_single_writer_e2e`) plus `check_architecture.py --behavioral`, `check_migrations.py`, `check_repo_rules.py`, and focused crate test suites.

## Docs

Edited in place before implementation (`docs/dev/reference.md` and `rust/loopflow-storage/SCHEMA.md` stay in Pass 4 so `check_architecture.py` stays green until the new tables and writers exist):
- `docs/orchestration.md` — `- checkpoint:` syntax and options, `open | closed` checkpoint addressee routing, atomic `(run_step_id, generation)` replies, ephemeral Flows, primary Run reservation, checkpoint-free Flows vs `auto`.
- `docs/sessions.md` — disposable `history.db` vs main-DB resumable inputs, `1 Session → N sequential threads` ownership, `delivery_mode` (`immediate | after_turn`), `steer.preview` and `steer.retract`, bind-once `work_id`.
- `docs/work.md` — bind-once `lf session bind` rule, binary `open | closed` parent-child checkpoint routing.
- `docs/ops.md` — cross-harness checkpoint move (including `agy` seed, checked `.lf/scratch/` bounds, arrival-receipt settlement and lost-reply retry).
- `docs/server.md` — served execution reads/writes (`machine.state`, `ready.list`, `run.get`, `session.get`, `steer.get`, `steer.preview`, `checkpoint.reply`, `steer.retract`, `work.open`), `Remote<T>`, and revision isolation.
- `docs/telemetry.md` — `HarnessKind::ALL` live transcript streaming without PTY resize, `history.db` turn routing columns and resume independence.
- `docs/config.md` — unified root-to-leaf `WorkContextWalk` and Workspace-rooted `.lf/scratch/`.
- `docs/glossary.md` — `Checkpoint` entry beside `Breakpoint`.

### Open questions from doc writing
1. **Ephemeral Flow invocation surface in Step 4:** `RunAdmitRequest` currently takes only `graph: Option<String>`. Before Step 5 adds `lf flow` / `lf run`, how should a caller admit an ephemeral Flow from `.lf/scratch/flow.yaml` or inline YAML/JSON — via an additional field on `RunAdmitRequest` / `run.admit`, via passing a path or inline spec in `graph`, or only through the internal `ops/run` API until Step 5?
2. **`- checkpoint:` YAML `question:` field:** `docs/orchestration.md` documents the nested mapping form matching `- step:` and `- xor:` (`- checkpoint: { name, question?, options: [{ value, label }] }`, with `question` defaulting to `name`). Should YAML accept an optional `question:` key, or should `Checkpoint.question` always equal the step name in Step 4?

## Pass 2 (Step 4 Run cutover)
Committed: runs/run_steps/run_attempts cutover for admission, task_work, graph_inventory, processes; migrated parked Run answered once (storage test). Finding: `UPDATE ... FROM workspaces JOIN tasks` trips the leaving guard on tasks.worktree; join dropped. Remaining: Session/session_inputs/threads writer, steers, work_move, step4_single_writer_e2e demo test.

## Pass 3 (Step 4)
Committed guard removal. Focused loopflow-execution tests for ops::run, ops::run::admission, steer, harness::exit pass (41). Remaining: Session writer (session_inputs, session_threads, bind-once), steer origin/retraction, work_move, step4_single_writer_e2e; CLI admission test not run.

## Pass 4 (Step 4)
Committed session_threads (table, backfill to earliest Session, SQL claim/register triggers, migration test); storage sqlite:: + execution human_session tests pass. Remaining: session_inputs (+ bind-once work_id, resume with history.db deleted, HarnessKind::ALL transcript test), delete ops/human_session*, steer origin/retraction/delivery_mode, work_move, served reads/writes, step4_single_writer_e2e.

## Pass 5 (Step 4) — finding only, no code
Bind-once Session `work_id` already holds in SQL: `validate_conversation_ancestry_update` (unify_work_tree.sql:693) aborts with "Session Task binding is permanent", so no new trigger is needed; the contract rename can ride along. `session_inputs` is the real cut: `session_events kind='captured'` is read by transcript/answer.rs:336,357, store/sessions/history_tests, membership_lifecycle_tests, query_plans.rs:855, and `agent_sessions.current_capture` triggers (process_rows_on_owners.sql:954-957, 1066-1068). Move table + backfill + those consumers in one commit (no dual write); start from answer.rs and `current_capture`.

## Pass 6 (Step 4) — session_inputs cutover
Committed `3caedda596`: `session_inputs` owns captures (rename carries `current_capture` FK; events rebuilt; peer copies keyed `input:<seq>`); migration + history.db-deleted resume tests; storage lib 497/503 + touched execution tests pass. Finding: `run_owners_carry_their_process_lifecycle_after_upgrade` and `unify_work_tree_reads_released_task_writes_after_upgrade` fail on released writes into `graph_process_steps`/`task_completion_requests` not reaching runs/work_local (earlier passes; not re-checked at HEAD). `rust/loopflow/tests` SQL edits uncompiled here (CI). Next: delete `ops/human_session*` into `ops/session`, then steers (origin_id/retracted_at/delivery_mode), work_move, served reads, step4_single_writer_e2e.

## Pass 7 (Step 4) — stale upgrade tests
Retargeted `run_owners_carry_their_process_lifecycle_after_upgrade` to stop before this migration, dropped released completion writes from `unify_work_tree_reads_released_task_writes_after_upgrade`, added `run_steps_settle_from_a_released_runners_process_end` (questions.md 13). Next: fold `ops/human_session*` into `ops/session/`, then steers (origin_id/retracted_at/delivery_mode), work_move, served reads, step4_single_writer_e2e.

## Pass 8 (Step 4) — ops/session
Folded `ops/human_session*` into `ops/session/` (all callers, test support, log-target fixture) and one `locate` prelude for `existing_connection`/`select_connection` (questions.md 14). ops::session + adoption tests pass; loopflow and loopflow-execution `--tests` compile. Next: steers `origin_id`/`retracted_at`/`delivery_mode` (`sqlite/steers.rs`, `engine/steer.rs`), then `ops/work_move.rs` (absorbs `ops/session/moves*`), served reads/writes, `step4_single_writer_e2e`.

## Pass 9 (Step 4) — steer retraction + delivery_mode
Committed: `steers.retracted_at` / `delivery_mode` with SQL triggers (no retraction after a claim, no claim after a retraction), `applicable` drops retracted steers, mid-turn hook claims skip `after_turn`, `SqliteStore::retract_steer`, `lf steer --after-turn` (questions.md 15–17; `origin_id` deferred). `sqlite::steers` (27) and `query_plans` (21) pass. Not yet checked: `cargo check --tests` for loopflow-execution/loopflow after the 65 mechanical caller edits; storage `migration` tests pass (159). Next: run those checks, then `ops/work_move.rs`, served reads/writes (`steer.retract`, `session.steer` delivery field + wire fixture), `step4_single_writer_e2e`.

## Pass 10 (Step 4) — served steer delivery + retraction
`63f2458824` fixed the one compile break pass 9 left (`lf steer` parse test missing `after_turn`); loopflow + loopflow-execution `--tests` now compile. `6f0198ec6f`: served `session.steer` requires `delivery` (`immediate | after_turn`, forwarded to the Task's Machine with the cloned write; Desktop and page runtime send `immediate`), new served `steer.retract {directory, steer}` → `SteerRetraction` (`outcome: retracted | already_retracted | claimed`, NotFound when not saved here), wire fixtures + regenerated `server_schema.json`; `server::schema` (10) and `lf::commands::write` tests pass. Swift tests not run here (CI). Next: `ops/work_move.rs` (absorb `ops/session/moves*`, `work_moves` table), then `step4_single_writer_e2e`.

## Pass 11 (Step 4) — work_moves + exact arrival receipts
`5ac778e482`: `work_moves` + `MoveId` + `ArrivalReceipt` (questions.md 19–20). Its unrun tests now pass (migration, query_plans, execution move tests).

## Pass 12 (Step 4) — ops/work_move + packet fields
`f2e512a383` fixture pins `move_id`; `06ced1b61e` moves `ops/session_move.rs` → `ops/work_move.rs` and `ops/session/moves.rs` → `ops/work_move/packet.rs` (`moves_bulk.rs`, the per-Session agent switch, stays in `ops/session`); `88df68b5e9` carries `open_at` and unread person Task steers (`PendingSteer`, saved once by `(source, revision)`) in `MovedTask`. Frozen Run/checkpoint already travel as `graph: TaskGraphRecord` (breakpoint arrival + cursor → `place_moved_task_graph` → `runs`), and the `agy` seed already exists (`readable()` false → `continue_from` log seed). Passed: storage `sqlite::steers` (28), execution `ops::work_move` + `store::task_move`, `integration machine_commands::task_move_carries_ownership_graph_and_session` (now asserts open + steer arrive). Finding: `machine.state`, `ready.list`, `run.get`, `checkpoint.reply`, `work.open` are not served yet (Pass 1 item 7 never landed), and demo steps 1–2 need them. Next: serve those over `rust/loopflow/src/lf/commands/{read,write}.rs` from `ops/run` + a new `ops/machine_state.rs` with wire fixtures, then write `rust/loopflow/tests/step4_single_writer_e2e.rs`.

## Pass 13 (Step 4) — served checkpoint.reply + work.open
Served `checkpoint.reply` runs `ops/run/checkpoint.rs` (prepare outside the lock → `answer_checkpoint` CAS) through hidden `lf task reply`, which carries the winner's Run. Served `work.open` answers `open_at`. Wire fixtures, `server_schema.json` and docs/server.md are updated. `rust/loopflow/tests/step4_single_writer_e2e.rs` races two served replies: one `accepted`, one `already_answered` with the same answer. It also checks that a stale generation gets `conflict`, a decision at a checkpoint that closes no loop gets `invalid`, a late reply gets the winner, and `work.open` round-trips (questions.md 22). Next: `ops/machine_state.rs` with derived `checkpoint_addressee` (open → person; closed under open ancestor with a Session → that Session plus one notice steer), served `machine.state`/`ready.list`/`run.get`, and the parent-Session `conflict` on `checkpoint.reply`. Then extend the e2e test with demo step 1 (migrated parked fixture, ephemeral Flow) and step 2 routing.

## Pass 14 (Step 4) — derived addressee + served ready.list
`f0a2cc1fbc`: `Checkpoint.addressee` + `WorkState.open` in contract/Swift/fixtures; `sqlite/runs.rs` `waiting_checkpoints()` + `addressee_in` (questions.md 23); `ops/machine_state.rs::ready_list`; served `ready.list` = `lf machine ready --json` with wire fixtures + schema. Passed: storage `sqlite::runs` (routing test: person → open parent's Session → person once child opens; migrated parked Task reads as waiting for the person; zero growing scans), model `contract::` (16), `server::schema` (10), `step4_single_writer_e2e` (reads ready.list before/after the race), architecture + repo rules. Deferred to CI: Swift tests, full `served_reads` (now compares `ready.list`; `without_clock` strips integer `observed_at` too). Next: `machine.state` (`WorkState` per Work with `open`, primary run, checkpoints) and `run.get` in `ops/machine_state.rs`; `checkpoint.reply` refuses a Session that is not the derived addressee (`conflict`) — needs a Session identity on the request/sender; one notice steer `("checkpoint:<run_step_id>", generation)` to the addressed Session; e2e demo step 2 routing (parent Session via `lf` CLI) and step 1 (ephemeral Flow, second-admission conflict).

## Pass 15 (Step 4) — served run.get
`d41080bd0e`: store `SqliteStore::run` (one savepoint: header, standing position + newest attempt, ordered steps) → `ops/machine_state::run_in` → `contract::Run`; `standing_state` shared with admission; `RecordedStop::checkpoint` shared with `ready.list`; `lf machine run <run_id> --json` = `run.get` with fixtures + schema (questions.md 24). Passed: e2e `step4_single_writer_e2e` (Run waits at `second`, `review` answered `continue`, unknown run → `not_found`), `server::schema` (10), storage `sqlite::runs` (2), architecture + repo rules. Deferred to CI: full `served_reads`, Swift. Finding: `machine.state` needs a per-Workspace projection (PR/landing/incident) that today only `admitted_workspace` builds (`run_admission.rs`), and `SessionStatus` from `ops::session` summaries (`session_state`, `session_availability`); empty lists would misreport. Next: factor a `workspace_facts_in(conn, workspace)` out of `admitted_workspace`, build `machine.state` (Works with a live Run, open state, or live Workspace; bounded by indexes) in `ops/machine_state.rs`, serve as `lf machine state --json`; then addressee `conflict` on `checkpoint.reply` (Session identity on the sender), the notice steer, and e2e demo steps 1–2.

## Pass 16 (Step 4) — served machine.state
`70634eccce`: store `machine_facts` (one savepoint: Work set by index search, per-Work open/standing/current step/live Workspaces, unowned Workspaces, waiting checkpoints) with `workspace_facts_in` shared by `admitted_workspace`; `ops/machine_state::machine_state` joins `session_summaries`; `lf machine state --json` = `machine.state` with fixtures + schema; MachineState/WorkState/SessionStatus produced (questions.md 25). Passed: storage `sqlite::machine_state` (zero growing scans), `run_admission`/`runs`/`workspaces`/`query_plans` (29), e2e `step4_single_writer_e2e` (closed → open → closed, primary Run waiting at `second`, checkpoint for the person, Workspace names the Run), `server::schema` (10), architecture + repo rules + migrations. Deferred to CI: full `served_reads`, Swift. Next: `checkpoint.reply` refuses a Session that is not the derived addressee (`conflict`; Session identity on the sender, `ops/run/checkpoint.rs`); one notice steer to the addressed Session; e2e demo step 2 routing via a parent Session and step 1 (ephemeral Flow, second-admission conflict).

