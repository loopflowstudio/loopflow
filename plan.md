# Plan: Unify CLI session workspace resolution with `SessionStatus.workspace_id`

## Outcome & demo

`lf session ls`, `lf session show`, `lf session resume --prepare`, and Task session views (`lf task status`, `TaskDetail.current_session`) resolve a Session's Workspace through the exact same SQLite `session_workspace_sql` membership rule that populates `SessionStatus.workspace_id` (`machine.state`, `work.show`, `session.show`), instead of maintaining a second resolver built on `task_checkout_paths()` and `git::worktree_root`.

CLI cards, lists, and Task session summaries keep the two distinctions `SessionStatus.workspace_id` does not carry:
1. **Missing-on-disk directories** — `!observe::is_dir(cwd)` still sets `workspace.unavailable = Some("Checkout is missing on disk")` (with `worktree = cwd`) and appends ` · checkout missing` to a running Session's `status_line`, whether the Session belongs to a live `workspaces` row or is standalone/primary.
2. **Primary checkouts & unregistered worktrees without a `workspaces` row** — when `summary.workspace` is `None` and `cwd` exists on disk, CLI cards still report `SessionWorkspace { machine_id, worktree, task_id: None, unavailable: None }` using an `observe`-backed worktree root (sharing `address::worktree_root`'s `.git` rules and `.git/` exclusion, falling back to `cwd` for `repository`/`wave` primaries in non-Git directories, and `None` for non-persistent Sessions outside Git).

**Headless demo / acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::session::workspace:: < /dev/null
```
Proves end-to-end against a real `SqliteStore` that `ops::session::list`, `ops::session::listed`, `ops::session::surface`, and `ops::machine_state::machine_state` (`SessionStatus.workspace_id`) agree across: bound Workspace (exact + subdir + nested unregistered Git repo), nested registered Workspace (closest wins), unbound Workspace (`work_id IS NULL`), ended/moved Workspace, missing-on-disk checkout (bound + unbound + standalone), primary repository/wave checkout (outside `workspaces` and inside a live Workspace), `.git/` subdirectories, and that a broken `workspaces` table still fails closed on empty inventory.

## Completed passes

Passes 1 and 2 shipped locally in dbff8beff. The direct LEFT JOIN on session_workspace_sql uses one ancestor seek per candidate and one PK lookup without a second materialized page. The demo and focused CLI checks passed, including Task status. Run session_cli_tests via --test integration.

## Deferred findings

Carried forward from `concept-review` for `ship-review`:
- **`SessionWorkspace` wire model & SSH `machine_id` coupling (separate outcome, medium cost — protocol bump + Swift mirrors + fixtures):** `SessionWorkspace` currently packs Machine verification (`machine_id`, read only by `ssh.rs`), checkout path/availability (`worktree`, `unavailable`), and `task_id` (zero production Rust or Swift readers) into one `Option<SessionWorkspace>`, while omitting `workspace_id`. As a result, a standalone non-Git Session (`workspace: None`) fails `lf --machine <remote> session resume --prepare` with `"Session reply does not belong to the addressed Machine"`, and CLI JSON callers cannot join `SessionRecord` to `WorkspaceId`. Defer to a planned protocol bump or `SessionRecord` retirement into `contract::Session`.
- **Remaining `task_checkout_owner` / `checkout_owner_in` resolver (separate outcome, small cost):** `SqliteStore::task_checkout_owner` (`rust/loopflow-storage/src/sqlite/task_work.rs`) still resolves Task checkout ownership via `address::worktree_root` + exact root match (`workspaces_live_root`) + obsolete `ORDER BY c.work_id LIMIT 1` tie-breaking. Audit separately whether `starting_task_in` / `work_route.rs` / `turns::raw` intentionally isolate nested unregistered Git repos from enclosing Workspaces and remove the dead tie-breaker.
- **Pre-PR-#2426 symlink `cwd` Sessions (speculative note):** Sessions recorded before PR #2426 with an uncanonicalized symlink `cwd` get `summary.workspace = None` (matching `SessionStatus.workspace_id = None`) until restarted or relocated; on disk they still report their canonical `worktree` via `observed_worktree_root`. Managed `~/.lf/workspaces/` checkouts are unaffected.
