# Plan: Unify CLI session workspace resolution with `SessionStatus.workspace_id`

## Outcome & demo

`lf session ls`, `lf session show`, and `lf session resume --prepare` resolve a Session's Workspace through the exact same SQLite `session_workspace_sql` membership rule that populates `SessionStatus.workspace_id` (`machine.state`, `work.show`, `session.show`), instead of maintaining a second resolver built on `task_checkout_paths()` and `git::worktree_root`.

CLI cards and lists keep the two distinctions `SessionStatus.workspace_id` does not carry:
1. **Missing-on-disk directories** — `!observe::is_dir(cwd)` still sets `workspace.unavailable = Some("Checkout is missing on disk")` (with `worktree = cwd`) and appends ` · checkout missing` to a running Session's `status_line`, whether the Session belongs to a live `workspaces` row or is standalone/primary.
2. **Primary checkouts & unregistered worktrees without a `workspaces` row** — when `summary.workspace` is `None` and `cwd` exists on disk, CLI cards still report `SessionWorkspace { machine_id, worktree, task_id: None, unavailable: None }` using an observed worktree root (falling back to `cwd` for `repository`/`wave` primaries in non-Git directories, and `None` for non-persistent Sessions outside Git).

**Headless demo / acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::session::workspace:: < /dev/null
```
Proves end-to-end against a real `SqliteStore` that `ops::session::list`, `ops::session::card`, `ops::session::surface`, and `ops::machine_state::machine_state` (`SessionStatus.workspace_id`) agree across: bound Workspace (exact + subdir + nested unregistered Git repo), nested registered Workspace (closest wins), unbound Workspace (`work_id IS NULL`), ended/moved Workspace, missing-on-disk checkout (bound + unbound + standalone), and primary repository checkout without a `workspaces` row; and that a broken `workspaces` table still fails closed on empty inventory.

## Noun inventory

| Noun | Disposition | Role / target |
|---|---|---|
| `SessionWorkspace` (`ops/session/workspace.rs`) | **survives** | Wire DTO (`machine_id`, `worktree`, `task_id`, `unavailable`) kept unchanged for `lf session show`, `lf session ls`, `ssh.rs` Machine-ownership checks, and existing `server_schema.json` (protocol revision stays 60). |
| `SessionSummary.workspace_id` (`loopflow-storage/src/session.rs`) | **collapsed** | Replaced by `SessionSummary.workspace: Option<SessionSummaryWorkspace>` carrying `id`, `path`, and `work_id` from the same atomic `summary_query` snapshot (`session_workspace_sql`). `session_get` reads `summary.workspace.as_ref().map(|ws| ws.id.clone())`. |
| `SessionSummaryWorkspace` (`loopflow-storage/src/session.rs`) | **survives** (reshaped from `workspace_id`) | Single internal projection of the `workspaces` row selected by `session_workspace_sql`, avoiding a second DB query or TOCTOU gap between `session_summaries` and `workspaces`. |
| `WorkspaceResolver` (`ops/session/workspace.rs`) | **deleted** | Duplicate resolver built on `task_checkout_paths()`, `path.canonicalize()`, `git::worktree_root`, and duplicate-root tie-breaking (obsolete since `workspaces_live_path` is a unique index). |
| `Store::task_checkout_paths` (`loopflow-execution/src/store/children.rs`) | **deleted** | Async wrapper whose only caller was `ops/session/workspace.rs`. |
| `"Task checkout is unavailable"` branch (`ops/session/workspace.rs`) | **deleted** | Old fallback when `git::worktree_root` failed on an existing directory; replaced by authoritative `workspaces` row membership + `!observe::is_dir(cwd)` missing-on-disk check. |
| `ops::session::workspace::associate` | **survives** | Reshaped from `async fn(&SharedStore, &mut [SessionRecord])` to synchronous projection over `(&MachineId, sessions_with_summary_workspace)` using `observe` for filesystem checks. |
| `ops::session::card` | **survives** | Simplified from `async fn` to synchronous `pub fn` (removes `runtime::block_on` in `screens::session_card`). |
| `SessionRecord::list_status` | **survives** | Unchanged predicate for showing `status_line` in `lf session ls` when a live Session's checkout is missing. |
| `SqliteStore::task_checkout_paths` (`loopflow-storage/src/sqlite/children.rs`) | **survives** | Still used by `rental/recovery.rs`; out of scope here. |

No SQLite migration or protocol revision bump is needed.

## Source of truth & affected surfaces

- **Canonical membership rule:** `session_workspace_sql` in `rust/loopflow-storage/src/sqlite/sessions.rs` — walks directory ancestors of normalized `agent_sessions.cwd` against `workspaces` (`ended_at IS NULL`) using `workspaces_live_path`; closest enclosing live Workspace wins.
  - `machine_sessions()` already uses `session_workspace_sql("s")` for `SessionStatus.workspace_id`.
  - `summary_query()` already runs `session_workspace_sql("a")` and will `LEFT JOIN workspaces ws ON ws.id = a.workspace_id` (PK lookup `sqlite_autoindex_workspaces_1`) to select `ws.id, ws.path, ws.work_id` atomically into `SessionSummary.workspace`.
  - Probe verified via SQLite `EXPLAIN QUERY PLAN`: zero growing table scans; uses `workspaces_live_path (path=?)` for the ancestor walk and `sqlite_autoindex_workspaces_1 (id=?)` for the `LEFT JOIN`.

- **Projection matrix in `ops/session/workspace.rs`:**
  Given `home: &MachineId`, `session: &mut SessionRecord`, `matched: Option<&SessionSummaryWorkspace>`, `cwd = Path::new(&session.cwd)`, `missing = !observe::is_dir(cwd)`, `persistent = matches!(session.primary_scope.as_deref(), Some("repository" | "wave"))`:
  - **`Some(ws)` (in a live Workspace):**
    - `worktree`: `cwd.to_path_buf()` if `missing`, else `ws.path.clone()`.
    - `task_id`: `None` if `persistent`, else `ws.work_id.clone()`.
    - `unavailable`: `missing.then(|| "Checkout is missing on disk".into())`.
  - **`None` and `missing` (directory vanished, no live Workspace):**
    - `Some(SessionWorkspace { machine_id: home.clone(), worktree: cwd.to_path_buf(), task_id: None, unavailable: Some("Checkout is missing on disk".into()) })`.
  - **`None` and `!missing` (primary checkout, unregistered worktree, or non-Git directory on disk):**
    - Resolve cached `observed_worktree_root(cwd)` via `observe::try_canonicalize` + `observe::try_file_type` / `observe::is_file` / `observe::file_bytes(&marker, 7)` (matching `address::worktree_root`'s `.git/HEAD` or `gitdir:` rule, but recording `observe::Cache` dependencies for served `session.ls`).
    - If `Some(root)`: `Some(SessionWorkspace { machine_id: home.clone(), worktree: root, task_id: None, unavailable: None })`.
    - Else if `persistent`: `Some(SessionWorkspace { machine_id: home.clone(), worktree: cwd.to_path_buf(), task_id: None, unavailable: None })`.
    - Else: `None`.
  - **Missing-checkout status suffix (all cases):** if `missing && super::is_running(session.state)`, append `" · checkout missing"` to `status_line` (initializing non-interactive Sessions' `None` to `"running"` first).

- **Consumers & call sites:**
  - `ops::session::list` (`lf session ls`, server `session.ls`, `lf open --available`): passes `(record, summary.workspace)` with `home = store.sqlite.saved_local_machine()?.id`.
  - `ops::session::card` (`lf session show` via `screens::session_card`): resolves workspace from `summary.workspace` for non-raw Sessions (raw Sessions from `turns::raw` stay `workspace: None`).
  - `ops::session::surface` (`lf session resume --prepare`, `lf session rename`, `lf session bind`, SSH remote prepare): resolves workspace from `metadata.workspace`.
  - `ops::session::session_get` (server `session.show`): maps `summary.workspace.as_ref().map(|ws| ws.id.clone())` to `SessionStatus.workspace_id`.
  - `lf/commands/ssh.rs` (`viewed_remotely`, `prepared_remotely`): checks `record.workspace.as_ref().is_some_and(|ws| ws.machine_id == target.id)` — preserved for both Workspace checkouts and primary checkouts without a `workspaces` row.
  - Desktop & Mobile (`swift/`): unaffected; they read `SessionStatus.workspace_id` and never read `SessionRecord.workspace`, and the wire shape of `SessionWorkspace` is unchanged.

- **Cross-cutting coverage (chat vs work, harnesses, hosts):**
  - **Chat / interactive vs work / headless launches:** both normalize `cwd` through `normalized_cwd` at admission/relocation/reopen and go through `summary_query`. Repository/wave primaries (no `workspaces` row) keep `task_id: None` and resolve via `observed_worktree_root`; Task primaries and headless Run step Sessions inside a Workspace resolve directly from `ws` with zero `.git` filesystem walks; headless running Sessions whose directory vanishes still receive `status_line = Some("running · checkout missing")`.
  - **Sibling harnesses (Claude, Codex, Antigravity, Pi, OpenCode):** membership depends only on stored `agent_sessions.cwd` + `workspaces`, never on harness-specific paths or processes. Unmanaged raw conversations (`turns::raw`) stay `workspace: None`.
  - **Local vs SSH remote hosts:** `saved_local_machine()?.id` populates `machine_id` on whichever Machine runs `surface`/`list`/`card`, keeping remote SSH Machine verification intact.

- **Absent / error states:**
  - Broken or unreadable `workspaces` table fails at SQLite `prepare()` inside `summary_query` even when `agent_sessions` is empty (fail-closed; never silently yields an empty workspace inventory).
  - Pre-PR-#2426 Sessions with uncanonicalized symlink `cwd` get `summary.workspace = None` (matching `SessionStatus.workspace_id = None`); on disk they still display their canonical `worktree` via `observed_worktree_root` with `task_id: None`.
  - Missing local machine row propagates `StoreError::NotFound`.

## Boundaries & security

- **Latency / scale:** Registered Workspace Sessions perform zero `.git` ancestor walks (only one `observe::is_dir(cwd)` check). `summary_query` adds one primary-key `LEFT JOIN workspaces` per page row. Unregistered/primary Sessions share a per-call `HashMap<PathBuf, Option<PathBuf>>` cache for `observed_worktree_root`.
- **Served-read purity:** Moving the fallback worktree-root lookup onto `crate::observe` (`try_canonicalize`, `try_file_type`, `is_file`, `file_bytes`) removes the last direct `std::fs` bypass from `ops/session/workspace.rs` so `session.ls` records filesystem dependencies cleanly under `observe::Cache`.
- **Security:** No changes to auth, secrets, outbound data, sandbox, or untrusted input handling; `lf security-review` is not needed.

## What goes

**Deleted in the same change:**
- `WorkspaceResolver` struct and impl (`new`, `root`, `resolve`, `missing`) in `rust/loopflow-execution/src/ops/session/workspace.rs`.
- `"Task checkout is unavailable"` branch in `rust/loopflow-execution/src/ops/session/workspace.rs`.
- `Store::task_checkout_paths` in `rust/loopflow-execution/src/store/children.rs`.
- Obsolete `WorkspaceResolver` unit assertions (duplicate-owner tie-breaking on a shared root, nested unregistered Git repo returning `task_id: None`, unbound missing subdir returning `task_id: None`), replaced by tests for the unified contract.

**Exclusions & choices passed over:**
- **Adding `workspace_id: Option<WorkspaceId>` to `SessionWorkspace`** (passed over): no CLI or Swift caller reads it, and altering `SessionWorkspace` would force a breaking protocol revision bump (60 -> 61), Swift mirror updates, `server_schema.json` + 8 DTO fixture edits, and a `release/unreleased/` upgrade note. Recorded in `.lf/scratch/questions.md` as a reversible choice.
- **`turns::raw` (`task_checkout_owner`)** and **`rental/recovery.rs` (`SqliteStore::task_checkout_paths`)**: outside `ops/session/workspace.rs` and not part of `SessionWorkspace` resolution; left untouched.
- **`ops::session::listed`**: left without workspace association (matching existing `TaskDetail.current_session` / `SessionFacts` behavior) while `card`, `list`, and `surface` associate workspaces.

## Passes

### Pass 1: Atomic `SessionSummary.workspace` + unified `ops/session/workspace.rs`
1. In `rust/loopflow-storage/src/session.rs`, add `SessionSummaryWorkspace { id, path, work_id }` and replace `SessionSummary.workspace_id` with `workspace: Option<SessionSummaryWorkspace>`.
2. In `rust/loopflow-storage/src/sqlite/sessions.rs`, update `summary_query` to `LEFT JOIN workspaces ws ON ws.id = a.workspace_id` (using `session_workspace_sql("a")`) and hydrate `SessionSummary.workspace` in `read_summary`. Add storage tests verifying `projected_session_summary` / `projected_session_summaries` match `machine_sessions().workspace`.
3. In `rust/loopflow-execution/src/ops/session/workspace.rs`, delete `WorkspaceResolver` and rewrite `associate` to project `SessionWorkspace` from `(&MachineId, &mut SessionRecord, Option<&SessionSummaryWorkspace>)` with `observe`-backed `observed_worktree_root` fallback for existing non-Workspace directories.
4. Wire `ops::session::{list, card, surface, session_get}`, remove `Store::task_checkout_paths` in `store/children.rs`, and update `screens::session_card` to call synchronous `card`.
5. Update `ops/session/tests.rs` (`summary_fixture`, `missing_checkout_warns_live_sessions_and_preserves_stopped_status`) and write comprehensive `workspace.rs` tests proving parity with `SessionStatus.workspace_id`, missing-on-disk behavior, primary checkouts without `workspaces` rows, and fail-closed error propagation.
6. Verify with focused tests:
   - `cargo test -p loopflow-storage --lib sqlite::sessions::`
   - `cargo test -p loopflow-storage --lib query_plans::`
   - `cargo test -p loopflow-execution --lib ops::session::`

### Pass 2: Query plan guard + CLI / lifecycle integration verification
1. Add/verify a `query_plans.rs` test asserting `projected_session_summaries` uses `workspaces_live_path` + `workspaces` primary key seek with zero growing scans.
2. Run affected integration & lifecycle tests:
   - `cargo test -p loopflow-execution --lib store::task_work_lifecycle_tests::`
   - `cargo test -p loopflow --test session_cli_tests live_session_reports_missing_checkout`
   - `cargo test -p loopflow --test session_cli_tests missing_checkout_leaves_closed_session_list_unchanged`
   - `cargo test -p loopflow --test session_lifecycle_tests` (focused on prepare/work_first)
   - `uv run python scripts/check_architecture.py && uv run python scripts/check_repo_rules.py`
3. Verify `lf session show` and `lf session ls` behavior matches the demo check and `git diff` is minimal and clean.
