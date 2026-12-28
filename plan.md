# Plan: Serve checkpoint `page_path` and Workspace for Review waiting dots

## Outcome & demo

When a Flow step presents a compiled HTML review page via `lf page show` and the Run parks at a checkpoint, the Machine serves that checkout-relative `page_path` and the Run's `workspace_id` on `Checkpoint` in both `machine.state` and `run.get`. Desktop and Mobile Review lists resolve the checkpoint page strictly against that Workspace (eliminating multi-Workspace phantom rows and waiting dots), show the amber Waiting dot on real Machines when the Run waits for a person's answer, enable **Open full page** in Brief and Workflow against the exact Workspace, and drop the temporary server-limitation note from `docs/surfaces.md`.

### Headless acceptance check

1. **End-to-end Run → checkpoint → served wire check** (automated Rust integration test in `rust/loopflow/tests/page_tests.rs`, runnable without an LLM or display):
   - In a temporary git repo and private `LF_HOME`, create a compiled HTML page `.lf/scratch/review.html` and admit a Task with an inline Flow:
     ```yaml
     - cmd: page show .lf/scratch/review.html --print
     - checkpoint: review
     ```
   - Wait for the checkpoint, then read `lf machine state --json` and `lf run <run_id> --json`.
   - Verify the waiting checkpoint carries `"page_path": ".lf/scratch/review.html"` and `"workspace_id": "<task workspace id>"` in both responses.
   - Verify a second step calling `lf page show` with `LF_AGENT_CALLER.origin_lf_process_id` set to an active step's `lf_process_id` (matching every harness launch path) records `page_path`, while calls from a plain terminal, an interactive chat Session not backing an open Run step, an already-ended Run step, a non-HTML file, or a file outside the Run's Workspace leave `page_path` unchanged.
2. **Contract, protocol, migration, and Swift Review checks**:
   ```bash
   cargo test -p loopflow-storage --lib sqlite::runs::
   cargo test -p loopflow-model --lib contract::
   cargo test -p loopflow --lib server::schema::
   cargo test -p loopflow --test integration dto_fixtures::
   swift test --disable-sandbox --package-path swift --filter 'ContractFixtureTests|ServerProtocolTests|WorkScopesTests|WorkReviewTests'
   uv run python scripts/check_migrations.py
   uv run python scripts/check_repo_rules.py
   uv run python scripts/check_architecture.py
   ```

## Noun inventory

| Noun | Disposition | Reason / behavior |
|---|---|---|
| `run_steps.page_path` (SQLite column) | **survives** (new column on existing `run_steps`) | Canonical persisted record of the last compiled HTML page shown during an executed Run step, copied onto the checkpoint stop row when `park_in` parks and preserved by `restore_reopened_work_execution` on reopen. |
| `RecordedCheckpoint.page_path` | **survives** (field on existing struct) | Carries `run_steps.page_path` from SQLite into `RecordedCheckpoint::into_checkpoint` instead of hardcoding `None`. |
| `Checkpoint.page_path` (Rust + Swift wire DTO) | **survives** (existing field) | Checkout-relative compiled HTML path (`Option<String>`) served on `machine.state` and `run.get`. |
| `Checkpoint.workspace_id` (Rust + Swift wire DTO) | **survives** (new required-nullable field on existing `Checkpoint`) | Self-contained `Option<WorkspaceId>` from `runs.workspace_id` identifying which Workspace `page_path` belongs to so multi-Workspace `WorkExecution` projections never fan out phantom rows or Waiting dots and Brief **Open full page** never guesses. |
| `ServerProtocol` / `wire::REVISION` + `MIN_REVISION` (52 → 53) | **survives** (existing protocol gate) | Exact-match protocol bump required by `scripts/check_repo_rules.py` whenever `tests/fixtures/dto/server_schema.json` adds a required-nullable wire field. |
| `ReviewCheckpoints` (Swift projection) | **survives** (reshaped) | Keeps single-pass projection of listed pages and `waiting` targets from `WorkExecution`, reshaped to match only the single live Workspace `workspace.id == checkpoint.workspaceId` instead of looping over every live Workspace. |
| `WorkDetailView` single-Workspace heuristic (`active.count == 1 ? active.first?.id : nil`) | **deleted** | Replaced by exact `checkpoint.workspaceId` lookup against live `report.value.workspaces`. |
| `docs/surfaces.md` server-limitation sentence | **deleted** | Temporary caveat from PR #2360 removed now that the server serves `page_path` and `workspace_id`. |
| New server RPC or `ServerOperation::PageUrl` step field | **collapsed** | Not introduced; `lf page show` writes directly to the existing local `SqliteStore` (same writer model as `graph.rs`), leaving `PageUrl` wire shape unchanged. |

### Migration-only pieces

- One additive SQLite migration via `uv run python scripts/new_migration.py run_step_page_path`:
  1. `ALTER TABLE run_steps ADD COLUMN page_path TEXT;`
  2. Recreate `restore_reopened_work_execution` (superseding `unassign_reopen_guard.sql`) so reopening a finished Work copies `s.page_path` alongside `s.stop_payload` onto the restored checkpoint row.
  3. Regenerate `rust/loopflow-storage/SCHEMA.md` via `uv run python scripts/schema_page.py`.
- No `-- leaving:` marks and no table rebuilds (`store_revision_run_steps_update` has no `WHEN` column filter, so updates to `run_steps.page_path` automatically advance `runs`, `graphs`, and `task_updates` revisions; `run_steps_launch_is_immutable` permits updating `page_path` on an open step).

## Source of truth & affected surfaces

- **Canonical write path (`lf page show`):**
  - `rust/loopflow/src/lf/commands/page.rs` (`open` → `record_step_page`): after `mint_loopback_url(&resolved)` succeeds, checks `scratch::is_compiled_page(&resolved)` and resolves the active step's `LfProcessId` from:
    1. `journal::agent_caller().map(|c| c.origin_lf_process_id)` — set by every harness (`claude`, `codex`, `gemini`, `agy`, `opencode`, `pi`, via `SessionAttachment::caller` in `claude.rs`, `common.rs`, `native_session.rs`, `process/runtime.rs`) on skill steps.
    2. Fallback `std::env::var(journal::LF_EXECUTION_ID_ENV)` — set by `graph.rs::spawn` on direct Flow command steps (`- cmd: page show ...`), since `Commands::Page` dispatches in `lf.rs` before `journal::admit_process`.
  - If no step process ID is present (plain terminal call), returns immediately without opening SQLite.
  - Opens the existing local store (`database_path_from_env()` + `open_sqlite`, returning early if the DB file does not exist). Queries the open `run_steps` row (`WHERE s.lf_process_id = ?1 AND s.ended_at IS NULL`) joined to `runs` and live `workspaces` (`w.ended_at IS NULL`) to obtain the Run's Workspace checkout path.
  - If no open `run_steps` row matches (ordinary interactive chat Session, already-ended Run step, or headless child Session spawned via `lf -b` with its own `origin_lf_process_id`), does nothing.
  - Canonicalizes the Workspace path (falling back to `repo::working_directory_in` only when `runs.workspace_id` is NULL), strips that prefix from `resolved`, rejects paths outside the root or containing `..`/leading `/`/non-UTF-8, normalizes separators to `/`, and runs `UPDATE run_steps SET page_path = ?2 WHERE lf_process_id = ?1 AND ended_at IS NULL`. Last `lf page show` in a step wins.
  - Best-effort recording: any SQLite error logs `tracing::warn!` without breaking `lf page show` or its printed loopback URL.
- **Canonical checkpoint propagation (`park_in` & reopen trigger):**
  - `rust/loopflow-storage/src/sqlite/runs.rs` (`park_in`): copies `page_path` from the producer step (`SELECT s.page_path FROM run_steps s WHERE s.run_id = p.run_id AND s.lf_process_id = json_extract(?2, '$.cursor.producer') LIMIT 1`) onto the inserted checkpoint row.
  - Every builtin and repo Flow with a review checkpoint (`code`, `feature`, `redesign`, `research`, `desktop`, `mobile`) places its review skill immediately before `- checkpoint`, so `cursor.producer` identifies that exact step. A leading checkpoint, a step that never called `lf page show`, or a moved Task on a fresh Machine (`place_moved_graph_in`) naturally gets `NULL` — no stale page leaks from an earlier step or a missing checkout.
  - `restore_reopened_work_execution` copies `s.page_path` when restoring a checkpoint closed by Work completion/abandonment.
- **Canonical read paths:**
  - `rust/loopflow-storage/src/sqlite/runs.rs`:
    - `waiting_checkpoints_in`: selects `r.workspace_id, s.page_path` and passes both through `RecordedCheckpoint::into_checkpoint`. Feeds `machine_state` (`WorkExecution.checkpoints`) and `waiting_checkpoints()`.
    - `run_in` + `rust/loopflow-execution/src/ops/run/read.rs`: selects `page_path` on `run_steps` and passes `header.workspace_id.clone()` + `checkpoint.page_path` into `RecordedCheckpoint::into_checkpoint`. Feeds `run.get` (`Run.steps[i].stop`).
- **Wire contract & fixtures:**
  - `rust/loopflow-model/src/contract/run.rs` (`Checkpoint`) and `swift/Loopflow/Models/Contract/RunContract.swift` (`Checkpoint`): add required-nullable `workspace_id: Option<WorkspaceId>` / `workspaceId: WorkspaceId?` with strict decoding (`Option::deserialize` / `decode(WorkspaceId?.self, forKey:)`).
  - Bump `REVISION` and `MIN_REVISION` from `52` to `53` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`.
  - Update pinned fixtures: `tests/fixtures/dto/contract_machine_state.json`, `tests/fixtures/dto/contract_run.json`, `rust/loopflow-execution/tests/fixtures/dto/server/machine_stated.json`, `rust/loopflow-execution/tests/fixtures/dto/server/run_got.json`, `rust/loopflow/src/lf/commands/run_target.rs` (unit test JSON), `swift/LoopflowiOSTests/TaskFeedTests.swift`, and regenerate `tests/fixtures/dto/server_schema.json`.
- **Client consumers & absent/error states:**
  - `swift/Loopflow/Views/ReviewContents.swift` (`ReviewCheckpoints.add`): requires non-nil valid compiled `checkpoint.pagePath`, non-nil `checkpoint.workspaceId`, and a matching live (`endedAt == nil`) workspace in `execution.workspaces`. Absent `pagePath`, absent `workspaceId`, or ended/detached Workspace produces zero items and zero Waiting dots; multi-Workspace executions emit at most one item for the checkpoint's Workspace.
  - `swift/LoopflowMac/Work/WorkDetailView.swift`: shows **Open full page** only when `checkpoint.pagePath` is a valid compiled path, `checkpoint.answer == nil`, and `checkpoint.workspaceId` matches a live Workspace in `report.value.workspaces`, navigating directly to that Workspace.
  - `swift/LoopflowMac/Work/WorkWorkflowView.swift`: navigates **Open full page** with `workspace: checkpoint.workspaceId ?? run.workspaceId`.
  - `swift/LoopflowMac/Work/WorkReview.swift`, `WorkReviewView.swift`, `MobileTaskList.swift`, `MobileReviewView.swift`: consume `ReviewCheckpoints` unchanged; no layout or visual changes.
  - `docs/surfaces.md` and `docs/view-ontology.md`: remove the server-limitation sentence and add `workspace_id` to the Checkpoints wire summary.

## Boundaries & security

- **Path containment:** `lf page show` canonicalizes both the target file and the Run's Workspace root before `strip_prefix`, and requires `scratch::is_compiled_page` (`.html`, not `.page.html`) plus clean relative UTF-8 segments (no leading `/`, no `..`). Files outside the Workspace (including symlink escapes) are never recorded on `run_steps.page_path`.
- **Caller provenance & isolation:** `run_steps.lf_process_id` is `UNIQUE` and minted by `graph.rs::spawn`, and updates require `ended_at IS NULL`. Ordinary terminal calls, interactive chat Sessions, ended steps, and spawned `lf -b` helper Sessions cannot overwrite another step's `page_path`.
- **Storage & latency:** One indexed point lookup + single-column `UPDATE` on `run_steps(lf_process_id)` during `lf page show`, one indexed subquery on `park_in`, and zero extra joins on `waiting_checkpoints_in` or `run_in`. `detach_standing_run_from_workspace` already clears `runs.workspace_id` when a Workspace ends, preventing stale Workspace references.
- **Security review:** No auth, credential, remote carrier, or outbound data changes; `ServerOperation::PageUrl` and loopback token minting are unchanged. A dedicated `lf security-review` is not required.

## What goes

- **Removed code:**
  - Hardcoded `page_path: None` in `rust/loopflow-storage/src/sqlite/runs.rs` (`RecordedCheckpoint::into_checkpoint`).
  - Fan-out loop `for workspace in execution.workspaces where workspace.endedAt == nil` in `swift/Loopflow/Views/ReviewContents.swift` (`ReviewCheckpoints.add`).
  - Single-Workspace guess `active.count == 1 ? active.first?.id : nil` in `swift/LoopflowMac/Work/WorkDetailView.swift`.
  - Temporary server-limitation sentence in `docs/surfaces.md`.
- **Exclusions:**
  - No visual/layout changes to Desktop or Mobile SwiftUI views (keeps the Task cleanly on the `code` flow).
  - No changes to `ServerOperation::PageUrl` or loopback capability grants.
  - No retroactive backfill of `page_path` for historical checkpoints already in SQLite.

## Passes

### Pass 1: Storage migration, `lf page show` recording, and Rust wire contract (end-to-end Rust vertical slice)
1. Create migration via `uv run python scripts/new_migration.py run_step_page_path` adding `run_steps.page_path` and updating `restore_reopened_work_execution`; regenerate `rust/loopflow-storage/SCHEMA.md`.
2. Add `SqliteStore` helpers for reading an open step's Workspace checkout path and recording `run_steps.page_path`, update `park_in` to copy `page_path` from `cursor.producer`, and populate `page_path` + `workspace_id` in `waiting_checkpoints_in`, `run_in`, `RecordedCheckpoint::into_checkpoint`, and `ops/run/read.rs`.
3. Wire `record_step_page` into `rust/loopflow/src/lf/commands/page.rs` (handling both `agent_caller().origin_lf_process_id` and `LF_EXECUTION_ID_ENV`, canonical Workspace containment, compiled HTML check, and `tracing::warn!` on store error).
4. Add `workspace_id: Option<WorkspaceId>` to `loopflow_model::contract::Checkpoint`, bump `REVISION`/`MIN_REVISION` to `53` in `wire.rs`, update Rust contract/server DTO fixtures and `run_target.rs` test JSON, and regenerate `tests/fixtures/dto/server_schema.json`.
5. Add unit tests in `runs.rs` (producer propagation, overwrite within step, no leakage across steps, reopen preservation, detached Workspace -> `workspace_id: None`) and an end-to-end integration test in `rust/loopflow/tests/page_tests.rs` executing the `- cmd: page show ...` + `- checkpoint` Flow and verifying `machine.state`, `run.get`, `LF_AGENT_CALLER` recording, and negative cases (chat/ended/outside-workspace/non-HTML).
6. Run focused Cargo tests (`loopflow-storage`, `loopflow-model`, `loopflow` `server::schema::`, `dto_fixtures::`, `page_tests`) and `scripts/check_migrations.py`.

### Pass 2: Swift contract mirror, exact-Workspace Review targeting, docs, and full repo checks
1. Bump `ServerProtocol.revision` and `minRevision` to `53` in `swift/Loopflow/Services/ServerProtocol.swift`, and add required-nullable `workspaceId: WorkspaceId?` (`workspace_id`) to `Checkpoint` in `swift/Loopflow/Models/Contract/RunContract.swift`.
2. Update `ReviewCheckpoints.add` in `swift/Loopflow/Views/ReviewContents.swift` to match only the single live Workspace `checkpoint.workspaceId`, and update `WorkDetailView.swift` and `WorkWorkflowView.swift` to target `checkpoint.workspaceId`.
3. Update Swift test fixtures (`TaskFeedTests.swift`, etc.) and add multi-Workspace and nil-`workspace_id` regression tests in `WorkScopesTests.swift` / `WorkReviewTests.swift` proving zero phantom rows or waiting dots on sibling Workspaces.
4. Remove the temporary server-limitation note from `docs/surfaces.md` and add `workspace_id` to `docs/view-ontology.md`.
5. Run Swift tests (`ContractFixtureTests`, `ServerProtocolTests`, `WorkScopesTests`, `WorkReviewTests`), `scripts/check_repo_rules.py`, `scripts/check_architecture.py`, and `scripts/check_migrations.py`.
