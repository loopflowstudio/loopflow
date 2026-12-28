# Plan: Serve checkpoint `page_path` for Review waiting dots

## Outcome & demo

When a Flow step presents a compiled HTML review page via `lf page show` and the Run parks at a checkpoint, the Machine serves that checkout-relative `page_path` on `Checkpoint` in both `machine.state` and `run.get`. Desktop and Mobile Review lists resolve the checkpoint page against the one Workspace that hosts the checkpoint's Run — the Workspace whose already-served `primary_run_id` equals `checkpoint.run_id` — eliminating multi-Workspace phantom rows and waiting dots. They show the amber Waiting dot on real Machines when the Run waits for a person's answer, enable **Open full page** in Brief against that exact Workspace, and `docs/surfaces.md` drops the temporary server-limitation note.

The wire schema does not change. `Checkpoint.page_path` already exists and starts carrying a value; the Run → Workspace link already travels as `Workspace.primary_run_id` (`machine.state`) and `Run.workspace_id` (`run.get`), both derived from `runs.workspace_id`.

### Headless acceptance check

1. **End-to-end Run → checkpoint → served wire check** (automated Rust integration test in `rust/loopflow/tests/page_tests.rs`, runnable without an LLM or display):
   - In a temporary git repo and private `LF_HOME`, create a compiled HTML page `.lf/scratch/review.html` and admit a Task with an inline Flow:
     ```yaml
     - cmd: page show .lf/scratch/review.html --print
     - checkpoint: review
     ```
   - Wait for the checkpoint, then read `lf machine state --json` and `lf run <run_id> --json`.
   - Verify the waiting checkpoint carries `"page_path": ".lf/scratch/review.html"` in both responses.
   - Verify the Workspace link clients use: in `machine.state`, exactly one entry of the execution's `workspaces` has `primary_run_id == checkpoint.run_id` and it is the Task's Workspace; in `run.get`, `Run.workspace_id` is that same Workspace.
   - Verify a second step calling `lf page show` with `LF_AGENT_CALLER.origin_lf_process_id` set to an active step's `lf_process_id` (matching every harness launch path) records `page_path`, while calls from a plain terminal, an interactive chat Session not backing an open Run step, an already-ended Run step, a non-HTML file, or a file outside the Run's Workspace leave `page_path` unchanged.
2. **Contract, migration, and Swift Review checks**:
   ```bash
   cargo test -p loopflow-storage --lib sqlite::runs::
   cargo test -p loopflow --test integration dto_fixtures::
   git diff --exit-code main -- tests/fixtures/dto/server_schema.json   # schema must not move
   swift test --disable-sandbox --package-path swift --filter 'WorkScopesTests|WorkReviewTests'
   uv run python scripts/check_migrations.py
   uv run python scripts/check_repo_rules.py
   uv run python scripts/check_architecture.py
   ```

## Noun inventory

| Noun | Disposition | Reason / behavior |
|---|---|---|
| `run_steps.page_path` (SQLite column) | **survives** (new column on existing `run_steps`) | The single persisted record of the last compiled HTML page shown during an executed Run step. Lives only on the step that showed it. |
| Copy of `page_path` on the checkpoint stop row | **collapsed** into a read-time lookup | A checkpoint's page is its producer step's page: `stop_payload` already stores `$.cursor.producer`, and `run_steps.lf_process_id` is `UNIQUE`. Deriving at read keeps one owner, leaves `park_in` alone, and needs no trigger change (reopen already restores `stop_payload`). |
| `RecordedCheckpoint.page_path` | **survives** (field on existing struct) | Carries the producer's `page_path` from SQLite into `RecordedCheckpoint::into_checkpoint` instead of hardcoding `None`. |
| `Checkpoint.page_path` (Rust + Swift wire DTO) | **survives** (existing field, unchanged shape) | Checkout-relative compiled HTML path (`Option<String>`) served on `machine.state` and `run.get`. |
| `Checkpoint.workspace_id` | **collapsed** into `Workspace.primary_run_id` / `Run.workspace_id` | Would be a second wire copy of `runs.workspace_id`. Waiting checkpoints come only from a Work's unreplaced primary Run (`waiting_checkpoints_in`), and `machine_state.rs` already serves `primary_run_id` per Workspace from `runs.workspace_id`. The client joins `workspace.primaryRunId == checkpoint.runId`. |
| `wire::REVISION` / `MIN_REVISION` bump (52 → 53) | **collapsed** | No schema change, so no bump, no `server_schema.json` regeneration, no Swift `Checkpoint` decoder change. |
| `ReviewCheckpoints` (Swift projection) | **survives** (reshaped) | Keeps the single-pass projection of listed pages and `waiting` targets, matching only the live Workspace with `primaryRunId == checkpoint.runId` instead of looping over every live Workspace. |
| `WorkDetailView` single-Workspace heuristic (`active.count == 1 ? active.first?.id : nil`) | **deleted** | Replaced by the same `primaryRunId == checkpoint.runId` lookup against live `report.value.workspaces`. |
| `docs/surfaces.md` server-limitation sentence | **deleted** | Temporary caveat from PR #2360 removed now that the server serves `page_path`. |
| New server RPC or `ServerOperation::PageUrl` step field | **collapsed** | Not introduced; `lf page show` writes directly to the existing local `SqliteStore` (same writer model as `graph.rs`), leaving `PageUrl` wire shape unchanged. |

### Migration-only pieces

- One additive SQLite migration via `uv run python scripts/new_migration.py run_step_page_path`:
  1. `ALTER TABLE run_steps ADD COLUMN page_path TEXT;`
  2. Regenerate `rust/loopflow-storage/SCHEMA.md` via `uv run python scripts/schema_page.py`.
- `restore_reopened_work_execution` is not touched: it already copies `stop_payload` (and restores `runs.workspace_id`) onto the reopened checkpoint row, so the producer lookup keeps working.
- No `-- leaving:` marks and no table rebuilds (`store_revision_run_steps_update` has no `WHEN` column filter, so updates to `run_steps.page_path` automatically advance `runs`, `graphs`, and `task_updates` revisions; `run_steps_launch_is_immutable` permits updating `page_path` on an open step — confirm in the storage test).

## Source of truth & affected surfaces

- **Canonical write path (`lf page show`):**
  - `rust/loopflow/src/lf/commands/page.rs` (`open` → `record_step_page`): after `mint_loopback_url(&resolved)` succeeds, checks `scratch::is_compiled_page(&resolved)` and resolves the active step's `LfProcessId` from:
    1. `journal::agent_caller().map(|c| c.origin_lf_process_id)` — set by every harness on skill steps.
    2. Fallback `std::env::var(journal::LF_EXECUTION_ID_ENV)` — set by `graph.rs::spawn` on direct Flow command steps (`- cmd: page show ...`), since `Commands::Page` dispatches in `lf.rs` before `journal::admit_process`.
  - If no step process ID is present (plain terminal call), returns immediately without opening SQLite.
  - Opens the existing local store the way `page.rs::load_session` already does (`store::read_existing_registry()`), returning early when there is none. Queries the open `run_steps` row (`WHERE s.lf_process_id = ?1 AND s.ended_at IS NULL`) joined to `runs` and live `workspaces` (`w.ended_at IS NULL`) to obtain the Run's Workspace checkout path.
  - If no open `run_steps` row matches (ordinary interactive chat Session, already-ended Run step, or headless child Session spawned via `lf -b` with its own `origin_lf_process_id`), does nothing.
  - Canonicalizes the Workspace path (falling back to `repo::working_directory_in` only when `runs.workspace_id` is NULL), strips that prefix from `resolved`, rejects paths outside the root or containing `..`/leading `/`/non-UTF-8, normalizes separators to `/`, and runs `UPDATE run_steps SET page_path = ?2 WHERE lf_process_id = ?1 AND ended_at IS NULL`. Last `lf page show` in a step wins.
  - Best-effort recording: any SQLite error logs `tracing::warn!` without breaking `lf page show` or its printed loopback URL.
- **Checkpoint page is derived, never copied:**
  - A checkpoint's page is `(SELECT p.page_path FROM run_steps p WHERE p.lf_process_id = json_extract(s.stop_payload, '$.cursor.producer'))`. `park_in` and the reopen trigger stay as they are.
  - Every builtin and repo Flow with a review checkpoint (`code`, `feature`, `redesign`, `research`, `desktop`, `mobile`) places its review skill immediately before `- checkpoint`, so `cursor.producer` identifies that exact step. A leading checkpoint, a step that never called `lf page show`, or a moved Task on a fresh Machine (the producer's `run_steps` row is absent there) naturally reads `NULL` — no stale page leaks from an earlier step or a missing checkout.
- **Canonical read paths** (`rust/loopflow-storage/src/sqlite/runs.rs`):
  - `waiting_checkpoints_in`: adds the producer subquery to its select and passes it through `RecordedCheckpoint`. Only open stops are scanned, each a unique-index point lookup. Feeds `machine_state` (`WorkExecution.checkpoints`) and `waiting_checkpoints()`.
  - `run_in`: the same subquery on stop rows. Feeds `run.get` (`Run.steps[i].stop`). `rust/loopflow-execution/src/ops/run/read.rs` needs no change beyond what `into_checkpoint` already receives.
- **Wire contract & fixtures:**
  - No DTO, schema, or protocol revision change. Set a non-null `page_path` on one waiting checkpoint in `tests/fixtures/dto/contract_machine_state.json` only if a Swift or Rust test needs a pinned example; the round-trip already covers both `null` and string.
- **Client consumers & absent/error states:**
  - `swift/Loopflow/Views/ReviewContents.swift` (`ReviewCheckpoints.add`): requires a valid compiled `checkpoint.pagePath` and a live (`endedAt == nil`) Workspace in `execution.workspaces` with `primaryRunId == checkpoint.runId`. Absent `pagePath`, or no such Workspace (ended/detached, since `detach_standing_run_from_workspace` clears `runs.workspace_id`), produces zero items and zero Waiting dots; multi-Workspace executions emit at most one item.
  - `swift/LoopflowMac/Work/WorkDetailView.swift`: shows **Open full page** only when `checkpoint.pagePath` is a valid compiled path, `checkpoint.answer == nil`, and a live Workspace in `report.value.workspaces` has `primaryRunId == checkpoint.runId`, navigating directly to that Workspace. Share the lookup with `ReviewCheckpoints` as one small `WorkExecution` helper rather than writing the predicate twice.
  - `swift/LoopflowMac/Work/WorkWorkflowView.swift`: unchanged; it already navigates with `run.workspaceId`.
  - `swift/LoopflowMac/Work/WorkReview.swift`, `WorkReviewView.swift`, `MobileTaskList.swift`, `MobileReviewView.swift`: consume `ReviewCheckpoints` unchanged; no layout or visual changes.
  - `docs/surfaces.md` and `docs/orchestration.md`: updated in `write-docs` (drops the temporary server-limitation note in `docs/surfaces.md` and documents how `lf page show` populates `Checkpoint.page_path` and exact-Workspace Review/Brief targeting). `docs/view-ontology.md` needs no change.

## Boundaries & security

- **Path containment:** `lf page show` canonicalizes both the target file and the Run's Workspace root before `strip_prefix`, and requires `scratch::is_compiled_page` (`.html`, not `.page.html`) plus clean relative UTF-8 segments (no leading `/`, no `..`). Files outside the Workspace (including symlink escapes) are never recorded on `run_steps.page_path`.
- **Caller provenance & isolation:** `run_steps.lf_process_id` is `UNIQUE` and minted by `graph.rs::spawn`, and updates require `ended_at IS NULL`. Ordinary terminal calls, interactive chat Sessions, ended steps, and spawned `lf -b` helper Sessions cannot overwrite another step's `page_path`.
- **Storage & latency:** One indexed point lookup + single-column `UPDATE` on `run_steps(lf_process_id)` during `lf page show`; one unique-index subquery per open stop in `waiting_checkpoints_in` and per stop row in `run_in`. Check the `waiting_checkpoints_in` plan still drives from `run_steps_open_stops` (`crate::query_plans`).
- **Security review:** No auth, credential, remote carrier, or outbound data changes; `ServerOperation::PageUrl` and loopback token minting are unchanged. A dedicated `lf security-review` is not required.

## What goes

- **Removed code:**
  - Hardcoded `page_path: None` in `rust/loopflow-storage/src/sqlite/runs.rs` (`RecordedCheckpoint::into_checkpoint`).
  - Fan-out loop `for workspace in execution.workspaces where workspace.endedAt == nil` in `swift/Loopflow/Views/ReviewContents.swift` (`ReviewCheckpoints.add`).
  - Single-Workspace guess `active.count == 1 ? active.first?.id : nil` in `swift/LoopflowMac/Work/WorkDetailView.swift`.
  - Temporary server-limitation sentence in `docs/surfaces.md`.
- **Exclusions:**
  - No wire DTO, schema, or protocol revision change.
  - No visual/layout changes to Desktop or Mobile SwiftUI views (keeps the Task cleanly on the `code` flow).
  - No changes to `ServerOperation::PageUrl` or loopback capability grants.
  - No retroactive backfill of `page_path` for historical checkpoints already in SQLite.

## Passes

### Pass 1: Storage migration, `lf page show` recording, and served `page_path` (end-to-end Rust vertical slice)
1. Create migration via `uv run python scripts/new_migration.py run_step_page_path` adding `run_steps.page_path`; regenerate `rust/loopflow-storage/SCHEMA.md`.
2. Add `SqliteStore` helpers for reading an open step's Workspace checkout path and recording `run_steps.page_path`; add the producer subquery to `waiting_checkpoints_in` and `run_in` and carry it through `RecordedCheckpoint::into_checkpoint`.
3. Wire `record_step_page` into `rust/loopflow/src/lf/commands/page.rs` (handling both `agent_caller().origin_lf_process_id` and `LF_EXECUTION_ID_ENV`, canonical Workspace containment, compiled HTML check, and `tracing::warn!` on store error).
4. Add unit tests in `runs.rs` (checkpoint reads its producer's page, overwrite within a step, no leakage from an earlier step, reopened checkpoint still reads the page, checkpoint with no producer reads `None`) and an end-to-end integration test in `rust/loopflow/tests/page_tests.rs` executing the `- cmd: page show ...` + `- checkpoint` Flow and verifying `machine.state`, `run.get`, the `primary_run_id` link, `LF_AGENT_CALLER` recording, and negative cases (chat/ended/outside-workspace/non-HTML).
5. Run focused Cargo tests (`loopflow-storage` `sqlite::runs::`, `dto_fixtures::`, `page_tests`) and `scripts/check_migrations.py`; confirm `tests/fixtures/dto/server_schema.json` is unchanged.

### Pass 2: Exact-Workspace Review targeting in Swift, docs, and repo checks
1. Update `ReviewCheckpoints.add` in `swift/Loopflow/Views/ReviewContents.swift` and **Open full page** in `WorkDetailView.swift` to use the live Workspace with `primaryRunId == checkpoint.runId`.
2. Add multi-Workspace and no-matching-Workspace regression tests in `WorkScopesTests.swift` / `WorkReviewTests.swift` proving zero phantom rows or waiting dots on sibling Workspaces; set `primaryRunId` on the fixture Workspaces those tests rely on.
3. Confirm `docs/surfaces.md` and `docs/orchestration.md` (updated in `write-docs`) still match the finished implementation.
4. Run Swift tests (`WorkScopesTests`, `WorkReviewTests`), `scripts/check_repo_rules.py`, `scripts/check_architecture.py`, and `scripts/check_migrations.py`.

## Deferred findings

For `ship-review`; none of these block the build.

- **Stale clients fan out until they update (note).** With no `MIN_REVISION` bump, a Desktop or Mobile build from before this change keeps its fan-out loop and, once the server sends a real `page_path`, lists the page under every live Workspace of a multi-Workspace Work. A bump would instead refuse those clients outright. Chosen: no bump — a duplicate row on an old phone is milder than a refused connection. Challenge if multi-Workspace Works turn out common on Mobile.
- **The page is captured as a side effect of a display command (constraint kept).** The checkpoint's page is whatever compiled page the producer step last passed to `lf page show`. Recorded direction from the Task brief; the alternative is a Flow-declared page on `- checkpoint`. A step that shows two pages (a draft, then the real one) gets the last; a step that shows an unrelated compiled page last gets that one.
- **Producer adjacency (note).** A Flow that puts a non-presenting step between the review skill and `- checkpoint` (for example `- cmd: sync`) serves `page_path: null`. No shipped Flow does this. Walking back to the nearest earlier step with a page would trade this for stale-page leaks; not worth it without a real Flow.
- **`lf page show` writes the store from the CLI process (note).** Matches how `graph.rs` writes `run_steps` and how `page.rs` already reads Sessions. Separate outcome if Run-step writes move behind the server.
- **Swift files change on the `code` flow (note).** `ReviewContents.swift` and `WorkDetailView.swift` change a predicate, not a layout. If the implementation ends up touching what renders, the Task belongs on `desktop`.
