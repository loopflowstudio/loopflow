# Plan: Auto off means one thing: you take the interactive steps (LOO-1010)

## Outcome & demo

`auto: off` makes one promise: from the moment it is said, a person takes the next checkpoint before anything merges. Landing waits while auto is off and no checkpoint has been taken since the off mark was set. Once the checkpoint's addressee takes one (`lf run`, `lf answer`, Desktop/Mobile continue), the Run lands without `lf work update <WORK> --auto on`.

Three cases fall out of that one rule, with no separate code path each:
1. Off said after a checkpoint was **stood in for** (auto on, or `lf -b run`): nothing taken since, landing waits.
2. A Flow with **no checkpoint** before its merging step: nothing ever taken, landing waits for `--auto on`.
3. Off said **after** a person took the checkpoint (`--auto off --reason "hold PR"` while `reflect` runs): nothing taken since, landing waits. Off still disarms the GitHub merge and the Run does not re-arm it.

Exits from a landing wait: `--auto on`, or `lf run <WORK> --from <checkpoint>` and take it.

In the same area:
- The 30-second `auto::running_graph` polling loop and dead `TaskRunStart::Live` variant are deleted.
- Unused `TaskExecutionSnapshot.outlook` leaves the wire (Swift already dropped `TaskExecutionSnapshot` in PR #2177; `SessionRecord.outlook` stays untouched).
- `lf task status` (`Not checked out on …`) and `lf work show` (`No live execution recorded here.`) auto output for unplaced Tasks gain direct test coverage.

Not in this change: config-sourced `auto: on` reconciliation (see `## Deferred findings`).

### Headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  LOOPFLOW_TEST_LF="$PWD/target/debug/lf" cargo test -p loopflow --lib task_graph_launch_tests::auto_off_ -- --nocapture < /dev/null
```

End-to-end slice proven by a new test (`auto_off_lands_once_a_person_takes_a_checkpoint_after_it`):
1. Flow `proof -> checkpoint: review -> demo -> cmd: land`.
2. `lf work update INF-123 --auto off`, `lf run INF-123` -> parks at `review`.
3. Person continues with `lf run INF-123` (no caller Session) -> runs `demo` and `land` to `end`; `auto` stays `off`.
4. Same Flow, auto on: auto stands in at `review`; while `demo` is held, `lf work update INF-123 --auto off`; the Run **waits at `land`**.
5. Same Flow, never set: person continues `review`; while `demo` is held, `--auto off`; the Run **waits at `land`** and the wait sentence names both exits.
6. Same Flow, auto off, parked at `review`: `lf run INF-123` from a caller Session that is not the checkpoint's addressee -> runs `demo`, **waits at `land`**.
7. Flow `proof -> cmd: land`, auto off: `lf run` and `lf -b run` wait at `land`.

## Noun inventory

Prior art checked: LOO-968 (PR #1976) introduced `task_auto` and the dual `auto: off` rule; LOO-1096 (PR #2042) replaced interactive steps with explicit `ConcreteStep::Breakpoint` stops and added `from_review` in `initial_run` (which `stopped_landing` immediately undid); PR #2176 / #2177 retired legacy `lf task auto` / `TaskExecutionSnapshot` from Swift and made `work.auto` return `WorkAutoChange`.

| Noun | Disposition | Reason / target |
|---|---|---|
| `task_auto` (`Auto`, `AutoState::{On, Off}`) | **survives** | Canonical per-Work auto setting with provenance and `at`. No schema change. `Auto.at` is now read: it identifies which off was satisfied. |
| `CheckpointParty` (`Person \| Session`) on `run_steps.answered_by_session` and the derived addressee | **survives, gains a reader** | Already the one record of who answered a parked checkpoint and who it was for. "Taken" is defined from it; no second party type. |
| `BreakpointTaker` (`Person \| StandIn`) | **not added** (concept-review) | Its only reader treated `None` and `StandIn` alike, and it disagreed with the answer row `continue_run` writes in the same transaction (`-b` on a parked checkpoint writes `answered_by: person` while the cursor would say `StandIn`). |
| `ExecutionCursor::reviewed_off_at: Option<i64>` | **added** (new field on existing type) | The one fact neither `task_auto` nor `run_steps` can give a running or moved Run: the off mark satisfied by the last checkpoint on this path. Stand-ins write no `run_steps` row and `run_steps` does not travel in `MovedTask`; the cursor does (`runs.run_start`, `MovedTask.graph.run_start`). |
| `ExecutionCursor::stops_at_landing(auto: Option<&Auto>)` | **added** (method) | Single predicate `off && reviewed_off_at != Some(off.at)` shared by `stopped_landing`, `initial_run`, `continue_run`, `ships_before_review`, and `TaskGraph::read`. |
| `from_review` guard in `ops::run::admission::initial_run` | **deleted** | Replaced by `start.cursor.stops_at_landing(auto)`. |
| `auto::running_graph` + `GRAPH_REGISTERS` (30 s poll) | **deleted** | Only existed so `auto::on_before_run` -> `engine::task::auto_on` could fill `TaskRun::Running.graph_process`, whose sole caller (`commands::work::set_auto`) discards `TaskRun`. |
| `TaskRunStart::Live` | **deleted** | Never constructed; only matched in `commands::graph::carry_placed_task`. |
| `auto::Settled::Running` fields | **deleted** with the enum | `engine::task::auto_on` only needs live-or-ended and returns `Result<()>`. |
| `TaskExecutionSnapshot.outlook` | **deleted** | Zero readers; `reason` carries the sentence. `SessionRecord.outlook` untouched. |
| `Starter::Config` take-up snapshot | **survives unchanged** (concept-review) | `config::AutoDefault` is a default applied at take-up, shown with its layer and time. Making it a live binding is a separate decision; see `## Deferred findings`. |
| `task_auto.sql` 0.16.0 withdrawal backfill | **survives** (untouched, migration-only) | Immutable migration. A migrated `off` now behaves like any off: the next checkpoint a person takes lands. |

No `swift/` UI changes are required. Therefore no `## Visual Intent` block is needed.

## Source of truth & affected surfaces

### 1. Checkpoint and landing

Pass 1 finding supersedes the timestamp sketch above. Two wall-clock readings cannot distinguish review-then-off from off-then-review in one second. The cursor carries the exact off mark reviewed (`reviewed_off_at`). Only equality satisfies that hold. Successive marks advance even within one second. See questions.md for tradeoffs. The CLI test is a library module in this checkout, and an exact answer is `lf run <WORK> --generation N`.

### 2. Docs that state the old double promise
User-facing docs updated in `write-docs`:
- `docs/orchestration.md` (`### Auto`; the `quick` paragraph stays true)
- `docs/work.md` (`### Pause a Task` landing-stop exits)
- `docs/getting-started.md` (`## 5. Land it`)
- `docs/lf-reference.md` (`## Runs and read parity` `--auto on|off`)
- `docs/ops.md` (`## Reference` `--auto on|off` row)

### 3. `work.auto` live-run handling
- **Canonical record**: `runs.lf_process_id` + `run_pid` / `run_os_started_at` checked via `carrier_may_run`.
- **Consumers**: `commands::work::set_auto` -> `engine::task::auto_on` -> `ops::task::auto::on_before_run`.
- If `carrier_may_run(&carrier)` is true, `on_before_run` returns `Some(false)` immediately (0 ms instead of up to 30 s polling `graph_inventory`). `work::set_auto` still returns `WorkAutoChange { machine_id, was_on, execution }`.

### 4. `TaskExecutionSnapshot` wire shape
- **Canonical type**: `TaskExecutionSnapshot` in `rust/loopflow-execution/src/ops/task_execution.rs`.
- **Affected surfaces**: Rust-only (`ops/task_execution.rs`, `ops/task_actions.rs`, `commands/waves.rs`, `tests/dto_fixtures.rs`, `tests/work/task_graph_launch_tests.rs`, and the JSON fixtures under `tests/fixtures/dto/`). Neither `server_schema.json` nor `swift/` carries `TaskExecutionSnapshot`.

## Boundaries & security

- **Latency**: Eliminates a worst-case 30 s polling loop in `work.auto(true)` (`auto::running_graph`). Adds an indexed addressee read for Session answers under off and an indexed capture read when rendering the landing wait in task status.
- **Recovery & cross-Machine moves**: `reviewed_off_at` persists on every `GraphRunner` step checkpoint (`advance_task_graph_run`), survives carrier crash/recovery and pause/resume, and travels in `MovedTask.graph.run_start`. Older senders omit it and wait at landing under `auto: off`.
- **GitHub merge disarming**: `auto::off` continues to call `clear_task_pr_merge_before_head_mutation`; because a later off differs from the reviewed mark, the Run never re-arms a merge that off just disarmed.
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

Pass 1 built in 2f45a6e0b. Ten focused tests passed. The cursor identifies the reviewed off mark because second-resolution timestamps can tie. Fenced replies reject batch mode.

Pass 2 built in e25ec67e8. Four focused tests passed including a live carrier before Graph registration. Removed Settled because live and ended Runs both skip launch.

Pass 3 built in 8020943dc. Removed Task execution outlook, preserved Session outlook and confirmed auto attribution before checkout in both commands. Eleven focused tests, architecture, repository rules and formatting passed.

## Deferred findings`).

### Headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  LOOPFLOW_TEST_LF="$PWD/target/debug/lf" cargo test -p loopflow --lib task_graph_launch_tests::auto_off_ -- --nocapture < /dev/null
```

End-to-end slice proven by a new test (`auto_off_lands_once_a_person_takes_a_checkpoint_after_it`):
1. Flow `proof -> checkpoint: review -> demo -> cmd: land`.
2. `lf work update INF-123 --auto off`, `lf run INF-123` -> parks at `review`.
3. Person continues with `lf run INF-123` (no caller Session) -> runs `demo` and `land` to `end`; `auto` stays `off`.
4. Same Flow, auto on: auto stands in at `review`; while `demo` is held, `lf work update INF-123 --auto off`; the Run **waits at `land`**.
5. Same Flow, never set: person continues `review`; while `demo` is held, `--auto off`; the Run **waits at `land`** and the wait sentence names both exits.
6. Same Flow, auto off, parked at `review`: `lf run INF-123` from a caller Session that is not the checkpoint's addressee -> runs `demo`, **waits at `land`**.
7. Flow `proof -> cmd: land`, auto off: `lf run` and `lf -b run` wait at `land`.

## Noun inventory

Prior art checked: LOO-968 (PR #1976) introduced `task_auto` and the dual `auto: off` rule; LOO-1096 (PR #2042) replaced interactive steps with explicit `ConcreteStep::Breakpoint` stops and added `from_review` in `initial_run` (which `stopped_landing` immediately undid); PR #2176 / #2177 retired legacy `lf task auto` / `TaskExecutionSnapshot` from Swift and made `work.auto` return `WorkAutoChange`.

| Noun | Disposition | Reason / target |
|---|---|---|
| `task_auto` (`Auto`, `AutoState::{On, Off}`) | **survives** | Canonical per-Work auto setting with provenance and `at`. No schema change. `Auto.at` is now read: it identifies which off was satisfied. |
| `CheckpointParty` (`Person \| Session`) on `run_steps.answered_by_session` and the derived addressee | **survives, gains a reader** | Already the one record of who answered a parked checkpoint and who it was for. "Taken" is defined from it; no second party type. |
| `BreakpointTaker` (`Person \| StandIn`) | **not added** (concept-review) | Its only reader treated `None` and `StandIn` alike, and it disagreed with the answer row `continue_run` writes in the same transaction (`-b` on a parked checkpoint writes `answered_by: person` while the cursor would say `StandIn`). |
| `ExecutionCursor::reviewed_off_at: Option<i64>` | **added** (new field on existing type) | The one fact neither `task_auto` nor `run_steps` can give a running or moved Run: the off mark satisfied by the last checkpoint on this path. Stand-ins write no `run_steps` row and `run_steps` does not travel in `MovedTask`; the cursor does (`runs.run_start`, `MovedTask.graph.run_start`). |
| `ExecutionCursor::stops_at_landing(auto: Option<&Auto>)` | **added** (method) | Single predicate `off && reviewed_off_at != Some(off.at)` shared by `stopped_landing`, `initial_run`, `continue_run`, `ships_before_review`, and `TaskGraph::read`. |
| `from_review` guard in `ops::run::admission::initial_run` | **deleted** | Replaced by `start.cursor.stops_at_landing(auto)`. |
| `auto::running_graph` + `GRAPH_REGISTERS` (30 s poll) | **deleted** | Only existed so `auto::on_before_run` -> `engine::task::auto_on` could fill `TaskRun::Running.graph_process`, whose sole caller (`commands::work::set_auto`) discards `TaskRun`. |
| `TaskRunStart::Live` | **deleted** | Never constructed; only matched in `commands::graph::carry_placed_task`. |
| `auto::Settled::Running` fields | **deleted** with the enum | `engine::task::auto_on` only needs live-or-ended and returns `Result<()>`. |
| `TaskExecutionSnapshot.outlook` | **deleted** | Zero readers; `reason` carries the sentence. `SessionRecord.outlook` untouched. |
| `Starter::Config` take-up snapshot | **survives unchanged** (concept-review) | `config::AutoDefault` is a default applied at take-up, shown with its layer and time. Making it a live binding is a separate decision; see `## Deferred findings`. |
| `task_auto.sql` 0.16.0 withdrawal backfill | **survives** (untouched, migration-only) | Immutable migration. A migrated `off` now behaves like any off: the next checkpoint a person takes lands. |

No `swift/` UI changes are required. Therefore no `## Visual Intent` block is needed.

## Source of truth & affected surfaces

### 1. Checkpoint and landing

Pass 1 finding supersedes the timestamp sketch above. Two wall-clock readings cannot distinguish review-then-off from off-then-review in one second. The cursor carries the exact off mark reviewed (`reviewed_off_at`). Only equality satisfies that hold. Successive marks advance even within one second. See questions.md for tradeoffs. The CLI test is a library module in this checkout, and an exact answer is `lf run <WORK> --generation N`.

### 2. Docs that state the old double promise
User-facing docs updated in `write-docs`:
- `docs/orchestration.md` (`### Auto`; the `quick` paragraph stays true)
- `docs/work.md` (`### Pause a Task` landing-stop exits)
- `docs/getting-started.md` (`## 5. Land it`)
- `docs/lf-reference.md` (`## Runs and read parity` `--auto on|off`)
- `docs/ops.md` (`## Reference` `--auto on|off` row)

### 3. `work.auto` live-run handling
- **Canonical record**: `runs.lf_process_id` + `run_pid` / `run_os_started_at` checked via `carrier_may_run`.
- **Consumers**: `commands::work::set_auto` -> `engine::task::auto_on` -> `ops::task::auto::on_before_run`.
- If `carrier_may_run(&carrier)` is true, `on_before_run` returns `Some(false)` immediately (0 ms instead of up to 30 s polling `graph_inventory`). `work::set_auto` still returns `WorkAutoChange { machine_id, was_on, execution }`.

### 4. `TaskExecutionSnapshot` wire shape
- **Canonical type**: `TaskExecutionSnapshot` in `rust/loopflow-execution/src/ops/task_execution.rs`.
- **Affected surfaces**: Rust-only (`ops/task_execution.rs`, `ops/task_actions.rs`, `commands/waves.rs`, `tests/dto_fixtures.rs`, `tests/work/task_graph_launch_tests.rs`, and the JSON fixtures under `tests/fixtures/dto/`). Neither `server_schema.json` nor `swift/` carries `TaskExecutionSnapshot`.

## Boundaries & security

- **Latency**: Eliminates a worst-case 30 s polling loop in `work.auto(true)` (`auto::running_graph`). Adds an indexed addressee read for Session answers under off and an indexed capture read when rendering the landing wait in task status.
- **Recovery & cross-Machine moves**: `reviewed_off_at` persists on every `GraphRunner` step checkpoint (`advance_task_graph_run`), survives carrier crash/recovery and pause/resume, and travels in `MovedTask.graph.run_start`. Older senders omit it and wait at landing under `auto: off`.
- **GitHub merge disarming**: `auto::off` continues to call `clear_task_pr_merge_before_head_mutation`; because a later off differs from the reviewed mark, the Run never re-arms a merge that off just disarmed.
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

Pass 1 built in 2f45a6e0b. Ten focused tests passed. The cursor identifies the reviewed off mark because second-resolution timestamps can tie. Fenced replies reject batch mode.

Pass 2 built in e25ec67e8. Four focused tests passed including a live carrier before Graph registration. Removed Settled because live and ended Runs both skip launch.

### Pass 3: Remove `TaskExecutionSnapshot.outlook` and add unplaced-Task status test
- Remove `outlook` from `TaskExecutionSnapshot` and simplify `ops/task/run_recovery.rs` to render only the reason. Update struct literals / assertions (`task_actions.rs`, `waves.rs`, `dto_fixtures.rs`, `task_graph_launch_tests.rs`) and from `TaskExecutionSnapshot` objects in `tests/fixtures/dto/*.json` (leaving `SessionRecord.outlook`).
- Add an integration test asserting `auto: on/off by …` on `lf task status` (`Not checked out on …`) and `lf work show` (`No live execution recorded here.`) for a Task with no checkout.
- Run affected suites (`uv run python scripts/test.py --list`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, focused Cargo tests, `cargo fmt --check`).

## Deferred findings

For `ship-review`. Each is a challenge to a choice this plan now makes, or work left out of it.

- **Config `auto: on` outliving its config line** (brief item, cut from this change; separate outcome, about the size of the old Pass 2). The earlier plan cached a live binding: reconciled at `admit` / `continue_run` / every breakpoint, verified read-only in `lf work show` and `lf task status`, and left stale in `machine_state`, `task_details`, `work_local`, `session_recovery`. `lf work show` and the board would then disagree about the same Task, and every breakpoint would gain a config read with a new failure. The decision that has to come first: is `auto: on` in config a default applied at take-up (today's `AutoDefault`, nothing to fix but a doc line) or a live binding (then no `Starter::Config` row is stored at all and execution resolves config where it decides)?
- **An agent Session's plain `lf run` at a person's checkpoint is a stand-in.** Someone working through the Task's own conversation who says "continue it" will see the Run wait at `land` under off and must continue from Desktop, Mobile, or a terminal. The alternative (any non-`-b` continue counts) lets a headless operator's `lf run` merge under off, held back only by skill prose.
- **Off said after your own review still holds the merge.** The brief's sketch reads "waits only when the last interactive step was stood in for", which would let that Run land. Kept the hold because `--auto off --reason "hold PR"` is the documented use and off disarms the GitHub merge.

- **0.16.0 withdrawal backfill** still reads as `auto: off`; under the new rule it costs one taken checkpoint, not an `--auto on`.
