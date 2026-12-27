# Plan: `HostNames::Rex` live tab naming and scope-aware `lf open --host rex`

## Outcome & demo

1. **Live Rex tab naming (`HostNames::Rex`)**: Any interactive Loopflow session running inside a Rex terminal (direct launch or held-terminal relay) automatically names its Rex window (tab) after its live Repository, Wave, or Task/Run identity and updates the tab label as session title, availability, or Run state changes—without touching the enclosing Rex session label or renaming another window if the block detaches or moves between sessions.
2. **Scope-aware overview (`lf open --host rex --scope <all|repo|repo/wave>`, and `lf open [TARGET] --workspace`)**: Opening a portfolio, Repository, or Wave creates one named Rex session containing the right set of Repository, Wave, or Run/Task tabs instead of creating one session per leaf Task or dumping every leaf Task across a Repository into one flat session. There is one overview: `--scope` names it from any directory, `--workspace` names it from the selected checkout or TARGET, and both resolve to the same `OpenScope` and the same expansion.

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
| Run state words in tab titles | **collapsed** into `WorkExecutionStatus` (`Waiting`, `Working`, `Stopped`; `Idle` is silent) | `ops::machine_state::execution(store, work)` already decides the status the Work list, `lf machine state`, and Desktop show. A second mapping in `terminal_title.rs` (`Running`/`Blocked`/`Paused`/`Ended`, with its own pause lookup) would let a tab and its Work row disagree. |
| `SessionIdentity` (internal helper in `terminal_title.rs`) | **collapsed** into `session_title()` | Unifies existing `session_task()` + `store.primary_scope()` lookup so Repository, Wave, Task/Run, and unbound chat sessions share one title formatter without adding a new public type. |
| `OpenScope` (`All`, `Repository`, `Wave`) | **survives** as the one overview value | Both spellings produce it: `--scope <all|repo|repo/wave>` parses it from any directory; `--workspace` builds `Repository` or `Wave` from the resolved TARGET / checkout. One expansion (`all` → Repositories, `repo` → Waves + wave-less started Tasks, `repo/wave` → Wave + started Runs/Tasks). |
| `WorkspaceTask.has_wave` | **collapsed** into existing `WorkspaceTask` in `selections.rs` | Single SQL boolean (`nearest_area('t.id') IS NOT NULL`) so `--scope <repo>` can include wave-less started Tasks without duplicating the `open_workspace_tasks` query. |
| `open_workspace_tasks(..., wave: Option<&WaveId>)` | **collapsed** to `wave: Option<&WorkId>` | Unified Work tree Waves can carry `WorkId` (`task_` or bare UUID); `wave_work_subtree` already queries `tasks.id` directly, eliminating legacy `WaveId`-only limitation. |
| `lf open --workspace` | **collapsed** into `OpenScope` (flag kept as the checkout-relative spelling) | Its flat "every started leaf Task in the repository" expansion is the behavior this Task replaces; keeping it beside `--scope` would leave two overviews with different contents, container names, and Machine rules. `--host desktop` still opens the backlog URL for `Repository` and `Wave`. |
| `remote_open` / hidden `--local-workspace` / `Routed.peers` | **deleted** | The overview presents on the Machine it is typed on, like every other `lf open` (`docs/workspaces.md`: "`lf open` always presents on the Machine you type it on"). A Task owned by another Machine gets a local tab running the same `lf --work <id> open --here`, which attaches through this Machine's server. No second Rex session is created on a peer. |
| `HostNames::Rex` cached `(session, window)` | **deleted** (derived per rename) | Renames happen only when the title changes; resolving the block's window each time removes the cache, its invalidation on `session.transfer_window`, the retry path, and `&mut self`. |
| `rex api call` wrapper | **collapsed** into one helper in `terminal_host.rs` | `open/rex.rs::Rex::call` and `HostNames::Rex` share it (timeout is the only parameter) beside the existing `rex_command` / `rex_endpoint`. |
| `Rex` session label reuse / host-side reconciliation state | **deleted / excluded** | Not introduced. Consistent with `workspace.rs` ("LF records no host, container, tab, layout or creation state"): each `--scope` launch creates a fresh named container and never mutates hand-arranged sessions. |
| SQLite migrations | **none** | Zero schema changes required; all tables, views, and `store_revisions` triggers already exist. |

## Source of truth & affected surfaces

### 1. Live tab titles (`rust/loopflow-execution/src/terminal_title.rs`)

- **Canonical sources of truth**:
  - Session identity & title: `agent_sessions` (`store.session`), `store.primary_scope(&session.id)` (`PrimaryScope::Repository`, `PrimaryScope::Named`, `PrimaryScope::Task`), `store.task`, `store.work_by_id`, `store.get_wave`.
  - Availability: `session_projection::session_summary_with_deadline(store, conversation, now)` (returns `(summary, next_deadline)`).
  - Run state word: `ops::machine_state::execution(store, &work_id).status` (`WorkExecutionStatus`), the same value the Work list and Desktop read. Holds, person checkpoints, blocked landing, failed Runs, and CI incidents are already folded in there; the title adds no pause or blocker lookup of its own.
  - Step: `execution.primary_run`'s current step when a Run is present, else `task_work::task_graph(store, &task.id).waiting_step()` (today's source).
  - Wake trigger: `store.revisions()` via `TitleRevisions`, which must list every domain `execution()` reads (at least `planning`, `sessions`, `graphs`, `runs`; confirm workspaces / checkpoints / landing while implementing, with a test that each moves the title).
- **Title formatting rules** (shared by OSC 0 `OutputTitle`, `TerminalTitle::prepare`, `HostNames::Cmux`, `HostNames::Tmux`, `HostNames::Rex`):
  - **Task / Run session** (`session.task_id` on a non-Wave Task): `<task.identifier> <purpose>[ · <standing>]`, where `<standing>` joins present parts with `" · "`:
    - `"Available"` when `summary.available` is true.
    - The status word from `WorkExecutionStatus`, then the step when one is known:
      - `Working` → `"Working · <Step>"`
      - `Waiting` → `"Waiting · <Step>"`
      - `Stopped` → `"Stopped · <Step>"` (held, failed, interrupted, and CI-failed all read `Stopped`, as they do in the Work list)
      - `Idle` → no word; a breakpoint name alone still shows as `"<Step>"`, which keeps today's `"Available · After-explore"` title.
      - No step known → the word alone; nothing known → none.
  - **Wave primary session** (`PrimaryScope::Named(work_id)` or `session.wave_id` with no Task): `<repo>/<wave>[ <purpose>][ · Available]` (omitting `<repo>/` if repo path is unavailable, omitting `<purpose>` when `session.title` equals `<wave>`). Leaves `Names.workspace = None`.
  - **Repository primary session** (`PrimaryScope::Repository(repo)`): `<repo>[ <purpose>][ · Available]` (omitting `<purpose>` when `session.title` equals `<repo>`). Leaves `Names.workspace = None`.
  - **Unbound chat session** (no `PrimaryScope`, no `task_id`, no `wave_id`): `<session.title>` unchanged (control characters stripped), preserving `taskless_name_is_preserved_without_terminal_controls`.
- **Rex transport & resolution** (verified against installed Rex `1.0.1`, API rev 31):
  - `HostNames::current()` checks Rex (`terminal_host::in_rex()` → `RexLocation::current()`), then Cmux, then Tmux (matching `terminal_host::host_placement()`). If `RexLocation::current()` errors (e.g., stale env or unreachable server), log at `debug` and fall through so a real inner Cmux/Tmux still works.
  - `ViewerTitle::new()` uses a cheap env check (`HostNames::env_present()`) so `RexLocation::current()` (which calls `rex whoami --json`) is never invoked twice per attach.
  - `HostNames::Rex` stores `{ bin_dir: Option<PathBuf>, server: String, block: String }`. `REX_SESSION` is not kept: the block can move between sessions.
  - `HostRename::Workspace(_)` is `Ok(())` (never renames the enclosing Rex session).
  - `HostRename::Terminal(name)`:
    - Sanitizes control characters, trims whitespace, caps at 128 chars (Rex's `session.set_window_label` limit; longer fails with `bad_request`). If empty after trim, returns `Ok(())` (empty resets Rex to `Window <hex>`).
    - Every rename resolves the block's current window, then labels it (3 local IPCs, only when the title text changes):
      1. `target.resolve` with `{"kinds":["session"],"queries":[block]}` — finds the block's current `session_id` across all sessions without falling back to an active window; `status != "resolved"` means the block closed → return error and detach `self.host = None`.
      2. `session.list_blocks` with `{"session_id": session_id}` — locates `block_id == self.block`. If `placement != "placed"` or `window_id` is absent (detached block), skip renaming (`Ok(())`) without touching another window.
      3. `rex --autostart=false --timeout 1s -S <server> api call session.set_window_label '{"session_id":...,"window_id":...,"label":...}'`.
    - Any remaining failure logs `tracing::warn!` and sets `self.host = None` (Session continues unaffected).

### 2. Scope-aware launching (`rust/loopflow/src/lf/commands/open/`)

- **Canonical sources of truth**:
  - Active registered repositories: `repository_plans WHERE selected = 1 AND removed_at IS NULL`, deduplicated by canonical path / `RepositoryId`, sorted by folder name then path.
  - Open top-level Waves under a repo: `store.work_list(&repo_path, &WorkListQuery { named: true, depth: Some(1), .. })` (works for both legacy Waves and unified named Work).
  - Wave lookup for `<repo>/<wave>`: `store.work_at(&repo_path, wave_slug)` verifying `short_name.is_some()` and `ended_at.is_none()`. Supports nested waves (`<repo>/<parent>/<child>`) via `split_once('/')`.
  - Started unfinished Tasks/Runs under a Wave (or wave-less under a Repo): `store.open_workspace_tasks(&repo_id, wave_id)` routed with `ownership::task_execution_route`.
- **One expansion** for `--scope` and `--workspace` (`workspace::run` takes an `OpenScope`; the flat `launch()` over every started Task in a repository goes away). All three create 1 named container via existing `Native` abstraction—`Rex` session, `Cmux` group, or `Herdr` workspace—and populate its tabs:
  - `--scope all` → container `"all"`; tabs = one per active registered Repository on disk (`label = <repo>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> open --here`). Missing directories are reported in `report.unknown`. Zero active repos creates nothing and returns a descriptive receipt.
  - `--scope <repo>` → container `"<repo>"`; tabs =
    1. Repo primary conversation (`label = <repo>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> open --here`),
    2. Open top-level Waves (`label = <wave.identifier>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> --work <wave.id> open --here`),
    3. Locally started, unfinished wave-less Tasks (`!task.has_wave && task.started_here`, `label = workspace_name(id, title)`, `cwd = tool_cwd`, `argv = lf --cwd <cwd> --work <task.id> open --here`).
  - `--scope <repo>/<wave>` → container `"<repo>/<wave>"`; tabs =
    1. Wave primary conversation (`label = <wave.identifier>`, `cwd = <repo_path>`, `argv = lf --cwd <repo_path> --work <wave.id> open --here`),
    2. Locally started, unfinished Tasks/Runs under `<wave>` (`task.started_here`, `label = workspace_name(id, title)`, `cwd = tool_cwd`, `argv = lf --cwd <cwd> --work <task.id> open --here`).
  - **Machine rule (all scopes)**: tabs open here. A Task whose `task_execution_route` names another Machine gets a local tab with the same `lf --cwd <repo_path> --work <task.id> open --here` argv, which attaches through this Machine's server exactly as `lf open LOO-12 --tab` does today. Only a route that cannot be read goes to `report.unknown`. Which remote-owned Tasks count as started is the Work list's own rule (`TaskSection::Working` covers "a Task owned on another Machine"); confirm with a test before relying on it, and if the local store cannot tell, fall back to listing those Tasks in `report.unknown` with their `lf open --work <id> --tab` command.
  - `--workspace` resolves its TARGET as today (`overview()`), then becomes `OpenScope::Repository` or `OpenScope::Wave`. `--scope <repo>` matches an active registered Repository by folder name; two with one folder name fail and print each `lf --cwd <path> open --workspace` command.
- **CLI surface & conflict rules**:
  - `--scope <SCOPE>` on `OpenArgs` (`conflicts_with_all = ["here", "tab", "focus", "workspace", "available", "url", "session", "machine"]`), plus validation in `lf/mod.rs` rejecting `--work` / `--task` / `--wave` alongside `--scope`.
  - Works with `--host rex|cmux|herdr|auto`, `--server <endpoint>`, `--no-focus`, `--explain`, `--link`, `--json`. `--host desktop` opens the existing backlog URL for `Repository` and `Wave` (either spelling) and rejects `all`. Rejects `--host terminal|tmux` with a clear error naming the unsupported host.

### 3. Sibling hosts & launch-mode matrix

| Surface / launch | Tab/window naming | `--scope` support |
|---|---|---|
| **Rex** (direct chat, work session, held relay) | `HostNames::Rex` calls `session.set_window_label` (leaves Rex session label intact); OSC 0 also emitted by `OutputTitle`. | Supported via `Native::Rex` (1 named Rex session, N window tabs); `--workspace` is the same overview. |
| **Cmux** (direct / held relay) | `HostNames::Cmux` renames workspace (Task only, hand-edit gated) + tab (`rename-tab`). Gains richer Wave/Repo/Run standing titles automatically. | Supported via `Native::Cmux` (1 workspace group, N workspaces). |
| **Tmux** (direct / held relay) | `HostNames::Tmux` renames window (`rename-window`), restores `automatic-rename` on drop. Gains richer Wave/Repo/Run standing titles automatically. | Rejected with clear error (tmux has no native workspace renderer). |
| **Herdr** (direct / held relay) | OSC 0 via `OutputTitle` (no `HostNames::Herdr` in this Task). | Supported via `Native::Herdr` (1 workspace, N tabs). |
| **Desktop / Plain terminal** | Desktop reads RPC projections directly; terminal receives OSC 0 via `OutputTitle` / `TerminalTitle::prepare`. | Desktop opens its backlog for a Repository or Wave and rejects `all`; a plain terminal is rejected with a clear error. |
| **Headless / batch (`lf -b`, Flow worker)** | `stderr` is not a TTY and no viewer is attached → `TerminalTitle::prepare` returns `None`; never renames the caller's Rex tab. | N/A (`--scope` is interactive presentation). |

## Boundaries & security

- **Latency & I/O**:
  - A Rex tab rename is 3 local Unix socket IPCs (`--autostart=false --timeout 1s` each), sent only when the title text changes, throttled to >= 500 ms and gated on `TitleRevisions` + `next_deadline` so idle terminals perform zero SQLite reads and zero Rex IPCs.
  - Any failed step detaches `self.host = None` without interrupting the session; nothing is retried.
- **Scale**:
  - `--scope` expands exactly 1 level down (`all` → Repos, `repo` → Waves, `repo/wave` → started Tasks/Runs), preventing an `all × waves × tasks` process fork-bomb.
  - Labels are control-stripped and bounded to 128 chars (Rex API hard limit).
- **Security & privacy**:
  - `HostNames::Rex` reuses `terminal_host::RexLocation::current()` → `rex_endpoint()`, which requires `unix://` endpoint with `principal.transport == "unix"`—never sends titles or commands to remote TCP/Tailscale/SSH Rex servers.
  - `rex` binary is invoked with `Command::new` argv arrays (no shell interpolation) and `--autostart=false`.
  - No secrets, auth flows, credential forwarding, outbound telemetry, or release/install paths change; `lf security-review` is not required.

## What goes

- **Replaced/deleted**:
  - The flat `--workspace` expansion (`workspace::launch` over every started Task in a repository) and its container naming (`container_name`), replaced by the `OpenScope` expansion.
  - `remote_open`, the hidden `--local-workspace` flag, `Routed.peers`, and the transport tests that pin the SSH fan-out. Add a `release/unreleased/` note: a peer still on the previous release that fans out to an upgraded Machine gets a failed receipt naming that Machine.
  - `WaveId`-only parameter on `SqliteStore::open_workspace_tasks` (replaced with `Option<&WorkId>` so unified named Work and legacy Waves use one query path).
  - `HostNames::current()` double invocation inside `ViewerTitle::new` (replaced with cheap `HostNames::env_present()`).
- **Explicit exclusions**:
  - No `HostNames::Herdr` implementation.
  - No persistent host-session tracking or tab reconciliation in SQLite.
  - No changes to `swift/` Desktop/Mobile UI or SQLite schema migrations.
  - No new state vocabulary for titles and no `(session, window)` cache in `HostNames::Rex`.

## Passes

### Pass 1: `HostNames::Rex` and live Repository / Wave / Run tab naming
Files:
- `rust/loopflow-model/src/revisions.rs`: add `pub runs: i64` to `StoreRevisions`, populated from `domain("runs")`; update the 4 test struct literals.
- `rust/loopflow-execution/src/terminal_title.rs`:
  - Add `runs: i64` to `TitleRevisions`.
  - Extend `session_title()` and `standing()` for Repository, Wave, and Task/Run titles, taking the state word from `machine_state::execution(..).status` (`Working`, `Waiting`, `Stopped`; `Idle` silent) plus existing `Available` and breakpoint names, while preserving unbound chat titles.
  - Implement `HostNames::Rex` (`current()`, `env_present()`, `rename(&self, ...)` resolving the block's window on each rename, with 128-char cap, empty-label guard, detached-block skip, and clean failure detach).
- `rust/loopflow-execution/src/terminal_host.rs`: one `rex api call` helper used by `HostNames::Rex` and `open/rex.rs::Rex::call`.
- Tests: unit tests in `terminal_title.rs` covering Repo/Wave/Run/chat title formatting, a table test that the title's word equals `execution().status` for held, person-checkpoint, running, failed, interrupted, and idle Work, Run state transitions waking `TitleReader` / `TerminalTitle`, and mock `rex` CLI scripts covering initial rename, Run step update, a window moved by `session.transfer_window`, detached block no-op, 128-char truncation, and error detach.

### Pass 2: One scope-aware overview behind `--scope` and `--workspace`
Files:
- `rust/loopflow-storage/src/sqlite/selections.rs`: generalize `open_workspace_tasks` to `wave: Option<&WorkId>` and add `has_wave: bool` to `WorkspaceTask`.
- `rust/loopflow-storage/src/sqlite/repositories.rs`: add `active_repository_paths(&self)` (`selected = 1 AND removed_at IS NULL`) for `--scope all`.
- `rust/loopflow/src/lf/mod.rs`: reject `--work` / `--task` / `--wave` combined with `open --scope`.
- `rust/loopflow/src/lf/commands/open.rs`: add `OpenScope` parser + `--scope` arg on `OpenArgs`; `--workspace` resolves its TARGET into the same `OpenScope`; integrate with `opens_workspace()`, `explain()`, `--link`, and `run_workspace()`; drop `--local-workspace`.
- `rust/loopflow/src/lf/commands/open/workspace.rs`: `run` takes an `OpenScope` and builds the 1-level-down tab plan for `All`, `Repository`, and `Wave`, launching one named container via `Native` (`Rex`, `Cmux`, `Herdr`), with per-tab `OpenReceipt`s, local tabs for Tasks owned by another Machine, and `report.unknown` for missing repos or unreadable routes. Delete `launch`, `container_name`, `remote_open`, and `Routed.peers`.
- Tests: `lf/mod.rs` CLI conflict tests + `rust/loopflow/tests/work_open_tests.rs` integration tests with `rex_peer` covering `--scope all`, `--scope <repo>` (repo + Waves + wave-less started Task, excluding leaf Tasks inside Waves), `--scope <repo>/<wave>` (including nested `<repo>/<parent>/<child>`, a Task owned by another Machine opening as a local tab), `lf open --workspace` and `lf open <wave> --workspace` producing the same receipts as their `--scope` spelling, the existing `--workspace` tests updated to the new contents with the SSH fan-out tests removed, missing/ambiguous targets, `--explain --json`, `--link --json`, `--no-focus`, and an opt-in `IsolatedRex` acceptance test covering both scope launch and live `HostNames::Rex` tab rename.

### Pass 3: Documentation & focused verification
Files:
- Docs updated up front (`write-docs`):
  - `docs/workspaces.md`: rewrote "Open a workspace overview" around the one overview (`--scope <all|repo|repo/wave>` and `--workspace`) and added "Live tab titles" covering Rex, cmux, tmux, and OSC live titles.
  - `docs/surfaces.md`: added `--scope` example and updated live title propagation to include Rex window labels.
  - `docs/sessions.md`: updated native host tab title list to include Rex and live Run/availability updates.
  - `docs/lf-reference.md`: added `lf open --host rex --scope ...` example.
- `release/unreleased/`: note the changed `--workspace` contents and the removed peer fan-out.
- Verification: run focused `cargo test` suites across `loopflow-model`, `loopflow-storage`, `loopflow-execution`, and `loopflow` (plus `IsolatedRex` check against installed Rex binary) and `cargo fmt --check`.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Two spellings of one overview.** `--workspace` overloads the Workspace noun (a checkout on one Machine) and `--scope` now covers it. Retiring `--workspace` is a separate outcome: docs, Desktop's caller, error text, and one release of deprecation. Alternative passed over here: no `--scope` flag at all, with repository folder names accepted as `lf open` TARGETs.
- **Three addresses for a Wave.** `loopflow://loopflow/wave/platform%2Fsync`, `lf open platform/sync --workspace`, and `--scope loopflow/platform/sync`. The first segment of a `--scope` value is always a Repository; a TARGET never is. Worth one sentence in docs; a shared parser is a separate outcome.
- **A tab's first name and live name differ.** Scope tabs are created as `<title> · <id>` (`workspace_name`) or `<wave.identifier>`, and the Session relabels them to `<id> <purpose> · <state>` or `<repo>/<wave>` within a sweep. Creating each tab with the title its Session will publish would remove the flicker (note).
- **`<repo>/` repeats on every Wave tab** inside a session already labeled `<repo>`. Dropping the prefix from Wave tab titles is a one-line format change if tabs feel crowded (note).
- **A tab attached to a Task on another Machine** is named by the remote Session's OSC 0 only; `HostNames::Rex` reads the local store. Check during the live Rex pass whether Rex shows OSC titles on a labeled window (note).
- **Two lf Sessions split inside one Rex window** rename the same tab in turn, as two panes in one tmux window already do (note).
- **`Stopped` covers held, failed, interrupted, and CI-failed.** If tabs need to tell a failure from a hold, the place to add it is `WorkExecution.failed`, for every surface at once (separate outcome).
