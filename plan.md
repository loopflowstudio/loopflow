# 8511c3 — Carry `workspace_id` on `SessionStatus` so `MachineState` owns Workspace membership

Indivisible change, one PR: move `workspace_id` onto `SessionStatus`, derive it in SQL via `workspaces_live_path` point seeks, bump server protocol revision `58 → 59`, and delete Desktop's first-reading probe logic from #2422.

## Outcome & demo

`MachineState` reports which live Workspace (if any) each Session belongs to on `SessionStatus.workspace_id`. A Desktop Workspace page shows only Sessions in that Workspace from the first frame (preferring the Work's primary Session), watches only mounted panes (`observeSession` opens = 1 on mount instead of N), shows no sibling feed errors or revisit focus races, and reports exact `liveSessions(for: .workspace)`.

**Headless acceptance check (demo):**
1. CLI / MachineState proof:
   ```bash
   lf machine state --json | jq '.machines[].reading.value? // empty | (.works[].sessions[], .unbound_sessions[]) | {id, workspace_id}'
   ```
   Every Session whose `cwd` is inside a live Workspace checkout reports that `WorkspaceId`; a Session outside every live Workspace reports `null`.
2. Desktop proof (headless `swift test`):
   Mount `WorkPage` for a Workspace whose Work has a mounted Session in this Workspace plus sibling Sessions in another Workspace and outside any Workspace:
   - `projection.chatSessions(for: .workspace)` and `projection.liveSessions(for: .workspace)` return only the Workspace's own Sessions (with the Work's primary Session first when present in that Workspace, and own-Work Sessions ahead of cross-bound/unbound Sessions).
   - `fixture.sessionFeedOpens` records exactly `1` `observeSession` open on mount (the mounted pane) and `0` opens for siblings.
   - Moving the mounted Session's `workspace_id` via a `MachineState` push removes its pane and closes its feed.

## Noun inventory

| Noun | Disposition | Notes |
|---|---|---|
| `SessionStatus.workspace_id` (Rust `Option<WorkspaceId>`, Swift `WorkspaceId?`) | **survives** (reshaped) | Single wire home for Session → live Workspace membership across `MachineState`, `WorkAttendance`, `WorkAutoChange`, and `Session` readings. Required-nullable, zero defaults. Distinct behavior: carries physical checkout placement orthogonally to structural Work ownership (`works[].sessions` vs `unbound_sessions`). |
| `Session.workspace_id` (Rust & Swift) | **deleted** | Replaced by `session.status.workspace_id` so the fact is never duplicated or out of sync. |
| Server protocol revision `58 → 59` (`machine::wire::REVISION` / `MIN_REVISION`, `ServerProtocol.revision` / `minRevision`) | **survives** (bumped) | Distinct behavior: strict zero-default wire changes must fail cleanly with `incompatible` at handshake on a mixed-version laptop + always-on peer Machine instead of failing mid-stream on JSON decode. |
| `session_workspace_sql` (`loopflow-storage/src/sqlite/sessions.rs`) | **survives** | One SQL `WITH RECURSIVE` ancestor-seek rule shared by `machine_sessions` and `session_summary` (`read_summary`). |
| `SqliteStore::session_workspace` | **deleted** (collapsed) | Collapsed into `SessionSummary.workspace_id` so `session_get` reads `workspace_id` in the exact same pinned savepoint as `state` and `availability` with no second lock. |
| `MachineSession.workspace` & `SessionSummary.workspace_id` (`Option<WorkspaceId>`) | **survives** | Carry the SQL-resolved `WorkspaceId` from `SqliteStore::machine_sessions` and `read_summary` to `ops::machine_state::sessions` and `ops::session::session_get`. |
| `observe::derived` / filesystem `git::worktree_root` cache for `workspace_id` | **deleted** (passed over) | Brief's proposal; dropped in favor of stored-fact SQL point seeks on `workspaces_live_path` (no disk I/O, no `Fact` watchers, works on missing checkouts). |
| `WorkTreeProjection.workspaceSessions` (`[String: [WorkspaceId: [Report<SessionStatus>]]]`) | **collapsed** into existing projection index | Private index populated in `WorkTreeProjection.init` alongside `workspaces` and `sessionStatuses`; gives O(1) `.workspace` membership across both bound and unbound Sessions. |
| `WorkPage.belongsToPage(_:)` | **deleted** | Discovery-by-first-reading gate from #2422; no longer needed once `chatSessions(for: .workspace)` is exact. |
| `WorkPage` `.workspace` probe `observed` branch | **deleted** | `observed = mounted` for every `ViewAddress.Place`. |
| `WorkPanes.mounted(in:keeping:)` | **survives** | Pure helper from #2422 keeping mounted-pane selection aligned between `WorkPanes.reconcile` and `WorkPage`. |
| `WorkFixtureTransport.failNextSessionFeed()` | **deleted** | Only served the #2422 pre-first-reading discovery retry test. |

Migration-only pieces: **none** (zero schema changes; reads existing `agent_sessions.cwd` and `workspaces.{id, path, ended_at}` columns).

## Source of truth & affected surfaces

### Canonical membership rule (SQL ancestor-seek)

A Session belongs to the live Workspace (`workspaces.ended_at IS NULL`) whose `path` is its normalized `cwd` or closest path ancestor.

Implemented once in `rust/loopflow-storage/src/sqlite/sessions.rs` as `session_workspace_sql(session: &str) -> String`:

```sql
(WITH RECURSIVE parts(prefix, rest) AS (
    SELECT '',
           CASE WHEN substr({session}.cwd, 1, 1) = '/'
                THEN ltrim(rtrim({session}.cwd, '/'), '/')
                ELSE '' END
    WHERE substr({session}.cwd, 1, 1) = '/'
    UNION ALL
    SELECT CASE WHEN instr(rest, '/') > 0
                THEN prefix || '/' || substr(rest, 1, instr(rest, '/') - 1)
                ELSE prefix || '/' || rest END,
           CASE WHEN instr(rest, '/') > 0
                THEN ltrim(substr(rest, instr(rest, '/') + 1), '/')
                ELSE '' END
    FROM parts
    WHERE rest != ''
)
SELECT w.id
FROM parts
JOIN workspaces w
  ON w.path = CASE WHEN prefix = '' THEN '/' ELSE prefix END
 AND w.ended_at IS NULL
ORDER BY length(w.path) DESC
LIMIT 1)
```

Why ancestor-seek instead of a prefix scan (`s.cwd = w.path OR substr(...) = w.path || '/'`):
- Probed with `sqlite3 EXPLAIN QUERY PLAN`: a prefix scan produces `SCAN w USING INDEX workspaces_live_path` + `USE TEMP B-TREE FOR ORDER BY` (967 live rows in `query_plans::MEASURED`, only 33 below `LIVE_SUBSET_ROWS = 1_000`, O(S × W) per read).
- The `WITH RECURSIVE` ancestor-seek produces `SEARCH w USING INDEX workspaces_live_path (path=?)` — zero table/index scans, O(depth) point seeks (~6–8 lookups per Session), staying green under `query_plans::growing_scans` at any workspace count. Do **not** wrap `w.path` in `rtrim()` in the `JOIN`, which would defeat `workspaces_live_path`.
- Using `ltrim(rtrim(cwd, '/'), '/')` and `ltrim(substr(...), '/')` collapses repeated slashes (`//`) and trailing slashes cleanly.

**Write-time path spelling invariant (required for SQL matching):**
- `workspaces_live_path` indexes raw `workspaces.path`, and `session_workspace_sql` matches `w.path = prefix` by exact string equality.
- Normalize real paths outside the SQLite lock via `loopflow_storage::copy::canonicalize_with_missing_tail` (falling back to stripping trailing slashes other than `/` for synthetic non-existent test paths) at:
  - Session creation (`loopflow-execution/src/store/sessions.rs::create_session` and `ensure_primary_session`), which covers `capture.rs::record_row`, `ops/session/primary.rs`, and `HarnessKind::ALL`.
  - Session relocation (`relocate_session`, `reopen_moved_session`, `admit_session_workspace` callers in `ops/session/primary.rs`, `ops/work_move/packet.rs`, `git/turn_snapshots.rs`, or a small pure helper normalizing `Path` before SQLite write).
  - Workspace reservation (`reserve_workspace` / `write_task_checkout_in`): strip any trailing slash (except `/`) so stored `workspaces.path` always matches `parts` prefixes.

**Freshness (verified against migrations and `read_stream.rs`):**
- `session_fence_locator_insert` sets `fence_locator` on every `agent_sessions` INSERT, so every later UPDATE (`admit_session_workspace`, `relocate_session`, `reopen_moved_session`) fires `store_revision_agent_sessions_update` (`domain = 'sessions'`).
- Every INSERT/UPDATE/DELETE on `workspaces` (comparing `path`, `ended_at`, `work_id`) fires `store_revision_workspaces_*` (`domain IN ('planning', 'task_updates')`).
- `Watch::Machine` (`Read::MachineStateGet`) and `Watch::History` (`Read::SessionShow`) both wake on `StoreRevisions::displayed()` (which includes `planning` and `sessions`). No new triggers or migration needed.

**Accepted divergence from the old `git::worktree_root` rule:**
- A `cwd` inside an unregistered nested git repo beneath a live Workspace maps to the outer Workspace (old rule returned `None`).

### Wire, protocol revision & every consumer

- **Protocol revision (`58 → 59`) & upgrade note:**
  - Bump `REVISION` and `MIN_REVISION` from `58` to `59` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`.
  - Update `58 → 59` in `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status}.json`.
  - Add `release/unreleased/session-status-workspace-id.md` noting the coordinated upgrade to protocol revision 59 (no SQLite migration required).
- **Rust contract (`rust/loopflow-model/src/contract/session.rs`):**
  - `SessionStatus` gains `#[serde(deserialize_with = "Option::deserialize")] pub workspace_id: Option<WorkspaceId>`.
  - `Session.workspace_id` is removed (`#[serde(deny_unknown_fields)]` rejects it).
- **Rust storage & ops:**
  - `SqliteStore::machine_sessions` selects `session_workspace_sql("s")` in both the active arm and the dormant arm (`MachineSession.workspace: Option<WorkspaceId>`).
  - `SessionSummary` (`rust/loopflow-storage/src/session.rs`) gains `pub workspace_id: Option<WorkspaceId>`, projected via `session_workspace_sql("s")` inside `read_summary` / `projected_session_summaries` (same pinned savepoint as `state` and `availability`, no separate `SqliteStore::session_workspace` method).
  - `ops::machine_state::sessions` copies `session.workspace` onto `SessionStatus.workspace_id` for both dormant and live rows.
  - `ops::session::session_get` copies `summary.workspace_id` onto `status.workspace_id`, deleting its `git::worktree_root` + `store.workspace_at` lookup.
  - `ops::machine_state` test (`machine_state.rs:1278`) asserts `row.workspace_id == served.status.workspace_id` alongside availability.
- **DTO schema & fixtures:**
  - Regenerate `tests/fixtures/dto/server_schema.json` via `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
  - Update `SessionStatus` objects (include at least one non-null `WorkspaceId` and one `null`):
    - `tests/fixtures/dto/contract_machine_state.json`
    - `tests/fixtures/dto/contract_session.json` (move `workspace_id` inside `status`)
    - `tests/fixtures/dto/contract_work_attendance.json`
    - `rust/loopflow-execution/tests/fixtures/dto/server/machine_stated.json`
    - `rust/loopflow-execution/tests/fixtures/dto/server/session_got.json` (move `workspace_id` inside `status`)
- **Swift shared contract (`swift/Loopflow/Models/Contract/SessionContract.swift`):**
  - `SessionStatus` gains `public let workspaceId: WorkspaceId?` with `CodingKeys` case `workspaceId = "workspace_id"`, decoded strictly via `fields.decode(WorkspaceId?.self, forKey: .workspaceId)` (zero defaults).
  - `Session.workspaceId` is deleted.
- **Desktop (`swift/LoopflowMac/`):**
  - `WorkTreeProjection`: index every reported Session with a non-null `workspaceId` (from both `work.sessions` and `unboundSessions`) into `workspaceSessions[machine][workspaceId]` during `init`. `sessionAddresses(for: .workspace(machine, id))` checks `workspace(selection)` (respecting `includingCached || workspace.cachedAt == nil`) and returns `workspaceSessions[machine]?[id] ?? []`, ordering Sessions bound to `workspace.value.workId` ahead of cross-bound/unbound Sessions. In `chatSessions(for:)`, for `.workspace` with a `workId`, prefer `primarySession(for: workId)` if present in that Workspace (matching `.work(id)` behavior). Both `chatSessions(for: .workspace)` and `liveSessions(for: .workspace)` become exact, including cross-bound/unbound Sessions whose `cwd` is inside that Workspace.
  - `WorkPage` (`WorkSessionDeckView.swift`): delete `belongsToPage`, the `.workspace` probe branch for `observed` (`observed = mounted` unconditionally), and the early `guard belongsToPage(session) else { return }` in `read(_:)`.
  - `WorkSessionPane` (`WorkSessionDeckView.swift:807, 835`): read `presentation.status.value.workspaceId` (immediately available from `MachineState`, from the same snapshot as `projection.workspace(...)`).
- **Desktop test transport (`swift/LoopflowTests/WorkFixtureTransport.swift`):**
  - Update inline `SessionStatus` / `Session` JSON, update `moveWorkspace` (`WorkFixtureTransport.swift:1124`) to check `$0.status.workspaceId == workspace.id`, delete `failNextSessionFeed`, and update `setSessionWorkspace` to publish updated `MachineState` + `Session`.
- **Mobile (`swift/LoopflowiOS*`):** decodes `SessionStatus` through the shared contract; no UI changes, only update inline test JSON in `swift/LoopflowTests/MobileAgentsTests.swift:114` and `swift/LoopflowiOSTests/TaskFeedTests.swift:247`, and verify the iOS build/tests pass.
- **Docs (written upfront):**
  - `docs/surfaces.md` — Workspace page watches only the Sessions open in its panes.
  - `docs/server.md` — protocol revision `58 → 59` and `SessionStatus.workspace_id` contract with `lf machine state --json` example.
  - `release/unreleased/session-status-workspace-id.md` — coordinated upgrade note for protocol revision 59 and wire migration from `Session.workspace_id` to `SessionStatus.workspace_id`.

### Absent & error states

- `workspace_id: null` means the Session's `cwd` is outside every live Workspace on that Machine (for example, a repository's primary checkout, a retired Workspace, or a non-workspace directory). It is never omitted from JSON; an absent key fails decoding in both Rust and Swift.
- When a Machine's reading is cached (`cachedAt != nil`), `liveSessions(for: .workspace)` returns `[]` while `chatSessions(for: .workspace)` retains cached Sessions of that Workspace so panes remain visible while offline.
- Mounted pane feed errors retain existing **Retry** and "feed closed" notices; unmounted or sibling-Workspace Sessions never open a feed and therefore never surface errors on this page.

## Boundaries & security

- **Performance & scale:** SQL ancestor-seek runs at most `path_depth` (~6–10) B-tree point seeks on `workspaces_live_path` per candidate Session (~121 candidates in `MEASURED`), replacing O(S × W) scans or O(S) filesystem probes. `query_plans::machine_sessions_plan_over_candidates_and_seek_by_work` verifies zero growing scans (both unanalyzed and analyzed against `MEASURED`).
- **Recovery:** moving a Session to another Workspace (or ending its Workspace) advances `sessions` or `planning`, pushing a fresh `MachineState` that drops the Session from `chatSessions(for: .workspace)` and reconciles its pane and feed away cleanly.
- **Security & privacy:** no auth, secrets, outbound data, credential forwarding, Mobile/Tailscale auth, or untrusted-input changes. `lf security-review` is not required.

## What goes

- `Session.workspace_id` in `rust/loopflow-model/src/contract/session.rs` and `swift/Loopflow/Models/Contract/SessionContract.swift` (and its top-level key in `contract_session.json`, `session_got.json`, `WorkFixtureTransport.swift`).
- `git::worktree_root` + `store.workspace_at` lookup in `rust/loopflow-execution/src/ops/session.rs:1991–1992` (`store.workspace_at` itself stays for its other callers).
- `WorkPage.belongsToPage(_:)`, the `.workspace` `observed` probe branch, the "Keep it after the probe ends" comment, and the `belongsToPage` early return in `swift/LoopflowMac/Work/WorkSessionDeckView.swift`.
- #2422 discovery-by-first-reading test `workspacePageCanRetryBeforeTheFirstSessionReading` in `swift/LoopflowTests/WorkDesktopTests.swift` and `WorkFixtureTransport.failNextSessionFeed()` in `swift/LoopflowTests/WorkFixtureTransport.swift`.
- **Exclusions:** `ops/session/workspace.rs` (legacy CLI `lf session ls` workspace resolver) and `checkout_conversation` stay untouched; no SQLite migration.

## Visual Intent

No new controls, layout changes, or chrome additions. Deleting the first-reading probe eliminates transient sibling "unavailable" callouts on Workspace page mount/revisit.

- **Chrome budget:** unchanged. Single `WindowHeader`, single `PaneHeader` per mounted pane (≤ 38 pt, ≤ 3 trailing controls), resting composer unchanged. Removes transient sibling error callouts from the Workspace canvas and Brief.
- **Hierarchy:** unchanged. Mounted Session panes dominate in a one-second squint; `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` preserved.
- **Surfaces and themes:** reuses existing `LoopflowDesign` primitives (`Pane`, `PaneHeader`, `InlineCallout`) on a single stage level; error callouts appear only for mounted panes across all 24 bundled themes.
- **Visual verification:** run `uv run python scripts/loopflow-dev.py screenshots` (and `--catalog` if needed) on the `desktop` flow and inspect rendered PNGs of the Workspace page across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Passes

1. **Storage rule, write-time path normalization & query plan (riskiest first).**
   Add `session_workspace_sql`, `MachineSession.workspace`, and `SessionSummary.workspace_id` in `rust/loopflow-storage/src/sqlite/sessions.rs` and `rust/loopflow-storage/src/session.rs`. Normalize real `cwd` paths via `canonicalize_with_missing_tail` (with trailing-slash strip fallback for synthetic paths) at Session creation/relocation boundaries (`store/sessions.rs`, `ops/session/primary.rs`, `ops/work_move/packet.rs`, `git/turn_snapshots.rs`) and strip trailing slashes on `workspaces.path` writes (`reserve_workspace`, `write_task_checkout_in`). Verify `query_plans::machine_sessions_plan_over_candidates_and_seek_by_work` and session summary query plans pass with zero growing scans (unanalyzed + `MEASURED`). Add unit tests in `sqlite/sessions.rs`: exact path, subdirectory, trailing slash, repeated slash (`//`), nested Workspaces pick deepest, ended Workspace ignored (falls back to live ancestor or `None`), sibling prefix `/a/ws-2` not matched by `/a/ws`, root `/`, empty/relative cwd, dormant arm, and symlinked `cwd` canonicalization.
2. **Rust wire, protocol rev 59, ops, schema & fixtures.**
   Bump `REVISION`/`MIN_REVISION` `58 → 59` in `rust/loopflow-execution/src/machine/wire.rs`, update `hello.json`/`welcome.json`/`status.json`, and add `release/unreleased/session-status-workspace-id.md`. Move `workspace_id` from `Session` to `SessionStatus` in `rust/loopflow-model/src/contract/session.rs`. Wire `session.workspace` through `ops/machine_state.rs` and `summary.workspace_id` through `ops/session.rs` (deleting `worktree_root`/`workspace_at` there). Update `ops/session/tests.rs` (fixtures + line 2516), `ops/machine_state.rs:1278` (assert agreement between `machine_state` and `session_get`), and any Rust tests constructing `SessionStatus`. Regenerate `tests/fixtures/dto/server_schema.json` and update the 5 contract/server JSON fixtures. Verify `loopflow-model` contract round-trip & required-key tests and `loopflow` schema tests pass.
3. **Swift contract, protocol rev 59, Desktop & Mobile tests.**
   Bump `ServerProtocol.revision`/`minRevision` `58 → 59`. Update `SessionContract.swift`, `WorkTreeProjection.swift` (`workspaceSessions` index + exact `.workspace` lookup + own-Work/primary Session ordering), `WorkSessionDeckView.swift` (delete probe logic, read `presentation.status.value.workspaceId`), `WorkFixtureTransport.swift` (update inline JSON, update `moveWorkspace` line 1124, delete `failNextSessionFeed`, update `setSessionWorkspace` to publish updated `MachineState` + `Session`), `MobileAgentsTests.swift`, `TaskFeedTests.swift`, and `ContractFixtureTests.swift` (assert `workspaceId` non-null/null round-trip + absent-key decode failure). Update `WorkDesktopTests.swift`: delete `workspacePageCanRetryBeforeTheFirstSessionReading`, rewrite `workspacePageWatchesOnlyMountedSessionsAfterDiscovery` to prove zero probe opens for siblings (`sessionFeedOpens == [own: 1]`), exact `liveSessions`/`chatSessions` (including bound, primary-first, and unbound), Retry on a mounted pane, and pane removal + feed close on `MachineState` move. Run Desktop (`scripts/test_desktop.sh`), `ServerProtocolTests`, iOS tests, and `DesignDisciplineTests|DesignRatchetTests`.
4. **Docs & rendered screenshots.**
   Update `docs/surfaces.md:1207`. Capture and inspect Desktop screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, then run `uv run python scripts/test.py` suites for all touched surfaces.

## Deferred findings

- **Legacy CLI Session → Workspace resolver (`ops/session/workspace.rs`, separate outcome, medium cost):** `lf session ls` and `lf session show` (CLI `SessionCard`) still compute `SessionWorkspace { machine_id, worktree, task_id, unavailable }` via `git::worktree_root` and `task_checkout_paths()` rather than `WorkspaceId`. Kept out of scope for 8511c3 because CLI output also distinguishes missing-on-disk directories and primary checkouts without a `workspaces` row.
- **Note — Pre-existing uncanonicalized Session rows:** an already-open Session recorded before this PR via a macOS symlink (e.g. `/var/...` while its Workspace is `/private/var/...`) will report `workspace_id: null` until restarted or relocated. Managed checkouts under `~/.lf/workspaces` are unaffected; no migration unless seen in real use.
- **Note — Unregistered nested git repositories:** a `cwd` inside a nested git repo beneath a live Workspace now maps to the enclosing Workspace rather than `null`, matching how submodules or scratch repos inside a Task checkout belong to that Workspace.
