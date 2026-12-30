# Plan: Resolve `work move` and `session send --task` with `addressed_work`, the SSH `--task` source with the local resolver, then delete `TaskLookup`

## Outcome & demo

Every Task move and Session Task send resolves its CLI selector once at entry via `work_route::addressed_work`; the SSH Task source resolves its selector once at entry via the local resolver `machine::task::resolve_task_id(&store, selector, None)`. All three pass typed `&WorkId` down into `loopflow-execution`. The temporary `machine::task::TaskLookup` bridge introduced in PR #2453 is deleted; no `&str` selector crosses into `work_move::move_task`, `work_move::packet::send_task`, or `machine::task::task_source`.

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
| `machine::task::resolve_task_id(store, selector, None)` | `survives` (gains the SSH source caller) | Answers "which Task saved here does this selector name, if any" as `Result<Option<WorkId>>`; already the resolver behind `work_route::resolve`. The SSH source wants exactly this and none of `addressed_work`'s peer fallback or `NotFound`. |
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
   - When `work_route` is `Some(route)`, pass `&route.task_id` to `machine::task::task_source`.
   - When `work_route` is `None` and `cli.task` is `Some(selector)`, ask the local resolver, not `addressed_work`: `read_registry()?` then `machine::task::resolve_task_id(&store, selector, None)?`. `Some(work)` goes to `task_source(&work)`; `None` (absent registry, remote-only selector, unimported tracker issue) attaches no source and SSH proceeds; ambiguity and unreadable-registry errors propagate, as they do today through `TaskLookup::Selector`.
   - Do **not** call `addressed_work` here and match on `ErrorCode::NotFound`. `addressed_work` answers "which Work ID does this operation address, possibly on a peer"; the source lookup asks "which Task saved here". Raising `NotFound` to catch it one line later, and returning a parsed-but-unknown `WorkId` only for `task_source` to find nothing, is a guard around a precondition the local resolver does not have.
   - Put the two-arm choice in one private `ssh.rs` function (route's `task_id`, else the local resolver, then `task_source`) so it is testable without `run_with_io`.

4. **Remaining `TaskLookup::Exact` callers (mechanical unwrap to `&WorkId`)**
   - `rust/loopflow-execution/src/ops/work_move.rs`: `move_session`, `move_task`, `relay_task`, `send_task`.
   - `rust/loopflow-execution/src/ops/work_move/packet.rs`: `send`, `send_task`.
   - `rust/loopflow/src/lf/commands/ssh.rs`: `move_task(&route.task_id, ...)`.
   - `rust/loopflow/src/lf/commands/write.rs`: `Write::WorkMove` (`move_task(work_id, ...)`), `Write::remote` (`task_source(work)`).
   - `rust/loopflow/src/lf/commands/work_route.rs`: `tracker_uuid_resolves_only_at_selector_entry` test (`packet::send_task(&store, &bare, &here, None)`).

## Boundaries & security

- **Protocol / wire:** Unchanged (protocol stays at 62, no DTO or SQLite schema changes).
- **Storage / latency:** One extra read-only SQLite lookup in `addressed_work` at CLI entry (`mutation.rs`, `session.rs`; the `ssh.rs` fallback reads the registry once through `resolve_task_id`), matching existing `WorkChanges`, `WorkDiff`, and `SessionTranscript` entry paths. Never creates a missing registry database (`read_registry()` / `open_existing_store()`).
- **Security:** No changes to auth, secrets, credential forwarding, outbound data, or untrusted wire input; `lf security-review` is not needed.

## What goes

- **Deleted symbols:** `loopflow_execution::machine::task::TaskLookup` and its `impl` (`Selector`, `Exact`, `TaskLookup::require`, `TaskLookup::resolve`, `TaskLookup::source`).
- **Deleted imports:** `TaskLookup` imports in `work_move.rs`, `work_move/packet.rs`, `ssh.rs`, `write.rs`.
- **Exclusions:** Do not alter `Store::get_task_by_issue` / `SqliteStore::task_by_issue` (still used across tracker/linear/ops code), `SessionCommand::Send`'s CLI argument type (`Option<String>` stays so selector resolution works), or `work_route::addressed_work`'s contract.

## Passes

### Pass 1 (end-to-end)

1. In `rust/loopflow-execution/src/machine/task.rs`, delete `TaskLookup` and add `find_task` (private), `pub(crate) async fn require_task(store: &Store, work: &WorkId) -> Result<Task>`, and `pub async fn task_source(work: &WorkId) -> Result<Option<TaskSource>>`.
2. Narrow `work_move::move_task`, `work_move::relay_task`, and `work_move::packet::send_task` to take `&WorkId`, calling `machine::task::require_task`.
3. Update `mutation.rs:351` and `session.rs:492` to resolve selectors with `work_route::addressed_work`, `ssh.rs:151` to resolve with `machine::task::resolve_task_id(&store, selector, None)`, and unwrap the remaining `TaskLookup::Exact` call sites in `ssh.rs`, `write.rs`, and `work_route.rs`.
4. Add focused regression tests, each of which fails if the moved call site breaks:
   - `addressed_work` returns the multi-Task ambiguity error for a tracker label shared across two repositories, and still resolves each exact `WorkId` (the move and send entries now depend on this; `children_tests.rs` already pins the same rule for `task_by_issue`, so do not assert the two paths against each other).
   - The `ssh.rs` source function: a selector naming a local Task with uncommitted work stops the forward with the commit-and-push error; a selector no Task here answers to returns `None`; a cross-repository tie propagates.
   - `task_source` returns `None` for a repository-root `WorkId` and for an absent registry.
5. Verify zero `TaskLookup` references remain and run focused tests (`machine::task`, `work_route`, `ssh`, `task_remote_tests`, and targeted `machine_commands` move tests).

## Deferred findings

For `ship-review`; none blocks this outcome.

- **Does the SSH `--task` fallback reach anything?** `work_route::resolve(cli)` already resolves `cli.task` for every command `launch_task` admits, so the fallback fires only for `Open`, `Page`, `Session Transcript`, `Task Admit`, `Steer` whose target equals `cli.task`, and a selector found outside a `--repository` scope. If none of those needs `LF_TASK_SOURCE` on the destination, the fallback and its selector go entirely and the source comes from the route alone. Separate outcome (small); needs one real forwarded command per case before deleting. Not here: it changes what a forwarded command carries.
- **Repository-root exclusion is spelled three ways:** the `task.id != task.repository_id` filter in `find_task`, `SqliteStore::is_routable_task`, and `WHERE t.id<>t.repository_id` in `task_candidates_in`. One owner (a storage read that returns only Tasks) would remove the filter from `machine::task`. Separate outcome (small).
- **`lf work move NOPE-1` now reads `Work NOPE-1 was not found`** (structured `NotFound`) instead of `no Task NOPE-1 on this Machine`. No test or script matches the old text; an unknown full ID keeps the old sentence. Accepted, worth one line in the PR body.
- **`Store::get_task_by_issue` still takes selectors inside `loopflow-execution`** at about forty call sites (tracker, linear, pause, auto, run). This plan closes the move path only; the wider "selectors end at entry" rule is a separate, larger outcome.
- **`session.rs` reads the registry twice** (`open_shared_store` then `addressed_work`'s read-only open). `store.sqlite.resolve_task_id` would save the open but fork the entry rule; keep `addressed_work`.
