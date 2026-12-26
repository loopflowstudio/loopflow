# Assumptions & Passed-Over Options (LOO-1010)

Headless kickoff — choices made without blocking, noted for review:

1. **Where `BreakpointTaker` lives (`ExecutionCursor` vs `run_steps` query)**:
   - Chose `ExecutionCursor.last_breakpoint: Option<BreakpointTaker>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`) over adding a stand-in row or column to `run_steps`.
   - Passed over `run_steps` because `run_steps` does not travel in `MovedTask` across Machines, requires a SQLite migration, and does not distinguish `--from` jumps or `Iterate` loops cleanly. `ExecutionCursor` already travels with `runs.run_start` and `MovedTask.graph`, requires zero migrations, and naturally resets on `--from` and `Iterate`.

2. **Parked breakpoint continued while `auto == On` (e.g. `work.auto(true)`)**:
   - Chose to record `BreakpointTaker::StandIn` when `continue_run` advances a parked breakpoint with `mode.runs_through()` (`-b`) or `auto == Some(AutoState::On)`.
   - Passed over treating all `continue_run` calls from a breakpoint as `Person` because clicking "Auto On" (`work.auto(true)`) on a parked Task stands in for the review rather than personally reviewing it — turning `auto off` right after before `land` should still stop the merge. Explicit `run.answer` / `lf answer` always records `Person`.

3. **Config `auto: on` reconciliation scope**:
   - Chose reconciling `Starter::Config` rows at config-aware execution boundaries (`admit`, `continue_run`, `continue_at_breakpoint`) plus read-only verification in `snapshot_here` and `ops::work::auto` (`lf work show`), while keeping SQL-only projections (`machine_state`, `task_details`, `work_local`, `session_recovery`) free of filesystem config reads.
   - Passed over resolving YAML config inside every SQL projection (too much I/O on board/UI polls) and passed over cross-table invalidation inside `work_records::edit_work_settings` (only covers wave layer, not repo/personal `.lf/config.yaml` edits).

4. **`TaskExecutionSnapshot.outlook` removal**:
   - Chose removing `outlook` from `TaskExecutionSnapshot` rather than wiring a new surface to read it, because Swift already dropped `TaskExecutionSnapshot` completely in PR #2177 and `TaskExecutionSnapshot.reason` already carries the exact rendered outlook sentence for CLI output. `SessionRecord.outlook` stays untouched.

5. **0.16.0 withdrawal backfill in `task_auto.sql`**:
   - Left untouched: `task_auto.sql` is an immutable committed migration on `origin/main`, `task_ship_events` is marked `-- leaving → LOO-971` (new reads forbidden by `check_migrations.py`), and the main change eliminates the landing-block consequence of a migrated `off` mark once a person takes the interactive step.
