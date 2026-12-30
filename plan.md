# Plan: Resolve `work move`, `session send --task`, and SSH `--task` source with `addressed_work`, then delete `TaskLookup`

## Outcome & demo

Every Task move, Session Task send, and SSH Task source lookup resolves CLI selectors once at entry via `work_route::addressed_work` and passes typed `&WorkId` down into `loopflow-execution`. The temporary `machine::task::TaskLookup` bridge introduced in PR #2453 is deleted; no `&str` selector crosses into `work_move::move_task`, `work_move::packet::send_task`, or `machine::task::task_source`.

**Headless acceptance check:**
```bash
! git grep -n "TaskLookup" rust/
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib machine::task:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib lf::commands::work_route::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib lf::commands::ssh:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test task_remote_tests < /dev/null
```

## Probe: `get_task_by_issue` vs `resolve_task_id(selector, None)` agreement

Verified directly in `rust/loopflow-storage/src/sqlite/children.rs`:

- `Store::get_task_by_issue(issue)` (`rust/loopflow-execution/src/store/children.rs:107`) calls `SqliteStore::task_by_issue(issue)` (`rust/loopflow-storage/src/sqlite/children.rs:799-806`), which opens a savepoint and calls `resolve_task_id_in(&snapshot, issue, None, None)?`, then `task_on(&snapshot, &id)`.
- `work_route::addressed_work(selector)` (`rust/loopflow/src/lf/commands/work_route.rs:111-125`) calls `SqliteStore::resolve_task_id(selector, None)` (`rust/loopflow-storage/src/sqlite/children.rs:841-854`), which opens a savepoint and calls the exact same `resolve_task_id_in(&snapshot, selector, None, None)`.
- Inside `resolve_task_id_in` (`children.rs:1840-1865`), `task_candidates_in` runs across all repositories (`WHERE t.id<>t.repository_id`), prefers an exact `WorkId` match when `selector.exact_id` is present, and otherwise passes all candidates to `unique_task_id`.
- When two Tasks in different repositories share a tracker label (e.g. `FIX-1`) or short hex prefix, both paths return the identical `StoreError::InvalidData("multiple stable Tasks resolve to ...; use a longer Task ID:\n...")`. Neither breaks cross-repository ties arbitrarily.

## Noun inventory

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `machine::task::TaskLookup` (`Selector` / `Exact`) | `deleted` | Temporary bridge from PR #2453; CLI selector resolution lives at entry in `work_route::addressed_work`, so execution APIs take `&WorkId` directly. |
| `work_route::addressed_work` | `survives` | Single CLI-boundary selector-to-`WorkId` resolver (queries local registry via `resolve_task_id(selector, None)`, falls back to `WorkId::parse`, returns `ErrorCode::NotFound` for unknown non-IDs). |
| `machine::task::task_source` | `collapsed` (replaces `TaskLookup::source`) | Distinct behavior: opens the existing local store without creating it, excludes repository root rows, and validates/builds `Option<TaskSource>` for one `&WorkId`. |
| `machine::task::require_task` (`pub(crate)`) | `collapsed` (replaces `TaskLookup::require`) | Distinct behavior: loads one `&WorkId` from `Store`, excludes repository root rows (`task.id != task.repository_id`), and returns `"no Task {work} on this Machine"` when absent. |
| `work_move::move_task` / `work_move::packet::send_task` | `survives` (signature narrowed to `&WorkId`) | Core Task transfer operations; no longer accept `&str` selectors. |

No schema migrations or wire DTO changes.

## Source of truth & affected surfaces

- **Canonical resolution:** `loopflow_storage::sqlite::SqliteStore::resolve_task_id(selector, None)` via `loopflow::lf::commands::work_route::addressed_work(selector)`.
- **Canonical exact-Task load:** `loopflow_execution::machine::task::{find_task, require_task, task_source}` backed by `Store::get_task(work)` with repository-root exclusion (`task.id.as_str() != task.repository_id.as_str()`).

### Call sites moving onto `addressed_work` and `&WorkId`

1. **`rust/loopflow/src/lf/commands/mutation.rs:349-359` (`lf work move`)**
   - Resolve `let work = super::work_route::addressed_work(issue)?;` and pass `&work` to `work_move::move_task`.
   - Known Task (ID, prefix, tracker UUID, tracker label): resolves to exact `WorkId` identically to `get_task_by_issue`.
   - Ambiguous cross-repo tracker label / prefix: propagates `StoreError::InvalidData` identically.
   - Unknown non-ID selector (e.g. `NOPE-1`): returns structured `ErrorCode::NotFound` (`"Work NOPE-1 was not found"`) before opening the move relay.
   - Unknown valid `WorkId` or repository root ID: passes `addressed_work`, rejected in `relay_task` via `require_task` with `"no Task {work} on this Machine"`.

2. **`rust/loopflow/src/lf/commands/session.rs:488-498` (`lf session send --work/--task`)**
   - Resolve `let work = super::work_route::addressed_work(task)?;` and pass `&work` to `work_move::packet::send_task`.
   - SSH relay (`work_move::send_from`) already sends full `task.id`; manual CLI invocations with tracker labels, prefixes, or bare UUIDs resolve through `addressed_work` with the same ambiguity and not-found semantics as `mutation.rs`.

3. **`rust/loopflow/src/lf/commands/ssh.rs:144-156` (SSH `--task` source)**
   - When `work_route` is `Some(route)`, pass `&route.task_id` directly to `machine::task::task_source`.
   - When `work_route` is `None` and `cli.task` is `Some(selector)`, resolve via `super::work_route::addressed_work(selector)`:
     - `Ok(work)` -> call `machine::task::task_source(&work)`.
     - `Err(err)` with `ErrorCode::NotFound` -> treat as `None` (no local `TaskSource` to attach). This preserves SSH forwarding when `cli.task` names a remote-only selector or unimported tracker issue, or when the local registry is absent.
     - Any other `Err(err)` (cross-repo ambiguity, corrupt/unreadable registry) -> propagate immediately rather than silently skipping `LF_TASK_SOURCE`.

4. **Remaining `TaskLookup::Exact` callers (mechanical unwrap to `&WorkId`)**
   - `rust/loopflow-execution/src/ops/work_move.rs`: `move_session`, `move_task`, `relay_task`, `send_task`.
   - `rust/loopflow-execution/src/ops/work_move/packet.rs`: `send`, `send_task`.
   - `rust/loopflow/src/lf/commands/ssh.rs`: `move_task(&route.task_id, ...)`.
   - `rust/loopflow/src/lf/commands/write.rs`: `Write::WorkMove` (`move_task(work_id, ...)`), `Write::remote` (`task_source(work)`).
   - `rust/loopflow/src/lf/commands/work_route.rs`: `tracker_uuid_resolves_only_at_selector_entry` test (`packet::send_task(&store, &bare, &here, None)`).

## Boundaries & security

- **Protocol / wire:** Unchanged (protocol stays at 62, no DTO or SQLite schema changes).
- **Storage / latency:** One extra read-only SQLite lookup in `addressed_work` at CLI entry (`mutation.rs`, `session.rs`, `ssh.rs` fallback only), matching existing `WorkChanges`, `WorkDiff`, and `SessionTranscript` entry paths. Never creates a missing registry database (`read_registry()` / `open_existing_store()`).
- **Security:** No changes to auth, secrets, credential forwarding, outbound data, or untrusted wire input; `lf security-review` is not needed.

## What goes

- **Deleted symbols:** `loopflow_execution::machine::task::TaskLookup` and its `impl` (`Selector`, `Exact`, `TaskLookup::require`, `TaskLookup::resolve`, `TaskLookup::source`).
- **Deleted imports:** `TaskLookup` imports in `work_move.rs`, `work_move/packet.rs`, `ssh.rs`, `write.rs`.
- **Exclusions:** Do not alter `Store::get_task_by_issue` / `SqliteStore::task_by_issue` (still used across tracker/linear/ops code), `SessionCommand::Send`'s CLI argument type (`Option<String>` stays so selector resolution works), or `work_route::addressed_work`'s contract.

## Passes

### Pass 1 (end-to-end)

1. In `rust/loopflow-execution/src/machine/task.rs`, delete `TaskLookup` and add `find_task` (private), `pub(crate) async fn require_task(store: &Store, work: &WorkId) -> Result<Task>`, and `pub async fn task_source(work: &WorkId) -> Result<Option<TaskSource>>`.
2. Narrow `work_move::move_task`, `work_move::relay_task`, and `work_move::packet::send_task` to take `&WorkId`, calling `machine::task::require_task`.
3. Update `mutation.rs:351`, `session.rs:492`, and `ssh.rs:151` to resolve selectors with `work_route::addressed_work` (preserving `NotFound => None` for `ssh.rs`'s remote-only `cli.task` fallback while propagating ambiguity/DB errors), and unwrap the remaining `TaskLookup::Exact` call sites in `ssh.rs`, `write.rs`, and `work_route.rs`.
4. Add focused regression tests covering:
   - Cross-repository tracker-label ambiguity agreement between `addressed_work` and `store.get_task_by_issue` (both return the multi-Task ambiguity error; exact `WorkId` still resolves).
   - `ssh.rs` `--task` source fallback: resolves a local selector (catching unpushed/uncommitted source), skips `NotFound` for a remote-only selector so SSH proceeds, and propagates cross-repo ambiguity.
   - `task_source` ignoring repository-root `WorkId`s and absent registries.
5. Verify zero `TaskLookup` references remain and run focused tests (`machine::task`, `work_route`, `ssh`, `task_remote_tests`, and targeted `machine_commands` move tests).
