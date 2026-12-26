# Plan: Auto off means one thing: you take the interactive steps (LOO-1010)

## Outcome & demo

`auto: off` makes one promise instead of two: Loopflow stops standing in at checkpoints so a person takes them. Once a person explicitly takes the last checkpoint (`lf run`, `lf answer`, or `run.answer`), continuing the Run lands normally without requiring `lf work update <WORK> --auto on`.

Two safety holds stay intact:
1. If `auto: off` is set after a checkpoint was **stood in for** (by `auto: on`, `work.auto(true)` on a parked checkpoint, or `lf -b run`), landing still waits until `--auto on` or going back (`--from`) to take a checkpoint yourself.
2. If a Flow has **no checkpoint** before its merging step and `auto: off` is set, there is no checkpoint to go back to, so landing keeps waiting for `--auto on`.

In the same area:
- Config-sourced `auto: on` (`Starter::Config`) no longer outlives its config line: execution boundaries and config-aware detail reads reconcile/verify config-sourced rows without adding config I/O to SQL-only board projections.
- The 30-second `auto::running_graph` polling loop and dead `TaskRunStart::Live` variant are deleted.
- Unused `TaskExecutionSnapshot.outlook` leaves the wire (Swift already dropped `TaskExecutionSnapshot` in PR #2177; `SessionRecord.outlook` stays untouched).
- `lf task status` (`Not checked out on …`) and `lf work show` (`No live execution recorded here.`) auto output for unplaced Tasks gain direct test coverage.

### Headless acceptance check

Run the focused Rust suite covering both the new `auto: off` semantics and all existing `auto` invariants:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test work_graph_launch auto_ -- --nocapture < /dev/null
```

Concrete end-to-end slice proven by a new test (`auto_off_lands_after_person_takes_checkpoint_but_stops_after_stand_in`):
1. Flow `demo -> breakpoint: review -> echo -> cmd: land`.
2. Set `lf work update INF-123 --auto off`, run `lf run INF-123` -> parks at `review`.
3. Person continues with `lf run INF-123` -> runs `echo` AND runs `land` to `end` (no wait at `land`, `auto` remains `off`).
4. On a second run with `auto: on`, `demo` runs and auto stands in at `review`; while `echo` is held, person runs `lf work update INF-123 --auto off`; when `echo` finishes, the Run **waits at `land`** (does not merge).
5. On a Flow with no checkpoint (`proof -> cmd: land`) and `auto: off`, `lf run` and `lf -b run` still wait at `land`.

## Noun inventory

Prior art checked: LOO-968 (PR #1976) introduced `task_auto` and the dual `auto: off` rule; LOO-1096 (PR #2042) replaced interactive steps with explicit `ConcreteStep::Breakpoint` stops and added `from_review` in `initial_run` (which `stopped_landing` immediately undid); PR #2176 / #2177 retired legacy `lf task auto` / `TaskExecutionSnapshot` from Swift and made `work.auto` return `WorkAutoChange`.

| Noun | Disposition | Reason / target |
|---|---|---|
| `task_auto` (`Auto`, `AutoState::{On, Off}`) | **survives** | Canonical per-Work auto setting (`on`, `off`, or absent) with provenance (`Starter::Person`, `Starter::Session`, `Starter::Config`). No schema change. |
| `BreakpointTaker` (`Person \| StandIn`) + `ExecutionCursor::last_breakpoint` | **survives** (new field on existing type) | Distinct state `task_auto` alone cannot express: whether the last checkpoint on this cursor's path was taken explicitly by a person/conductor or stood in for by auto/`-b`. Travels inside `runs.run_start` and `MovedTask.graph` with zero new SQL tables. |
| `ExecutionCursor::stops_at_landing(auto)` | **survives** (new method on existing type) | Single predicate (`auto == Off && last_breakpoint != Some(Person)`) shared by `stopped_landing`, `initial_run`, `continue_run`, `ships_before_review`, and `TaskGraph::read`. |
| `from_review` guard in `ops::run::admission::initial_run` | **deleted** | Replaced by `start.cursor.stops_at_landing(auto)`; previously bypassed `initial_run` only for `RunningGraph::stopped_landing` to block immediately on the next line. |
| `auto::running_graph` + `GRAPH_REGISTERS` (30 s poll) | **deleted** | Only existed so `auto::on_before_run` -> `engine::task::auto_on` could fill `TaskRun::Running.graph_process`, whose sole caller (`commands::work::set_auto`) immediately discards `TaskRun`. |
| `TaskRunStart::Live` | **deleted** | Dead enum variant — never constructed anywhere in the workspace; only matched in `commands::graph::carry_placed_task`. |
| `auto::Settled::Running` fields (`task`, `run`, `merges`, `graph_process`) | **collapsed** into unit variant `Settled::Running` | `engine::task::auto_on` only needs to know whether a carrier is already live (`carrier_may_run`) or the Run ended; it returns `Result<()>` to `commands::work::set_auto`. |
| `TaskExecutionSnapshot.outlook` | **deleted** | Zero production readers in Rust or Swift (`TaskExecutionSnapshot` left Swift in PR #2177); `TaskExecutionSnapshot.reason` already carries the rendered outlook sentence. `SessionRecord.outlook` survives untouched. |
| `Starter::Config` write-once take-up snapshot | **collapsed** into reconciled config mark (`sync_configured_task_auto`) | Explicit `Person`/`Session` rows stay authoritative; `Config` rows are refreshed or cleared whenever config is resolved (`admit`, `continue_run`, `continue_at_breakpoint`) and verified read-only in `snapshot_here` and `ops::work::auto`. |
| `task_auto.sql` 0.16.0 withdrawal backfill (`task_ship_events`) | **survives** (untouched, migration-only) | Committed migration on `origin/main` is immutable (`check_migrations.py`), `task_ship_events` is marked `-- leaving → LOO-971`, and making `auto: off` land after person-taken checkpoints removes the behavioral discrepancy with an unset mark. |

No `swift/` UI changes are required (Desktop no longer has a Task auto toggle; Mobile's `TaskWorkspaceView` two-position `work.auto` bool now matches the unified two-behavior model; `TaskExecutionSnapshot` no longer exists in Swift). Therefore no `## Visual Intent` block is needed.

## Source of truth & affected surfaces

### 1. Last checkpoint taker & landing decision
- **Canonical record**: `ExecutionCursor.last_breakpoint: Option<BreakpointTaker>` serialized inside `runs.run_start` (SQLite) and `TaskGraphRecord.run_start` (`MovedTask` wire packet).
- **Writers**:
  - `GraphRunner::tick` (`rust/loopflow-execution/src/graph/runner.rs`): when `executor.continue_at_breakpoint` returns `Ok(true)`, sets `cursor.last_breakpoint = Some(BreakpointTaker::StandIn)` before `settle_step`.
  - `ExecutionCursor::continue_from_breakpoint` (`rust/loopflow-execution/src/graph/runner.rs`): takes `taker: BreakpointTaker`. Sets `next.last_breakpoint = None` if `verdict.decision == GraphDecision::Iterate` (looping back to redo work does not approve landing), else `Some(taker)`.
  - Callers of `continue_from_breakpoint`:
    - `ops::run::checkpoint::prepare` (`run.answer` / `lf answer`): passes `BreakpointTaker::Person`.
    - `ops::run::legacy::continue_run` (`lf run` / `run.continue` / `work.auto(true)`): passes `BreakpointTaker::StandIn` when `mode.runs_through() || auto == Some(AutoState::On)`, else `BreakpointTaker::Person`.
    - `ops::task::select_task_run_at` (called by `admit`, `continue_run`, `checkpoint::prepare`, and explain): accept `taker: BreakpointTaker` (or set via `TaskProcessOptions`/parameter).
  - `--from <step>` jumps and fresh `Start`: create a fresh `ExecutionCursor` with `last_breakpoint: None`.
  - Standalone Runs (`task_run.is_none()`): `stopped_landing` returns `Ok(None)`; unaffected.
- **Readers** (all route through `ExecutionCursor::stops_at_landing(auto)`):
  - `RunningGraph::stopped_landing` (`rust/loopflow/src/lf/commands/graph.rs`)
  - `ops::run::admission::initial_run` (`rust/loopflow-execution/src/ops/run/admission.rs`)
  - `ops::run::legacy::continue_run` (`merges` calculation in `rust/loopflow-execution/src/ops/run/legacy.rs`)
  - `CapturedGraph::ships_before_review` (`rust/loopflow-execution/src/task_graph.rs`, used by `store::ownership::task_detail_facts` -> `WorkingGroup`)
  - `TaskGraph::read` (`rust/loopflow-execution/src/task_graph.rs`, paused-at-landing sentence)
- **Absent / error states**:
  - `last_breakpoint: None` (persisted cursor from an older `lf` or older move sender, fresh start, `--from` jump, or post-`Iterate` loop): `stops_at_landing(Some(Off))` returns `true` (fail-closed: never merges unexpectedly on missing evidence).
  - Unreadable `task_auto` in `stopped_landing`: still returns `Err`, stopping the step rather than merging.
  - Already parked at a landing stop (`TaskGraphPosition::At { step: "land" }`, `run_start: None`): no cursor exists, so `auto == Some(Off)` continues to hold until `--auto on` or `--from` back to a checkpoint.

### 2. Config-sourced `auto: on` reconciliation
- **Canonical record**: `task_auto` (`Starter::Person` / `Starter::Session` = explicit user mark; `Starter::Config { layer }` = cached config mark) + live resolved config (`resolved_for_task`).
- **Sync helper**: `SqliteStore::sync_configured_task_auto(&self, task, mark: Option<&Auto>)` and transactional `sync_configured_task_auto_in(&tx, task, mark)`:
  - If existing row is `Starter::Person` or `Starter::Session`: no-op.
  - If `mark` is `Some(m)`: insert/update only when absent or when existing `Starter::Config` layer changed (avoids pointless `store_revisions` bumps).
  - If `mark` is `None`: delete row only when existing row is `Starter::Config`.
- **Consumers**:
  - `ops::run::admission::admit` & `ops::run::legacy::continue_run`: when `saved_auto` is `None` or `Starter::Config`, resolve current config (already resolved on `TakeUp`; resolved once on `Continue`) and pass to `admit_workspace_and_run` so `sync_configured_task_auto_in` runs atomically inside the admission transaction.
  - `RunningGraph::continue_at_breakpoint` (`commands/graph.rs`): if `saved_auto` is explicit (`Person`/`Session`), use directly with zero config reads. If `None` or `Starter::Config`, resolve config for `(self.cwd, repo, task)` and call `sync_configured_task_auto` before deciding whether to stand in.
  - Read-only detail views (`ops::task::snapshot::snapshot_here`, `ops::work::auto` via `commands::work::show`): when `saved_auto` is `Starter::Config`, verify against current config in memory (no DB write) so removing `auto: on` immediately removes `auto: on by <layer> config` from CLI output.
  - Pure-SQL projections (`sqlite::machine_state`, `sqlite::task_details`, `sqlite::work_local`, `sqlite::session_recovery`): unchanged — zero filesystem/YAML config reads added.
- **Error states**: If config resolution fails at `continue_at_breakpoint` when checking a `None`/`Config` row, return the error (don't silently stand in). In read-only `snapshot_here`/`work::auto`, fall back to the saved mark on config read error rather than failing status output.

### 3. `work.auto` live-run handling
- **Canonical record**: `runs.lf_process_id` + `run_pid` / `run_os_started_at` checked via `carrier_may_run`.
- **Consumers**: `commands::work::set_auto` -> `engine::task::auto_on` -> `ops::task::auto::on_before_run`.
- If `carrier_may_run(&carrier)` is true, `on_before_run` returns `Settled::Running` immediately (0 ms instead of up to 30 s polling `graph_inventory`). `work::set_auto` still returns `WorkAutoChange { machine_id, was_on, execution }`.

### 4. `TaskExecutionSnapshot` wire shape
- **Canonical type**: `TaskExecutionSnapshot` in `rust/loopflow-execution/src/ops/task_execution.rs`.
- **Affected surfaces**: Rust-only (`ops/task_execution.rs`, `ops/task_actions.rs`, `commands/waves.rs`, `tests/dto_fixtures.rs`, `tests/work/task_graph_launch_tests.rs`, and the JSON fixtures under `tests/fixtures/dto/`). Neither `server_schema.json` nor `swift/` carries `TaskExecutionSnapshot`.

## Boundaries & security

- **Latency**: Eliminates a worst-case 30 s polling loop in `work.auto(true)` (`auto::running_graph`). Adds zero config I/O to SQL-only projections (`machine_state`, `task_details`, `work_local`, `session_recovery`) and zero config I/O to `continue_at_breakpoint` when an explicit `Person`/`Session` mark is present.
- **Recovery & cross-Machine moves**: `last_breakpoint` persists on every `GraphRunner` step checkpoint (`advance_task_graph_run`), survives carrier crash/recovery and pause/resume, and travels in `MovedTask.graph.run_start`. Older senders omitting `last_breakpoint` deserialize as `None` and fail closed (wait at landing under `auto: off`).
- **GitHub merge disarming**: `auto::off` continues to call `clear_task_pr_merge_before_head_mutation` whenever the Task has a checkout.
- **Security review**: Not needed — no changes to auth, secrets, outbound data, credential forwarding, Tailscale/mobile server auth, or release/install flows.

## What goes

Deleted in this change:
- `rust/loopflow-execution/src/ops/task/auto.rs`: `running_graph`, `GRAPH_REGISTERS`, and the unused payload fields on `Settled::Running`.
- `rust/loopflow-execution/src/ops/task.rs`: `TaskRunStart::Live` variant.
- `rust/loopflow/src/lf/commands/graph.rs`: `TaskRunStart::Live` match arm in `carry_placed_task`.
- `rust/loopflow-execution/src/ops/run/admission.rs`: `from_review` special case in `initial_run`.
- `rust/loopflow-execution/src/ops/task_execution.rs`: `TaskExecutionSnapshot.outlook` field and assignment (plus corresponding `"outlook"` keys on `TaskExecutionSnapshot` objects in `tests/fixtures/dto/*.json` and tests).

Explicitly excluded:
- `SessionRecord.outlook` (Rust + Swift) — active Session surface, untouched.
- `rust/loopflow-storage/src/migrations/task_auto.sql` and `task_ship_events` — committed migration is immutable and `task_ship_events` is marked `-- leaving → LOO-971`.
- `swift/` UI — no UI changes needed.

## Passes

### Pass 1: Record `BreakpointTaker` on `ExecutionCursor` and unify landing wait
The core behavioral change and the one most likely to surface edge cases across flows, loops, pauses, moves, and tests.
- Add `BreakpointTaker` (`Person | StandIn`), `ExecutionCursor::last_breakpoint`, and `ExecutionCursor::stops_at_landing(auto)` in `rust/loopflow-execution/src/graph/runner.rs`.
- Record `StandIn` in `GraphRunner::tick` when `continue_at_breakpoint` returns `Ok(true)`.
- Pass `BreakpointTaker` through `continue_from_breakpoint` (`Person` for explicit person/checkpoint replies; `StandIn` for `-b` or `auto == On`; clear to `None` on `Iterate`).
- Switch `RunningGraph::stopped_landing`, `ops::run::admission::initial_run` (deleting `from_review`), `ops::run::legacy::continue_run`, `CapturedGraph::ships_before_review`, and `TaskGraph::read` to `stops_at_landing`.
- Update `docs/orchestration.md` (`### Auto`).
- Add focused unit and integration tests covering:
  - `auto: off` + person takes checkpoint -> lands (both immediate `bp -> land` and intermediate `bp -> echo -> land`, plus pause/resume and `run.answer` paths).
  - `auto: on` (or `-b`) stands in at checkpoint + `auto: off` before `land` -> waits at `land`.
  - `work.auto(true)` continues a parked checkpoint + `auto: off` before `land` -> waits at `land`.
  - Flow with no checkpoint + `auto: off` -> keeps waiting at `land` through `lf run` and `-b run`.
  - `Iterate` at checkpoint clears `last_breakpoint`.
  - `ships_before_review` and `TaskGraph::read` with `last_breakpoint: Some(Person)` vs `StandIn` / `None`.

### Pass 2: Reconcile config-sourced `auto: on` and delete `running_graph` / `TaskRunStart::Live`
- Add `sync_configured_task_auto` / `sync_configured_task_auto_in` in `rust/loopflow-storage/src/sqlite/task_work.rs` (preserving explicit `Person`/`Session` rows, updating/clearing only `Starter::Config` rows).
- Wire config reconciliation into `admit`, `continue_run`, `RunningGraph::continue_at_breakpoint`, and read-only verification in `snapshot_here` and `ops::work::auto` (`commands::work::show`).
- Delete `auto::running_graph`, `GRAPH_REGISTERS`, `TaskRunStart::Live`, and simplify `Settled::Running` + `engine::task::auto_on` -> `Result<()>`.
- Add integration tests proving: removing `auto: on` from wave/repo config clears `auto: on by wave config` and makes the next breakpoint park, while explicit `--auto on` / `--auto off` still overrides config.

### Pass 3: Remove `TaskExecutionSnapshot.outlook` and add unplaced-Task status test
- Remove `outlook` from `TaskExecutionSnapshot` in `rust/loopflow-execution/src/ops/task_execution.rs` and its struct literals / test assertions (`task_actions.rs`, `waves.rs`, `dto_fixtures.rs`, `task_graph_launch_tests.rs`).
- Remove `"outlook"` from `TaskExecutionSnapshot` objects in `tests/fixtures/dto/*.json` (leaving `SessionRecord.outlook` intact) and verify `dto_fixtures` passes.
- Add integration test asserting `auto: on/off by …` on `lf task status` (`Not checked out on …`) and `lf work show` (`No live execution recorded here.`) for a Task with no checkout.
- Run affected test suites (`uv run python scripts/test.py --list`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, focused Cargo tests, and `cargo fmt --check`).
