# Plan: Strict `RepositoryId`, `ProjectId`, `WaveId` and `WorkSelector` cleanup

## Outcome & demo

`RepositoryId`, `ProjectId`, and `WaveId` are strict validated UUID newtypes across parsing, serde, and SQLite decoding (`from_raw` deleted on `RepositoryId` and `ProjectId`; `WaveId` already strict). Every `RepositoryId`, `ProjectId`, `WaveId`, and `WorkRef` converts infallibly into `WorkId` via `From`, removing ~90 redundant `WorkId::parse(x.as_str())` round-trips across `loopflow-model`, `loopflow-storage`, `loopflow-execution`, and `loopflow`. `WorkSelector::id()` and its dead opaque-historical fallback are deleted, with exact-ID SQL lookups driven strictly by `WorkSelector.exact_id: Option<WorkId>`.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model --lib < /dev/null \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib < /dev/null \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib id_tests < /dev/null \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
```
Plus grep verification that `RepositoryId::from_raw`, `ProjectId::from_raw`, `WorkSelector::id`, and `WorkId::parse(<typed_id>.as_str())` have zero remaining matches across `rust/`.

## Noun inventory

| Noun | Disposition | Reason / replacement |
|---|---|---|
| `RepositoryId` | survives (tightened) | Strict `repo_<uuid>` identity for a selected repository plan; gains strict `Deserialize`, `ToSql`/`FromSql`, `PartialOrd`/`Ord`, `From<RepositoryId> for String`, and infallible `From<RepositoryId>`/`From<&RepositoryId> for WorkId`. |
| `ProjectId` | survives (tightened) | Strict `proj_<uuid>` identity for a Wave's tracker project; gains strict `Deserialize`, `ToSql`/`FromSql`, `PartialOrd`/`Ord`, `From<ProjectId> for String`, and infallible `From<ProjectId>`/`From<&ProjectId> for WorkId`. Dead UUIDv5 fallback in `ProjectId::for_wave` deleted. |
| `WaveId` | survives (unchanged validation) | Already strict bare UUID via `uuid_id!(WaveId)`; gains infallible `From<WaveId>`/`From<&WaveId> for WorkId`. |
| `WorkRef` | survives | Tagged union of `Repository`/`Wave`/`Project`/`Task`; gains infallible `From<WorkRef>`/`From<&WorkRef> for WorkId`. |
| `strict_prefixed_uuid_id!` | survives (`pub(crate)` macro in `loopflow-model`) | Strict counterpart to `prefixed_uuid_id!` for `RepositoryId` and `ProjectId`, avoiding `from_raw` and lenient serde without breaking the 12 out-of-scope legacy `prefixed_uuid_id!` types (`MachineId`, `RunId`, `WorkspaceId`, etc.). |
| `RepositoryId::from_raw` | deleted | Replaced by `RepositoryId::FromSql` on SQLite reads, `RepositoryId::parse` on string boundaries, `WorkRow.repository_id` in `work_route.rs`, and `RepositoryId::new()` in unit test fixtures. |
| `ProjectId::from_raw` | deleted | Replaced by `ProjectId::FromSql` on SQLite reads and `ProjectId::parse` at string boundaries (`tracker.rs`). |
| `WorkSelector::id()` | deleted | Dead opaque-historical ID fallback; `tasks.id` already decodes strictly as `WorkId`. Exact lookups use `selector.exact_id: Option<WorkId>`; error messages use `selector.input()`. |
| `WorkSelector::input()` | collapsed (accessor on existing `input: &'a str` field) | Diagnostic spelling of the caller's raw selector string for error messages where `exact_id` is `None`. |

**Migration-only pieces:** None — no SQLite schema or migration changes. `rewrite_adoption_project_ids.sql` already rewrites legacy `project_adoption_*` rows before any migrated store opens.

## Source of truth & affected surfaces

- **Canonical types (`rust/loopflow-model/src/id.rs`, `rust/loopflow-model/src/durable.rs`):**
  - `RepositoryId`: lowercase `repo_<uuid>` (validated via `Uuid::parse_str`).
  - `ProjectId`: lowercase `proj_<uuid>` (validated via `Uuid::parse_str`).
  - `WaveId`: lowercase `<uuid>` (already `uuid_id!(WaveId)`).
  - `WorkId`: lowercase `<uuid>` or `{repo_,proj_,task_}<uuid>`. Because `RepositoryId`, `ProjectId`, and `WaveId` are strict subsets of `WorkId` with identical canonicalization, `From<T>` / `From<&T> for WorkId` construct `WorkId` directly via a `pub(crate)` validated constructor with zero re-parsing.
- **Wire & JSON Schema surface:**
  - `strict_prefixed_uuid_id!` retains `#[serde(transparent)]` (identical to `prefixed_uuid_id!`), so `tests/fixtures/dto/server_schema.json` does not change, protocol revision stays at 63, and no Swift changes are needed.
  - Deserializing a malformed `RepositoryId` (e.g., in `RepositoryIdentity`, `RepositoryUsage`, `WorkRef::Repository`) or `ProjectId` (e.g., in `WorkRef::Project`) now fails with a serde error instead of silently wrapping arbitrary strings.
- **SQLite decode surface (`rust/loopflow-storage`):**
  - `RepositoryId` and `ProjectId` implement `rusqlite::ToSql` and strict `rusqlite::types::FromSql`, matching `WorkId` and `WaveId`.
  - Malformed persisted IDs fail immediately at row decode (`FromSqlConversionFailure` -> `StoreError::Sqlite`), rather than leaking unvalidated strings or requiring manual `parse()` wrappers.
  - `ancestry::select_exact` takes `&WorkId` and is skipped when `selector.exact_id` is `None`.
  - `children::task_candidates_in` binds `selector.exact_id.as_ref()` (`Option<&WorkId>` -> SQL `NULL` when absent) for `?1`, so `WHERE id=?1` and `t.id=?1` match only valid `WorkId`s.
  - `ancestry::select_below` takes `parent: WorkId` instead of `&str`, and `scope_defaults.rs` carries typed `Option<WaveId>` / `Option<RepositoryId>` / `Option<&ProjectId>` instead of string round-trips.
- **CLI & execution consumers (`rust/loopflow-execution`, `rust/loopflow`):**
  - `work_route.rs:514`: uses `work.repository_id` directly (`if let Some(repository) = work.repository_id`) instead of `RepositoryId::from_raw(work.id.to_string())`.
  - `config/migrate.rs:106`: parses `scope_kind = 'repository'` with `RepositoryId::parse(id).map_err(anyhow::Error::msg)?` (matching `WaveId::parse` on line 109).
  - `tracker.rs:556`: parses `id` with `ProjectId::parse(id)?` (matching `WorkId::parse` / `WaveId::parse` directly above it).
  - `ops/task/remote.rs:97`: `selector.matches(...)` continues working without `selector.id()` because `WorkSelector::matches` checks `exact_id`, `external_id`, and `external_identifier`.
  - ~90 `WorkId::parse(x.as_str())` conversions across `loopflow-model`, `loopflow-storage`, `loopflow-execution`, and `loopflow` (production + tests) collapse to `WorkId::from(x)` / `WorkId::from(&x)` / `.into()`.

## Boundaries & security

- **Pre-migration test hazard (verified):** `rust/loopflow-storage/src/sqlite/plan_carriers.rs::rewrite_adoption_project_ids` intentionally opens a fixture frozen *before* `rewrite_adoption_project_ids.sql` runs, while `projects.id` still holds legacy `project_adoption_*` strings, and currently calls `held_wave_project_in(&conn, wave)` before upgrading. Update that pre-migration assertion to query `projects` as raw `String` before `upgrade_from_migration`, and keep `held_wave_project_in` for the post-migration assertion.
- **Query plan invariant:** `query_plans.rs` exercises `resolve_task_id` (`task_candidates_in`). Binding `Option<&WorkId>` (`None` -> SQL `NULL`) for `?1` keeps the `PRIMARY KEY` seek on `tasks(id)` intact; verify `cargo test -p loopflow-storage --lib query_plans::` passes.
- **No security-review trigger:** Pure Rust internal type tightening; no auth, secret handling, outbound data, credential forwarding, or new wire endpoints change.

## What goes

- **Deleted symbols:**
  - `RepositoryId::from_raw` and `ProjectId::from_raw` (by moving both off `prefixed_uuid_id!` onto `strict_prefixed_uuid_id!`).
  - `WorkSelector::id()` in `rust/loopflow-model/src/id.rs`.
  - Dead UUIDv5 fallback branch in `ProjectId::for_wave` (`rust/loopflow-model/src/durable.rs`).
  - Invalid string test literals `RepositoryId::from_raw("github.com/acme/unbound")` (`read.rs:1908`) and `RepositoryId::from_raw("github.com/acme/app")` (`ssh.rs:584`), replaced with `RepositoryId::new()`.
  - ~90 `WorkId::parse(<typed_id>.as_str())` / `WorkId::parse(&wave.to_string())` conversions across production and test files.
- **Exclusions (explicitly out of scope):**
  - The other 12 `prefixed_uuid_id!` types (`MachineId`, `MemoryId`, `OwnershipEntryId`, `MoveId`, `PullRequestId`, `LandingId`, `WorkspaceId`, `RunId`, `RunStepId`, `StopId`, `SteerOriginId`, `RentalId`) stay on `prefixed_uuid_id!`.
  - Genuine string-boundary `WorkId::parse(&str)` calls (CLI input parsing, `PlanRecord` wire validation, URL parsing, `ContextFact`, JSON test output extraction) stay intact.
  - `tests/fixtures/dto/server_schema.json`, protocol revision 63, and `swift/` are untouched.

## Passes

1. **Strict model types & `WorkSelector` cleanup (`loopflow-model`)** — Add `strict_prefixed_uuid_id!` in `rust/loopflow-model/src/id.rs`, switch `RepositoryId` and `ProjectId` onto it in `rust/loopflow-model/src/durable.rs`, simplify `ProjectId::for_wave`, add infallible `From` conversions into `WorkId` (`RepositoryId`, `ProjectId`, `WaveId`, `WorkRef`, owned and borrowed), delete `WorkSelector::id()`, add `WorkSelector::input()`, and tighten `WorkSelector::matches()`. Update `SyncScope::repository` in `rust/loopflow-model/src/plan.rs` and unit tests in `loopflow-model` + `rust/loopflow/src/id_tests.rs`. This pass immediately surfaces every `from_raw` and `selector.id()` caller at compile time.
2. **Storage SQLite decode & selector queries (`loopflow-storage`)** — Replace all `RepositoryId::from_raw`, `ProjectId::from_raw`, and manual `RepositoryId::parse` row decodes with `FromSql` (`row.get(col)?`), tighten `scope_defaults.rs` and `ancestry::select_below` / `select_exact`, bind `selector.exact_id.as_ref()` in `children::task_candidates_in`, fix the pre-migration assertion in `plan_carriers.rs::rewrite_adoption_project_ids`, and replace all `WorkId::parse(x.as_str())` conversions in `loopflow-storage` with `WorkId::from(...)`. Verify with `cargo test -p loopflow-storage --lib`.
3. **Execution, CLI, tests & schema verification (`loopflow-execution`, `loopflow`)** — Fix the remaining `from_raw` callers (`config/migrate.rs`, `tracker.rs`, `work_route.rs`, `read.rs`, `ssh.rs`), replace all remaining `WorkId::parse(x.as_str())` conversions across `loopflow-execution` and `loopflow` (including integration tests), and run focused test suites across all 4 crates (`loopflow-model`, `loopflow-storage`, `loopflow-execution` targeted modules, `loopflow` `id_tests` + `server::schema` + `dto_fixtures`).
