# Plan: Prevent vanished-checkout resurrection and handle non-git retained directories

Root-cause investigation is recorded in `.lf/scratch/5whys-retained-lost-git.md`.

## Outcome & demo

1. **No Loopflow code path can recreate a vanished checkout directory.** Writing prompt logs, rendering steers for hooks/wakes, preparing Antigravity launch folders, or ensuring `.lf/scratch` never calls `create_dir_all` into a missing checkout root; live Sessions whose checkout vanished still receive steers via `LF_HOME/context-deliveries/`.
2. **Task retirement handles non-git and partially torn-down directories cleanly.** When an ended Task's recorded `checkout` exists on disk without valid `.git` metadata (plain directory recreated externally, or leftover directory with a dangling `.git` after a failed `git worktree remove`), retirement does not fail in `lock_task_pr_mutation` with `fatal: not a git repository`, does not loop with incrementing `Other` failures, does not auto-delete unknown files, and does not suggest a broken `git -C <path> worktree remove .` command. Instead it closes shells/checks running work and records `RetirementCause::UnsettledDelivery` (`needs_person: true`, `failures: 0`, `retry_at: None`) telling the person to inspect and delete the directory if safe; once removed, the next sweep retires the row.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib \
  ops::task::retirement::tests:: \
  prompt::tests::write_prompt_log \
  steer:: \
  git::scratch::tests:: < /dev/null
```
Specifically proving:
- `steer::claim` / `claim_chat_wake` / `claim_launch` on a deleted checkout path writes the steer file under `home/context-deliveries/*.json` and leaves the deleted checkout path absent.
- `write_prompt_log`, `antigravity::launch_folder`, and `git::scratch::ensure` return `NotFound` without creating a missing checkout directory.
- `retirement::sweep` on (a) a plain non-git directory (completed merged, completed PR-less, and abandoned) and (b) a partially torn-down worktree with a dangling `.git` left by a failed `git worktree remove --force` records `RetirementCause::UnsettledDelivery` with `failures == 0`, `needs_person == true`, and no `git -C … worktree remove .` advice, then retires cleanly once the directory is deleted.

## Noun inventory

No new schema tables, columns, wire types, `RetirementCause` variants, CLI flags, or protocol versions.

| Noun | Disposition | Reason / existing owner |
|---|---|---|
| `prompt::write_prompt_log` | survives | Canonical `.lf/prompts` writer; gains `repo_root.is_dir()` precondition via shared `prompt::prompts_dir`. |
| `prompt::prompts_dir` | survives (internal helper) | Collapses duplicated `.lf/prompts` + `git::exclude` setup shared by `write_prompt_log` and `harness::antigravity::launch_folder`. |
| `LF_HOME/context-deliveries` | collapsed (reused) | Existing vanished-checkout fallback already used by `context_block::write_context_file` and pruned by `store::file_retention::prune_context_deliveries`. `steer::render` reuses it with `.json` suffix when `!repo.is_dir()`. |
| `git::scratch::ensure` | survives | Adds `checkout.is_dir()` precondition so it cannot recreate a vanished checkout. |
| `RetirementCause::UnsettledDelivery` | collapsed (reused) | Existing typed cause (`needs_person: true`, `failures: 0`, `retry_at: NULL`, renders `detail` verbatim in `ops::workspace::project_retirement`). Avoids a new enum variant, SQLite migration, Swift mirror edit, and protocol bump. |
| `wt::is_git_checkout` / `wt::non_git_checkout` | survives (internal helpers) | Single check distinguishing a live Git checkout from a plain directory or dangling `.git` pointer, and one safe manual-removal `OpsError::retained` sentence. |
| `task_retirements` / `WorkspaceRetirement` | survives unchanged | No schema or wire changes. |

## Source of truth & affected surfaces

- **Canonical records:** `task_retirements` in SQLite (`cause`, `reason`, `phase`, `failures`, `retry_at`) and on-disk filesystem state of `intent.checkout` + `<checkout>/.git`.
- **Consumers (all read `task_retirements` through `ops::workspace::project_retirement`, requiring zero consumer edits):**
  - `lf work show`, `lf machine state`, `lf worktree ls`, `lf abandon` / `lf work abandon`
  - Loopflow Desktop (Machine health popover, Workspace Brief, abandon Notice) and Mobile
  - `ops::task::retirement::sweep` (hourly cleanup)
- **Cross-harness & launch-mode trace:**
  - **Hooks (`lf __context-block` → `steer::claim`)** across Claude, Codex, Antigravity, OpenCode, and Pi (both Chat and Work sessions): calls `steer::render` → now falls back to `home/context-deliveries/*.json` when `!repo.is_dir()`, matching `context_block::write_context_file` (PR #2258).
  - **Idle wakes:** Work-session wakes (`steer::claim_work_session_wake`) use `steer::render_complete` in-memory and never touch disk; Chat wakes (`steer::claim_chat_wake` in `server/wake.rs` and `harness/antigravity.rs`) and terminal-restart/launch wakes (`steer::claim_launch` in `server/session_runtime.rs` and `harness/antigravity.rs`) go through `steer::render` and inherit the same fallback.
  - **Harness launch files:** Claude (`home/tmp`, `home/hook-settings`), Codex (`home/hook-settings`), and Pi (`home/hook-settings`) never create dirs in `cwd`. OpenCode (`add_opencode_context`) uses `write_prompt_log` and Antigravity (`launch_folder`) switches to `prompt::prompts_dir`, so neither can recreate a missing `cwd`.
- **Absent / error semantics:**
  - `intent.checkout` absent on disk (`!try_exists()`): `retire_missing_checkout` marks `phase = 'retired'` (unchanged).
  - `intent.checkout` exists, `!is_git_checkout` (non-dir, missing `.git`, or dangling `.git` whose `git rev-parse --absolute-git-dir` fails with `"not a git repository"`): `lock_task_pr_mutation` is skipped; `unsettled_work` / `close_shells` / `task_execution_blockers` still run; deletion reports `RetirementCause::UnsettledDelivery` (`needs_person: true`, `failures: 0`).
  - Genuine I/O or Git binary failure (e.g. `GitError::Io`, permission error on `try_exists`, or non-`"not a git repository"` git error): propagated as `RetirementCause::Other` so real system failures are never misclassified as missing `.git`.
  - Valid linked Git worktree on wrong branch / detached HEAD: keeps existing `mismatched_checkout` (`git -C <path> worktree remove .`).

## Boundaries & security

- **No auto-deletion of non-git directories:** Plain or partially torn-down directories can hold user data or external logs (like `.runs/` from `LaunchAgents`). Retirement never `rm -rf`s a path Git does not own.
- **No symlink/parent-repo spoofing:** `is_git_checkout` checks `checkout.is_dir()` and `checkout.join(".git").try_exists()?` *before* running `git rev-parse --absolute-git-dir`, so a plain directory nested inside an ancestor Git repository is never mistaken for a checkout root.
- **Retention of fallback steer files:** Writing vanished-checkout steer sources as `.json` in `LF_HOME/context-deliveries/` reuses `file_retention::prune_context_deliveries` (`DELIVERY_MAX_AGE_SECS`) without unbounded disk growth.
- **Security review:** Not needed (local filesystem and SQLite retirement state only; no auth, secrets, outbound data, or untrusted network input).

## What goes

- **Removed duplication:** Inline `cwd.join(".lf/prompts") + create_dir_all + git::exclude` block in `rust/loopflow-execution/src/harness/antigravity.rs` (`launch_folder`) replaced by `crate::prompt::prompts_dir`.
- **Exclusions:**
  - Do not touch the live Machine's `~/.lf/loopflow.db`, `/Users/jack/src/*`, or `~/Library/LaunchAgents/*.plist` from this Task's code or tests. (The live Machine's four rows will automatically transition from `other` (500+ failures) to `unsettled_delivery` (`failures: 0`) on the first sweep after upgrade, and retire once the owner unloads the stale `LaunchAgents` and removes those four directories.)
  - Do not replace `git worktree remove` with custom `fs::remove_dir_all` in `worktree_remove_owned` (retains Git's lock/submodule/dirty invariants; partial teardown is handled cleanly on the subsequent sweep).
  - Do not change SQLite schema, `RetirementCause` enum, Swift models, or wire protocol.

## Passes

### Pass 1 — Stop Loopflow from resurrecting vanished checkouts
- In `rust/loopflow-execution/src/prompt/mod.rs`: add `pub(crate) fn prompts_dir(repo_root: &Path) -> io::Result<PathBuf>` that checks `repo_root.is_dir()` (returning `io::ErrorKind::NotFound` if absent), creates `repo_root.join(".lf/prompts")`, and calls `crate::git::exclude(repo_root, PROMPTS_EXCLUDE_ENTRY)`. Use it in `write_prompt_log`.
- In `rust/loopflow-execution/src/harness/antigravity.rs`: replace `launch_folder`'s inline `create_dir_all(&prompts)` + `git::exclude` with `crate::prompt::prompts_dir(cwd)?`.
- In `rust/loopflow-execution/src/git/scratch.rs`: guard `ensure(checkout)` with `if !checkout.is_dir()` returning `io::ErrorKind::NotFound` before creating `.lf/scratch`.
- In `rust/loopflow-execution/src/steer.rs`: pass `store` into `render` (all three callers `claim`, `claim_launch`, `claim_chat_wake` already take `store: &SqliteStore`); when `repo.is_dir()`, write via `write_prompt_log` as before; when `!repo.is_dir()`, write `{timestamp}-[trace-]{rand}-steer.json` under `store.home_dir().unwrap_or_else(|_| crate::store::lf_home_dir()).join("context-deliveries")` and cite its absolute path (never creating `repo`).
- Add focused tests in `prompt/mod.rs`, `steer.rs` (or `store/steer_lifecycle_tests.rs`), `harness/antigravity.rs`, and `git/scratch.rs` proving none of them create a missing checkout directory and that `steer::claim` / `claim_chat_wake` / `claim_launch` deliver via `context-deliveries/*.json` when `repo` is gone.

### Pass 2 — Handle non-git and partially torn-down directories cleanly in retirement
- In `rust/loopflow-execution/src/ops/wt.rs`:
  - Add `pub(super) fn is_git_checkout(path: &Path) -> OpsResult<bool>`: returns `Ok(false)` when `!path.is_dir()` or `!path.join(".git").try_exists()?`; otherwise runs `crate::git::absolute_git_dir(path)` and maps `GitError::CommandFailed { stderr, .. }` containing `"not a git repository"` to `Ok(false)`, propagating all other errors.
  - Add `pub(super) fn non_git_checkout(checkout: &Path) -> OpsError` returning `OpsError::retained(RetirementCause::UnsettledDelivery, format!("Checkout is no longer a Git worktree. Inspect {} and save any work. Delete the directory only if it is safe to remove.", checkout.display()))`.
  - Update `retained_delivery` and `BranchDeletion::require_checkout` so that when `checkout` exists on disk and `!is_git_checkout(checkout)?` (or in `require_checkout` when `self.worktree.is_none()` and `!checkout.join(".git").is_file()` or `!is_git_checkout(checkout)?`), they return `non_git_checkout(checkout)` instead of failing with `GitError` or emitting broken `git -C <path> worktree remove .`.
- In `rust/loopflow-execution/src/ops/task/retirement.rs`:
  - Guard `lock_task_pr_mutation(checkout)` on `wt::is_git_checkout(checkout)?` instead of `checkout.is_dir()`.
  - At the top of `prepare_deletion`, if `!wt::is_git_checkout(checkout)?`, return `Err(wt::non_git_checkout(checkout))` (so completed Tasks with an open/merged/missing PR all report the same clear non-git hold after closing shells and checking running Sessions).
- Add focused tests in `rust/loopflow-execution/src/ops/task/retirement_tests.rs`:
  - Plain directory with no `.git` (completed merged PR, completed PR-less, and abandoned): records `RetirementCause::UnsettledDelivery`, `failures == 0`, `needs_person == true`, safe manual-removal sentence (no `git worktree remove`), closes shells, keeps directory untouched, and retires cleanly once the directory is deleted.
  - Partial teardown: `git worktree remove --force` fails on a read-only subdirectory leaving a dangling `.git` pointer; the following sweep classifies it as `RetirementCause::UnsettledDelivery` (`failures == 0`, no `fatal: not a git repository`), and once permissions are fixed and the directory is deleted, the next sweep retires the row.
  - Existing `merged_work_on_a_different_branch_offers_only_checkout_removal` continues to pass unchanged.
