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
| `stack_parent_branch` / `StackParentBranch` (`ops::task`) | survives | The one reading of the parent's branch against origin (`Current`, `Behind`, `LeftOut`); shared by execution and `checkout_explain`, now also picks the preview's merge ref. |
| `stacked_base_commit` (`ops::task`, private fn) | new, replaces an inline expression | The fork point a restack records; called by `stack_existing_task` and the preview so the two cannot drift. |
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
  2. Pick `target_ref` from `stack_parent_branch(&main, &parent)?`, the classifier execution and `checkout_explain::push_stack_effects` already share. No inline `has_origin`/`ref_exists` checks and no second copy of the "neither local nor on origin" error:
     - `StackParentBranch::Behind` → `{branch}` (local). The sync would push this branch first, so origin's tip becomes the local one. Covers a never-pushed parent and an unpublished parent whose origin branch is behind.
     - `Current` or `LeftOut` → `origin/{branch}` (matches `CheckoutBase::Stacked::sync_ref`).
  3. Compute `fork_base` through one private function in `ops::task` that `stack_existing_task` also calls (lift its inline `base_commit` expression; write-path behaviour unchanged): `stacked_base_commit(task, parent_pr: Option<&TaskPrId>, worktree, parent_ref) -> OpsResult<String>` returns `merge_base(worktree, "HEAD", parent_ref)` when `task.parent_pr_id` is set and differs from `parent_pr` (an unrecorded parent counts as different), else `task.base_commit.clone()`. The preview then applies `task_stack_for`'s read-side recovery: if that commit does not exist locally, use `merge_base(worktree, "HEAD", &target_ref)`.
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

## Docs

- `docs/ops.md` — Documented `lf sync <ID> --plan` (with example output and read-only/unpushed-parent behavior) under **Stack dependent Tasks**.

## Passes

Pass 1 complete in 7e1922bff. Task previews resolve the parent and fork locally. Five focused integration tests and cargo fmt --check passed. Live restacks resolve the upstream lazily to preserve fetch behavior.

Built concept review, pass 1: advance. Lookup, parent validation, branch classification and fork rule are each one function shared by preview and sync; `sync_tests::sync_plan` (3 tests) passes at 7e1922bff. No review targets opened.

## Deferred findings

- **The preview omits what restacking changes outside this Task** (concept review, separate outcome, ~half a day). `lf sync <Task ID>` restacks before it merges: it records the parent, may push the parent's branch, retargets this Task's open PR, and can turn off Auto or withdraw the merge request on the parent's PR. `SyncPlan` models only the merge, so `lf sync <Task ID> --plan` prints the same lines as `lf sync --plan` on a Task already stacked there. `checkout_explain::push_stack_effects` already composes these sentences. Showing them needs a required field on `Sync::Planned`, a refreshed `tests/fixtures/dto/server_schema.json`, and a render change. Additive, so it can land any time; kept out here because this Task rules out wire changes.
- **A settled recorded parent is not skipped in the preview** (built concept review, note). `record_stack_parent` and `checkout_explain::push_stack_effects` return early on `TaskPr::is_settled` before `stack_parent_branch`; `preview_stack_sync` does not. Reaching it needs a child whose recorded parent PR settled while the same parent Task stays open under a newer PR record; no real case found, and `open_task_named` already turns away the common merged parent. Fix if one appears: the same guard, falling through to the ordinary plan.
- **`stacked_base_commit` takes a closure** (built concept review, note). It keeps the write path from resolving the parent ref when the parent is unchanged. `stack_existing_task` already runs `fetch_task_refs` first, so `resolve_upstream_base`'s second fetch looks redundant; dropping it would let the function take `&str`. Changes write-path fetch behaviour, so not here.
- **An open parent PR with its origin branch gone** (built concept review, note; belongs with the effects outcome above). The sync reads GitHub and refuses a merged parent; the preview reads no GitHub and plans against the local branch.
- **Origin-less repositories** (note). The earlier draft fell back to the local ref when there is no `origin`. No Task stack reaches that setup (a recorded stack always syncs `origin/<parent>`), so the branch was dropped instead of guarded.
- **`preview_stack_sync` returns `(String, String)`** (note). One caller in the same module; it earns a type only if the deferred effects above join it.
