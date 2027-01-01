# Plan: Resolve Task IDs in `lf sync --plan` (LOO-1244)

## Outcome & demo

- `lf sync <Task ID> --plan` (and `lf ws sync <Task ID> --plan`, plain and `--json`, plus the `workspace.sync` RPC with `preview: true`) resolves an open Task identifier through the same Task-lookup and stack-parent validation path as `lf sync <Task ID>`, and prints the planned `SyncPlan` without mutating Git, SQLite, or GitHub.
- Works for unstacked Tasks, already-stacked Tasks previewing the same parent or restacking onto another open Task, and unpushed local parent Tasks (planning against the local branch ref when `origin/<branch>` does not exist yet, without pushing).
- Headless acceptance check:
  ```bash
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
    cargo test -p loopflow --test integration sync_tests::sync_plan_resolves_open_task_ids_without_mutating < /dev/null
  ```

## Noun inventory

| Noun | Disposition | Role |
|---|---|---|
| `SyncInput` (`engine::checkout`) | survives | Carries `onto` and `preview` (`--plan`) from CLI and Machine server RPC into one `run_sync_in` path. |
| `Sync::Planned` / `SyncPlan` (`engine::checkout`, `ops::sync`) | survives | Wire DTO and rendered output (`base_ref`, `fork_base`, `class`, `strategy`, `unique_commits`, `changed_files`). Wire shape unchanged. |
| `WorkspaceDelivery` / `ManagedTask` (`ops::workspace`, `ops::task::delivery`) | survives | Resolves the current checkout's Task and Workspace authority once at `ops::workspace::sync`. |
| `open_task_named` (`ops::task`) | survives | Single lookup rule matching another open, unmerged Task by identifier (`WorkSelector`) or branch; shared by `sync_execution` and `ops::pr`. |
| `StackParent` / `select_stack_parent` (`ops::task`) | survives | Read-only parent Task/PR selector and placement validator; already shared by `record_stack_parent` and `checkout_explain`, reused here for `--plan`. |
| `stack_task` (`ops::task`) | survives | Mutating stack write (fetch, push behind parent, insert `TaskPr`, persist `stack_task_placement`, retarget open PR); runs only when `!plan_only`. |
| `preview_stack_sync` (`ops::task`, `pub(super)` fn) | collapsed (no new type) | Read-only counterpart to `stack_task` returning `OpsResult<(String, String)>` (`target_ref`, `fork_base`) using only local SQLite and Git queries. |

Migration-only pieces: none (no schema, wire DTO, or config changes).

## Source of truth & affected surfaces

- **Canonical Task & stack authority:** SQLite (`tasks`, `task_prs`, `workspaces`) read via `open_task_named` and `select_stack_parent`; Git refs (`refs/remotes/origin/<branch>`, `refs/heads/<branch>`, `git merge-base`) read locally without fetch or push.
- **Root cause:** In `rust/loopflow-execution/src/ops/sync_execution.rs`, `run_sync_in` guarded `open_task_named` behind `!plan_only` so `--plan` would skip `stack_task`. That caused `--plan` to pass the raw Task identifier (e.g. `LOO-1229`) straight to `plan_sync` (failing with `git rev-list --count <ID>..HEAD: unknown revision` on an unstacked Task, and falsely reporting `"<ID> names no other open Task"` on an already-stacked Task).
- **Affected surfaces (all converge on `ops::sync_execution::run_sync_in`):**
  - `lf sync <Task ID> --plan` and `lf ws sync <Task ID> --plan` (`rust/loopflow/src/lf/commands/ops/mod.rs` → `engine::checkout::carry_sync`)
  - Machine server `workspace.sync` RPC with `preview: true` (`rust/loopflow/src/lf/commands/write.rs` → `engine::checkout::sync` → `carry_sync`)
  - Works uniformly across tracker identifiers (`LOO-1229`), `WorkId`s/prefixes, and parent branch names because `open_task_named` delegates to `store.get_task_by_issue` (`WorkSelector`) and `store.get_task_by_branch`.
- **Target ref & `fork_base` resolution in `preview_stack_sync`:**
  1. Reload `managed` (`ManagedTask::Managed { store, task }`) and call `select_stack_parent(&store, &task, parent).await?` (enforces non-self, unmerged, and placed-branch checks identically to `stack_task`).
  2. Pick `target_ref` from `parent.branch()` without fetching or pushing:
     - If `has_origin(worktree)? && ref_exists(worktree, "refs/remotes/origin/{branch}")?` → `origin/{branch}` (matches `CheckoutBase::Stacked::sync_ref` and already-stacked `lf sync --plan`).
     - Else if `ref_exists(worktree, "refs/heads/{branch}")?` → `{branch}` (handles unpushed local parent or origin-less repo without mutating Git).
     - Else → error `"stack parent {}'s branch {branch} is neither local nor on origin"` (matches `stack_parent_branch`).
  3. Compute `fork_base` to match `stack_existing_task` + `task_stack_for`:
     - `switching_parent = task.parent_pr_id.as_ref().is_some_and(|current| parent.pr.as_ref().is_none_or(|pr| &pr.id != current))`
     - If `switching_parent || !commit_exists(worktree, &task.base_commit)?` → `merge_base(worktree, "HEAD", &target_ref)?`
     - Else → `task.base_commit.clone()`
- **Absent / error states:**
  - Target names self, a `Done`/`Abandoned`/merged Task, or non-Task checkout / `main`: `open_task_named` returns `Ok(None)` and `--plan` falls through identically to `lf sync <target>`.
  - Target names an open Task with no placed branch: `select_stack_parent` returns `"stack parent <ID> has no placed branch; run lf checkout <ID> first"`, matching `lf sync <ID>`.
  - Target's branch exists neither on `origin` nor locally: returns `"stack parent <ID>'s branch <branch> is neither local nor on origin"`.
- **Passed-over option:** Stripping `fork_base` and only mapping `<Task ID>` → `<branch>` in `run_sync_in` was passed over because `plan_sync` uses `fork_base` to compute `unique_commits`, `changed_files`, `class`, and stacked `strategy` (`MergeTarget`/`Noop`, never `ResetToBase`), and restacking onto a different parent needs `merge_base(HEAD, target_ref)` to match `lf sync <ID>`.

## Boundaries & security

- Strictly local, read-only SQLite + Git reads: zero `git fetch`/`push`/`merge`/`reset`/`commit`, zero SQLite writes, zero `gh` calls.
- No auth, secrets, outbound data, or wire/input-trust boundaries change; `lf security-review` is not needed.

## What goes

- No files, symbols, tests, or fixtures are deleted.
- Out of scope: changing `lf sync <Task ID>` outside a Task checkout (unbound worktrees and `main` do not resolve Task IDs in `lf sync` either), changing `SyncPlan` wire JSON fields, or fetching/pushing during `--plan`.

## Passes

### Pass 1: Read-only Task ID resolution in `lf sync --plan` and integration coverage

1. **`rust/loopflow-execution/src/ops/task.rs`:** Add `pub(super) fn preview_stack_sync(worktree: &Path, parent: &str, managed: &ManagedTask) -> OpsResult<(String, String)>` right beside `stack_task`, reusing `select_stack_parent` and local ref/merge-base reads as specified above.
2. **`rust/loopflow-execution/src/ops/sync_execution.rs`:** Remove `!plan_only` from the `open_task_named` filter in `run_sync_in`; when `plan_only` is true, call `preview_stack_sync`, run `plan_sync(repo_root, Some(&target_ref), Some(fork_base))`, and return `Ok(Sync::Planned { plan })`.
3. **`rust/loopflow/tests/sync_tests.rs`:** Add `sync_plan_resolves_open_task_ids_without_mutating` covering:
   - Unstacked Task running `lf sync INF-123 --plan` (and `--json`): succeeds, prints `base: origin/parent`, `fork_base`, and `strategy: merge_target`, leaves `HEAD`, working tree, `task_stack` (`None`), and `gh.log` untouched.
   - Already-stacked Task running `lf sync INF-123 --plan` (same parent) and `lf sync INF-125 --plan` (different parent restack): succeeds with the right `base_ref` and `fork_base` (`merge_base` on restack) without mutating the recorded stack or PR base.
   - Unpushed local parent Task running `lf sync INF-123 --plan`: resolves against local branch `parent` without pushing to `origin`.
   - Unplaced open Task running `lf sync <ID> --plan`: surfaces the same `"has no placed branch"` error as `lf sync <ID>`.
4. **Verify:** Run focused integration tests (`sync_tests::sync_plan_resolves_open_task_ids_without_mutating`, `sync_tests::stacking_on_an_unpushed_parent_pushes_its_branch_and_sync_follows_it`, `sync_tests::stacking_on_a_different_parent_keeps_inherited_files_on_sync`) and `cargo fmt --check`. (Note from probe: `sync_tests::sync_onto_an_open_task_stacks_it_moves_its_pr_and_main_detaches_it` fails pre-existing on Apple Git 2.39.5 at line 2973 because `git merge-tree --merge-base` requires Git ≥ 2.40; Homebrew/CI Git supports it.)
