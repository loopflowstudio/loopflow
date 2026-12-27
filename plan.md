# Plan: `HostNames::Rex` live tab naming and scope-aware `lf open --host rex`

## Outcome & demo

1. **Live Rex tab naming (`HostNames::Rex`)**: Any interactive Loopflow session running inside a Rex terminal (direct launch or held-terminal relay) automatically names its Rex window (tab) after its live Repository, Wave, or Task/Run identity and updates the tab label as session title, availability, or Run state changes—without touching the enclosing Rex session label or renaming another window if the block detaches or moves between sessions.
2. **Scope-aware launching (`lf open --host rex --scope <all|repo|repo/wave>`)**: Opening a portfolio, Repository, or Wave creates one named Rex session containing the right set of Repository, Wave, or Run/Task tabs instead of creating one session per leaf Task or dumping every leaf Task across a Repository into one flat session.

### Headless acceptance checks

- **Mocked / CI-safe end-to-end check** (bounded peer, no live Rex required):
  ```bash
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
    cargo test -p loopflow-execution --lib terminal_title:: < /dev/null && \
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
    cargo test -p loopflow --test work_open_tests scope_ < /dev/null
  ```
- **Live isolated Rex check** (against the installed Rex server binary, isolated socket in `/tmp`):
  1. `LOOPFLOW_TEST_REX="/Users/jack/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"` running `lf open --host rex --server unix://<tmp>/rex.sock --scope <repo>/<wave> --no-focus --json` creates one Rex session labeled `<repo>/<wave>` with the Wave tab plus its started Run/Task tabs.
  2. Attaching a Task session in an isolated Rex window and advancing its primary Run from `kickoff` → `After-explore` breakpoint updates `session.view`'s `windows[].label` via `session.set_window_label` while leaving `session.label` unchanged.
  3. Dry-run preview works headlessly without a Rex server: `lf open --host rex --scope <repo>/<wave> --explain --json` lists the exact tabs and session target.

## Noun inventory

| Noun | Disposition | Rationale / target |
|---|---|---|
| `HostNames::Rex` | **survives** (new variant on existing `HostNames` enum) | Distinct host control channel (`rex api call target.resolve` / `session.list_blocks` / `session.set_window_label`) parallel to `HostNames::Cmux` and `HostNames::Tmux`. |
| `StoreRevisions.runs` / `TitleRevisions.runs` | **survives** (new field on existing internal structs) | `runs`, `run_steps`, and `run_attempts` triggers bump `store_revisions.domain = 'runs'`; primary-to-non-primary transitions only bump `'runs'`, not `'planning'` or `'graphs'`. |
| `SessionIdentity` (internal helper in `terminal_title.rs`) | **collapsed** into `session_title()` | Unifies existing `session_task()` + `store.primary_scope()` lookup so Repository, Wave, Task/Run, and unbound chat sessions share one title formatter without adding a new public type. |
| `OpenScope` (`All`, `Repository`, `Wave`) | **survives** (new parsed enum + `--scope` flag on `OpenArgs`) | Distinct 1-level-down fractal launch contract (`all` → Repositories, `repo` → Waves + wave-less started Tasks, `repo/wave` → Wave + started Runs/Tasks) that `--workspace` cannot express. |
| `WorkspaceTask.has_wave` | **collapsed** into existing `WorkspaceTask` in `selections.rs` | Single SQL boolean (`nearest_area('t.id') IS NOT NULL`) so `--scope <repo>` can include wave-less started Tasks without duplicating the `open_workspace_tasks` query. |
| `open_workspace_tasks(..., wave: Option<&WaveId>)` | **collapsed** to `wave: Option<&WorkId>` | Unified Work tree Waves can carry `WorkId` (`task_` or bare UUID); `wave_work_subtree` already queries `tasks.id` directly, eliminating legacy `WaveId`-only limitation. |
| `lf open --workspace` | **survives** (unchanged) | Kept intact for existing `--workspace` callers, Desktop backlog URLs, and multi-Machine SSH `remote_open` fan-out. |
| `Rex` session label reuse / host-side reconciliation state | **deleted / excluded** | Not introduced. Consistent with `workspace.rs` ("LF records no host, container, tab, layout or creation state"): each `--scope` launch creates a fresh named container and never mutates hand-arranged sessions. |
| SQLite migrations | **none** | Zero schema changes required; all tables, views, and `store_revisions` triggers already exist. |

## Source of truth & affected surfaces

### 1. Live tab titles (`rust/loopflow-execution/src/terminal_title.rs`)

- **Canonical sources of truth**:
  - Session identity & title: `agent_sessions` (`store.session`), `store.primary_scope(&session.id)` (`PrimaryScope::Repository`, `PrimaryScope::Named`, `PrimaryScope::Task`), `store.task`, `store.work_by_id`, `store.get_wave`.
  - Availability: `session_projection::session_summary_with_deadline(store, conversation, now)` (returns `(summary, next_deadline)`).
  - Run state: `task_work::task_graph(store, &task.id)` (`TaskGraphPosition::Run { running, at, .. }`, `Breakpoint { step, blocker, .. }`, `At { step }`) plus pause state (`work_local.paused_at` / `TaskGraph::read`).
  - Wake trigger: `store.revisions()` (`StoreRevisions { planning, sessions, graphs, runs, .. }`) via `TitleRevisions`.
- **Title formatting rules** (shared by OSC 0 `OutputTitle`, `TerminalTitle::prepare`, `HostNames::Cmux`, `HostNames::Tmux`, `HostNames::Rex`):
  - **Task / Run session** (`session.task_id` on a non-Wave Task): `<task.identifier> <purpose>[ · <standing>]`, where `<standing>` joins present parts with `" · "`:
    - `"Available"` when `summary.available` is true.
    - Run / Flow status from `TaskGraph`:
      - `Breakpoint { step, blocker: Some(_), .. }` → `"Blocked · <Step>"`
      - `Breakpoint { step, blocker: None, .. }` → `"<Step>"` (preserves existing `"After-explore"` contract)
      - `Run { running: true, at, .. }` → `"Running <at>"`
      - `Run { running: false, at, .. }` → `"Paused · <At>"` if held/paused, else `"Stopped · <At>"`
      - `At { step }` when `waiting_step()` is `Some(step)` → `"<Step>"`
      - `At { step }` when `step == END` → `"Ended"`
      - `At { step }` when `step != START` → `"Paused · <Step>"` if held/paused, else `"Waiting · <Step>"`
      - `At { step: START }` or no graph → none.
  - **Wave primary session** (`PrimaryScope::Named(work_id)` or `session.wave_id` with no Task): `<repo>/<wave>[ <purpose>][ · Available]` (omitting `<repo>/` if repo path is unavailable, omitting `<purpose>` when `session.title` equals `<wave>`). Leaves `Names.workspace = None`.
  - **Repository primary session** (`PrimaryScope::Repository(repo)`): `<repo>[ <purpose>][ · Available]` (omitting `<purpose>` when `session.title` equals `<repo>`). Leaves `Names.workspace = None`.
  - **Unbound chat session** (no `PrimaryScope`, no `task_id`, no `wave_id`): `<session.title>` unchanged (control characters stripped), preserving `taskless_name_is_preserved_without_terminal_controls`.
- **Rex transport & resolution** (verified against installed Rex `1.0.1`, API rev 31):
  - `HostNames::current()` checks Rex (`terminal_host::in_rex()` → `RexLocation::current()`), then Cmux, then Tmux (matching `terminal_host::host_placement()`). If `RexLocation::current()` errors (e.g., stale env or unreachable server), log at `debug` and fall through so a real inner Cmux/Tmux still works.
  - `ViewerTitle::new()` uses a cheap env check (`HostNames::env_present()`) so `RexLocation::current()` (which calls `rex whoami --json`) is never invoked twice per attach.
  - `HostNames::Rex` stores `{ bin_dir: Option<PathBuf>, server: String, block: String, window: Option<(String, String)> }`.
  - `HostRename::Workspace(_)` is `Ok(())` (never renames the enclosing Rex session).
  - `HostRename::Terminal(name)`:
    - Sanitizes control characters, trims whitespace, caps at 128 chars (Rex's `session.set_window_label` limit; longer fails with `bad_request`). If empty after trim, returns `Ok(())` (empty resets Rex to `Window <hex>`).
    - If `window = Some((session_id, window_id))` is cached, calls `rex --autostart=false --timeout 1s -S <server> api call session.set_window_label '{"session_id":...,"window_id":...,"label":...}'` in 1 IPC call.
    - On cache miss or `set_window_label` failure (e.g., window transferred via `session.transfer_window`), re-resolves `self.block` once:
      1. `target.resolve` with `{"kinds":["session"],"queries":[block]}` — finds the block's current `session_id` across all sessions without falling back to an active window; `status != "resolved"` means the block closed → return error and detach `self.host = None`.
      2. `session.list_blocks` with `{"session_id": session_id}` — locates `block_id == self.block`. If `placement != "placed"` or `window_id` is absent (detached block), skip renaming (`Ok(())`) without touching another window.
    - Any remaining failure logs `tracing::warn!` and sets `self.host = None` (Session continues unaffected).

### 2. Scope-aware launching (`rust/loopflow/src/lf/commands/open/`)

- **Canonical sources of truth**:
  - Active registered repositories: `repository_plans WHERE selected = 1 AND removed_at IS NULL`, deduplicated by canonical path / `RepositoryId`, sorted by folder name then path.
  - Open top-level Waves under a repo: `store.work_list(&repo_path, &WorkListQuery { named: true, depth: Some(1), .. })` (works for both legacy Waves and unified named Work).
  - Wave lookup for `<repo>/<wave>`: `store.work_at(&repo_path, wave_slug)` verifying `short_name.is_some()` and `ended_at.is_none()`. Supports nested waves (`<repo>/<parent>/<child>`) via `split_once('/')`.
  - Started unfinished Tasks/Runs under a Wave (or wave-less under a Repo): `store.open_workspace_tasks(&repo_id, wave_id)` routed with `ownership::task_execution_route`.
- **Scope expansion** (all three create 1 named container via existing `Native` abstraction—`Rex` session, `Cmux` group, or `Herdr` workspace—and populate its tabs):
  - `--scope all` → container `"all"`; tabs = one per active registered Repository on disk (`label = <repo>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> open --here`). Missing directories are reported in `report.unknown`. Zero active repos creates nothing and returns a descriptive receipt.
  - `--scope <repo>` → container `"<repo>"`; tabs =
    1. Repo primary conversation (`label = <repo>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> open --here`),
    2. Open top-level Waves (`label = <wave.identifier>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> --work <wave.id> open --here`),
    3. Locally started, unfinished wave-less Tasks (`!task.has_wave && task.started_here`, `label = workspace_name(id, title)`, `cwd = tool_cwd`, `argv = lf --cwd <cwd> --work <task.id> open --here`).
  - `--scope <repo>/<wave>` → container `"<repo>/<wave>"`; tabs =
    1. Wave primary conversation (`label = <wave.identifier>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> --work <wave.id> open --here`),
    2. Locally started, unfinished Tasks/Runs under `<wave>` (`task.started_here`, `label = workspace_name(id, title)`, `cwd = tool_cwd`, `argv = lf --cwd <cwd> --work <task.id> open --here`).
    - Remote-owned Tasks under `<wave>` are not opened as broken local tabs or SSH-fanned into a second Rex session on another Machine; they are reported in `report.unknown` with their owning Machine and exact `lf open --work <id> --tab` command.
- **CLI surface & conflict rules**:
  - `--scope <SCOPE>` on `OpenArgs` (`conflicts_with_all = ["here", "tab", "focus", "workspace", "available", "url", "session", "machine"]`), plus validation in `lf/mod.rs` rejecting `--work` / `--task` / `--wave` alongside `--scope`.
  - Works with `--host rex|cmux|herdr|auto`, `--server <endpoint>`, `--no-focus`, `--explain`, `--link`, `--json`. Rejects `--host terminal|tmux|desktop` with a clear error naming the unsupported host.

### 3. Sibling hosts & launch-mode matrix

| Surface / launch | Tab/window naming | `--scope` support |
|---|---|---|
| **Rex** (direct chat, work session, held relay) | `HostNames::Rex` calls `session.set_window_label` (leaves Rex session label intact); OSC 0 also emitted by `OutputTitle`. | Supported via `Native::Rex` (1 named Rex session, N window tabs). |
| **Cmux** (direct / held relay) | `HostNames::Cmux` renames workspace (Task only, hand-edit gated) + tab (`rename-tab`). Gains richer Wave/Repo/Run standing titles automatically. | Supported via `Native::Cmux` (1 workspace group, N workspaces). |
| **Tmux** (direct / held relay) | `HostNames::Tmux` renames window (`rename-window`), restores `automatic-rename` on drop. Gains richer Wave/Repo/Run standing titles automatically. | Rejected with clear error (tmux has no native workspace renderer). |
| **Herdr** (direct / held relay) | OSC 0 via `OutputTitle` (no `HostNames::Herdr` in this Task). | Supported via `Native::Herdr` (1 workspace, N tabs). |
| **Desktop / Plain terminal** | Desktop reads RPC projections directly; terminal receives OSC 0 via `OutputTitle` / `TerminalTitle::prepare`. | Rejected with clear error. |
| **Headless / batch (`lf -b`, Flow worker)** | `stderr` is not a TTY and no viewer is attached → `TerminalTitle::prepare` returns `None`; never renames the caller's Rex tab. | N/A (`--scope` is interactive presentation). |

## Boundaries & security

- **Latency & I/O**:
  - Steady-state Rex tab rename is 1 local Unix socket IPC (`--autostart=false --timeout 1s`), throttled to >= 500 ms and gated on `TitleRevisions` + `next_deadline` so idle terminals perform zero SQLite reads and zero Rex IPCs.
  - Re-resolution on tab transfer is capped at 1 retry (`target.resolve` + `session.list_blocks` + `session.set_window_label`); persistent failure detaches `self.host = None` without interrupting the session.
- **Scale**:
  - `--scope` expands exactly 1 level down (`all` → Repos, `repo` → Waves, `repo/wave` → started Tasks/Runs), preventing an `all × waves × tasks` process fork-bomb.
  - Labels are control-stripped and bounded to 128 chars (Rex API hard limit).
- **Security & privacy**:
  - `HostNames::Rex` reuses `terminal_host::RexLocation::current()` → `rex_endpoint()`, which requires `unix://` endpoint with `principal.transport == "unix"`—never sends titles or commands to remote TCP/Tailscale/SSH Rex servers.
  - `rex` binary is invoked with `Command::new` argv arrays (no shell interpolation) and `--autostart=false`.
  - No secrets, auth flows, credential forwarding, outbound telemetry, or release/install paths change; `lf security-review` is not required.

## What goes

- **Replaced/deleted**:
  - `WaveId`-only parameter on `SqliteStore::open_workspace_tasks` (replaced with `Option<&WorkId>` so unified named Work and legacy Waves use one query path).
  - `HostNames::current()` double invocation inside `ViewerTitle::new` (replaced with cheap `HostNames::env_present()`).
- **Explicit exclusions**:
  - No `HostNames::Herdr` implementation.
  - No persistent host-session tracking or tab reconciliation in SQLite.
  - No changes to `swift/` Desktop/Mobile UI or SQLite schema migrations.
  - No changes to `lf open --workspace` behavior or remote-Machine SSH `remote_open` fan-out.

## Passes

### Pass 1: `HostNames::Rex` and live Repository / Wave / Run tab naming
Files:
- `rust/loopflow-model/src/revisions.rs`: add `pub runs: i64` to `StoreRevisions`, populated from `domain("runs")`; update the 4 test struct literals.
- `rust/loopflow-execution/src/terminal_title.rs`:
  - Add `runs: i64` to `TitleRevisions`.
  - Extend `session_title()` and `standing()` for Repository, Wave, and Task/Run live states (`Running <step>`, `Blocked · <Step>`, `Paused · <Step>`, `Stopped · <Step>`, `Ended`, plus existing `Available` and breakpoint names) while preserving unbound chat titles.
  - Implement `HostNames::Rex` (`current()`, `env_present()`, `resolve_window()`, `rename(&mut self, ...)` with 128-char cap, empty-label guard, single transfer retry, detached-block skip, and clean failure detach).
- Tests: unit tests in `terminal_title.rs` covering Repo/Wave/Run/chat title formatting, Run state transitions waking `TitleReader` / `TerminalTitle`, and mock `rex` CLI scripts covering initial rename, Run step update, `session.transfer_window` re-resolve, detached block no-op, 128-char truncation, and error detach.

### Pass 2: Scope-aware `lf open --scope <all|repo|repo/wave>`
Files:
- `rust/loopflow-storage/src/sqlite/selections.rs`: generalize `open_workspace_tasks` to `wave: Option<&WorkId>` and add `has_wave: bool` to `WorkspaceTask`.
- `rust/loopflow-storage/src/sqlite/repositories.rs`: add `active_repository_paths(&self)` (`selected = 1 AND removed_at IS NULL`) for `--scope all`.
- `rust/loopflow/src/lf/mod.rs`: reject `--work` / `--task` / `--wave` combined with `open --scope`.
- `rust/loopflow/src/lf/commands/open.rs`: add `OpenScope` parser + `--scope` arg on `OpenArgs`, integrate with `opens_workspace()`, `explain()`, `--link`, and `run_workspace()`.
- `rust/loopflow/src/lf/commands/open/workspace.rs`: implement `open_scope()` building the 1-level-down tab plan for `All`, `Repository`, and `Wave` and launching one named container via `Native` (`Rex`, `Cmux`, `Herdr`), with per-tab `OpenReceipt`s and `report.unknown` reporting for missing repos or remote-owned Tasks.
- Tests: `lf/mod.rs` CLI conflict tests + `rust/loopflow/tests/work_open_tests.rs` integration tests with `rex_peer` covering `--scope all`, `--scope <repo>` (repo + Waves + wave-less started Task, excluding leaf Tasks inside Waves), `--scope <repo>/<wave>` (including nested `<repo>/<parent>/<child>`, remote Task reporting in `unknown`), missing/ambiguous targets, `--explain --json`, `--link --json`, `--no-focus`, and an opt-in `IsolatedRex` acceptance test covering both scope launch and live `HostNames::Rex` tab rename.

### Pass 3: Documentation & focused verification
Files:
- `docs/workspaces.md`: document `lf open --host rex --scope <all|repo|repo/wave>` and live Rex tab naming.
- Verification: run focused `cargo test` suites across `loopflow-model`, `loopflow-storage`, `loopflow-execution`, and `loopflow` (plus `IsolatedRex` check against installed Rex binary) and `cargo fmt --check`.
