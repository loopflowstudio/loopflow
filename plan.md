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
| `strict_prefixed_uuid_id!` | collapsed into `prefixed_uuid_id!` (concept review) | One macro, strict by default: `parse`-only construction, strict `Deserialize`, `ToSql`/`FromSql`, `Ord`, `From<T> for String`. The 12 out-of-scope types (`MachineId`, `RunId`, `WorkspaceId`, etc.) call it with a trailing `lenient` token, which is the only arm that emits `from_raw` and the wrapping `Deserialize`. A second macro would duplicate the shared body and leave no mark on which types are still loose; with the token, `grep lenient` is the remaining debt and each later tightening deletes one word. |
| `RepositoryId::from_raw` | deleted | Replaced by `RepositoryId::FromSql` on SQLite reads, `RepositoryId::parse` on string boundaries, `WorkRow.repository_id` in `work_route.rs`, and `RepositoryId::new()` in unit test fixtures. |
| `ProjectId::from_raw` | deleted | Replaced by `ProjectId::FromSql` on SQLite reads and `ProjectId::parse` at string boundaries (`tracker.rs`). |
| `WorkSelector::id()` | deleted | Dead opaque-historical ID fallback; `tasks.id` already decodes strictly as `WorkId`. Exact lookups use `selector.exact_id: Option<WorkId>`; error messages use `selector.input`. |
| `WorkSelector::input()` | deleted before it exists (concept review) | Make the existing `input: &'a str` field `pub` like its four sibling fields. Error messages quote `selector.input`: what was typed, never a re-canonicalized ID. |

**Migration-only pieces:** None — no SQLite schema or migration changes. `rewrite_adoption_project_ids.sql` already rewrites legacy `project_adoption_*` rows before any migrated store opens.

## Source of truth & affected surfaces

- **Canonical types (`rust/loopflow-model/src/id.rs`, `rust/loopflow-model/src/durable.rs`):**
  - `RepositoryId`: lowercase `repo_<uuid>` (validated via `Uuid::parse_str`).
  - `ProjectId`: lowercase `proj_<uuid>` (validated via `Uuid::parse_str`).
  - `WaveId`: lowercase `<uuid>` (already `uuid_id!(WaveId)`).
  - `WorkId`: lowercase `<uuid>` or `{repo_,proj_,task_}<uuid>`. Because `RepositoryId`, `ProjectId`, and `WaveId` are strict subsets of `WorkId` with identical canonicalization, `From<T>` / `From<&T> for WorkId` construct `WorkId` directly with zero re-parsing. The impls live in `id.rs` beside `WorkId::to_repository_id`, where `WorkId`'s private field is in reach, so no extra constructor is added.
- **Wire & JSON Schema surface:**
  - The strict arm of `prefixed_uuid_id!` retains `#[serde(transparent)]`, so schema types and properties stay unchanged, protocol revision stays at 63, and no Swift changes are needed.
  - Deserializing a malformed `RepositoryId` (e.g., in `memory.*`, `repo.path`, `repositories.set` `relocate`, `repo.checkout`, `plan.tracker`, `rental.place`, `peer_*` frames, `RepositoryIdentity`, `RepositoryUsage`, `WorkRef::Repository`) or `ProjectId` (e.g., in `WorkRef::Project`) now fails with a serde error (`invalid` at the server wire boundary) instead of silently wrapping arbitrary strings.
  - **Fixture & schema example update (found while writing docs):** `rust/loopflow-execution/tests/fixtures/dto/server/repo_path.json` currently sends `"id":"id"`, which is embedded as `repo.path`'s example in `tests/fixtures/dto/server_schema.json` (`examples[0].id`). Once `RepositoryId` rejects non-`repo_<uuid>` strings, Pass 3 must update `repo_path.json` to a valid `repo_<uuid>` and refresh that example in `tests/fixtures/dto/server_schema.json`.
- **Docs updated (`write-docs`):**
  - `docs/server.md` — documents strict `repo_<uuid>` wire decoding and `invalid` rejection for `RepositoryId` fields alongside `WorkId`.
  - `rust/loopflow/src/server/README.md` — notes strict `repo_<uuid>` decode validation on wire `RepositoryId` fields.
  - No CLI or `docs/work.md` changes: CLI commands already parse `RepositoryId` strictly, `ProjectId`/`WaveId` tightening is internal, and `WorkSelector::id()` was already unreachable because `tasks.id` decodes strictly as `WorkId`.
- **SQLite decode surface (`rust/loopflow-storage`):**
  - `RepositoryId` and `ProjectId` implement `rusqlite::ToSql` and strict `rusqlite::types::FromSql`, matching `WorkId` and `WaveId`.
  - Malformed persisted IDs fail immediately at row decode (`FromSqlConversionFailure` -> `StoreError::Sqlite`), rather than leaking unvalidated strings or requiring manual `parse()` wrappers.
  - `ancestry::select_exact` takes `&WorkId` and is skipped when `selector.exact_id` is `None`.
  - `children::task_candidates_in` binds `selector.exact_id.as_ref()` (`Option<&WorkId>` -> SQL `NULL` when absent) for `?1`, so `WHERE id=?1` and `t.id=?1` match only valid `WorkId`s.
  - `ancestry::select_below` takes `parent: WorkId` instead of `&str`, and `scope_defaults.rs` carries typed `Option<WaveId>` / `Option<RepositoryId>` / `Option<&ProjectId>` instead of string round-trips.
- **CLI & execution consumers (`rust/loopflow-execution`, `rust/loopflow`):**
  - `work_route.rs:514`: uses `work.repository_id` directly (`if let Some(repository) = work.repository_id`) instead of `RepositoryId::from_raw(work.id.to_string())`.
  - `config/migrate.rs:106`: `let Ok(repository) = RepositoryId::parse(id) else { return recover() };`. This function's contract is that an unplaceable legacy `scope_settings` row lands in `settings-recovery.yaml`; `?` would abort the whole settings export for one old-shaped repository id and strand every other row. (The neighbouring `WaveId::parse(id)?` already aborts; see Deferred findings.)
  - `tracker.rs:556`: parses `id` with `ProjectId::parse(id)?` (matching `WorkId::parse` / `WaveId::parse` directly above it).
  - `ops/task/remote.rs:97`: `selector.matches(...)` continues working without `selector.id()` because `WorkSelector::matches` checks `exact_id`, `external_id`, and `external_identifier`.
  - ~90 `WorkId::parse(x.as_str())` conversions across `loopflow-model`, `loopflow-storage`, `loopflow-execution`, and `loopflow` (production + tests) collapse to `WorkId::from(x)` / `WorkId::from(&x)` / `.into()`.

## Boundaries & security

- **Pre-migration test hazard (verified):** `rust/loopflow-storage/src/sqlite/plan_carriers.rs::rewrite_adoption_project_ids` intentionally opens a fixture frozen *before* `rewrite_adoption_project_ids.sql` runs, while `projects.id` still holds legacy `project_adoption_*` strings, and currently calls `held_wave_project_in(&conn, wave)` before upgrading. Update that pre-migration assertion to query `projects` as raw `String` before `upgrade_from_migration`, and keep `held_wave_project_in` for the post-migration assertion.
- **Query plan invariant:** `query_plans.rs` exercises `resolve_task_id` (`task_candidates_in`). Binding `Option<&WorkId>` (`None` -> SQL `NULL`) for `?1` keeps the `PRIMARY KEY` seek on `tasks(id)` intact; verify `cargo test -p loopflow-storage --lib query_plans::` passes.
- **Columns whose name is not their type (checked against the live store, read-only, 2026-12-30):** every column and stored JSON value that the code decodes as `RepositoryId` or `ProjectId` already conforms (`tasks.repository_id` 2852 rows, `tasks.project_id`, `projects.id` 31, `repository_plans.id` 16, `workspaces.repo_id` 358, `work_links.repo_id` 2129, `task_creation_intents`, `steers`, `tracker_actions`, `creation_receipts.result` JSON; zero rejects, same in the on-disk backup store). Three columns must stay untyped strings:
  - `plan_outgoing.repository_id` / `plan_received.repository_id` hold a sync channel `WorkId`. The live store has a `plan_received` row holding the personal root (bare UUID). Keep binding `SyncScope::channel_id()`; never decode as `RepositoryId`.
  - `tracker_items.project_id` / `pm_items.project_id` hold Linear project UUIDs (1288 of 1371 live rows are hyphenated UUIDs with no `proj_`). They are tracker ids, not `ProjectId`.
  - The personal root's own `tasks.repository_id` is `NULL` (one live row). Any read touched in pass 2 that can reach it decodes `Option<RepositoryId>` (`work_placement_scope` today reads it as `String`).
- **No security-review trigger:** Pure Rust internal type tightening; no auth, secret handling, outbound data, credential forwarding, or new wire endpoints change.

## What goes

- **Deleted symbols:**
  - `RepositoryId::from_raw` and `ProjectId::from_raw` (strict is the default arm of `prefixed_uuid_id!`; only `lenient` callers keep `from_raw`).
  - The always-true `own.is_some()` guard and `strip_prefix` fallback in `ProjectId::made_as`, dead for the same reason as the `for_wave` fallback.
  - `WorkSelector::id()` in `rust/loopflow-model/src/id.rs`.
  - Dead UUIDv5 fallback branch in `ProjectId::for_wave` (`rust/loopflow-model/src/durable.rs`).
  - Invalid string test literals `RepositoryId::from_raw("github.com/acme/unbound")` (`read.rs:1908`) and `RepositoryId::from_raw("github.com/acme/app")` (`ssh.rs:584`), replaced with `RepositoryId::new()`. Fixtures that need a fixed ID (`plan_carriers.rs:1641`) use `RepositoryId::parse("repo_1111…").unwrap()`.
  - ~90 `WorkId::parse(<typed_id>.as_str())` / `WorkId::parse(&wave.to_string())` conversions across production and test files.
- **Exclusions (explicitly out of scope):**
  - The other 12 `prefixed_uuid_id!` types (`MachineId`, `MemoryId`, `OwnershipEntryId`, `MoveId`, `PullRequestId`, `LandingId`, `WorkspaceId`, `RunId`, `RunStepId`, `StopId`, `SteerOriginId`, `RentalId`) stay lenient: each gains the `lenient` token at its `prefixed_uuid_id!` call and nothing else changes for them.
  - Genuine string-boundary `WorkId::parse(&str)` calls (CLI input parsing, `PlanRecord` wire validation, URL parsing, `ContextFact`, JSON test output extraction) stay intact.
  - Protocol revision 63, schema types/properties in `tests/fixtures/dto/server_schema.json`, and `swift/` are untouched (only the `repo.path` example value from `repo_path.json` updates).

## Passes

1. **Strict model types & `WorkSelector` cleanup (`loopflow-model`)** — Give `prefixed_uuid_id!` in `rust/loopflow-model/src/id.rs` a strict default arm and a `lenient` arm over one shared body, add `lenient` to the 12 out-of-scope calls so `RepositoryId` and `ProjectId` in `rust/loopflow-model/src/durable.rs` become strict by doing nothing, simplify `ProjectId::for_wave` and `ProjectId::made_as`, add infallible `From` conversions into `WorkId` (`RepositoryId`, `ProjectId`, `WaveId`, `WorkRef`, owned and borrowed), delete `WorkSelector::id()`, make `WorkSelector.input` `pub`, and tighten `WorkSelector::matches()`. Update `SyncScope::repository` in `rust/loopflow-model/src/plan.rs` and unit tests in `loopflow-model` + `rust/loopflow/src/id_tests.rs`. This pass immediately surfaces every `from_raw` and `selector.id()` caller at compile time.
2. **Storage SQLite decode & selector queries (`loopflow-storage`)** — Replace all `RepositoryId::from_raw`, `ProjectId::from_raw`, and manual `RepositoryId::parse` row decodes with `FromSql` (`row.get(col)?`), tighten `scope_defaults.rs` and `ancestry::select_below` / `select_exact`, bind `selector.exact_id.as_ref()` in `children::task_candidates_in`, fix the pre-migration assertion in `plan_carriers.rs::rewrite_adoption_project_ids`, and replace all `WorkId::parse(x.as_str())` conversions in `loopflow-storage` with `WorkId::from(...)`. Verify with `cargo test -p loopflow-storage --lib`.
3. **Execution, CLI, tests & schema verification (`loopflow-execution`, `loopflow`)** — Fix the remaining `from_raw` callers (`config/migrate.rs`, `tracker.rs`, `work_route.rs`, `read.rs`, `ssh.rs`), update `rust/loopflow-execution/tests/fixtures/dto/server/repo_path.json` from `"id":"id"` to a valid `repo_<uuid>` (and refresh its embedded example in `tests/fixtures/dto/server_schema.json`), replace all remaining `WorkId::parse(x.as_str())` conversions across `loopflow-execution` and `loopflow` (including integration tests), and run focused test suites across all 4 crates (`loopflow-model`, `loopflow-storage`, `loopflow-execution` targeted modules, `loopflow` `id_tests` + `server::schema` + `dto_fixtures`).

## Deferred findings

For `ship-review`; none block this Task.

- **Two spellings of one UUID are two IDs (note).** `parse` lowercases but keeps the caller's punctuation, so `repo_30115cfb…` and `repo_30115cfb-3a8e-…` both validate and compare unequal, in `RepositoryId`, `ProjectId` and `WorkId` alike. The live store holds only the simple form for `repo_`/`proj_`. Because the rule is identical on both sides, `From<RepositoryId> for WorkId` stays exact. Canonicalizing punctuation is a separate outcome with a store rewrite.
- **`config/migrate.rs` aborts on a non-UUID legacy Wave scope (pre-existing).** `WaveId::parse(id)?` sits beside the repository arm fixed here; the same one-line `recover()` applies. Fix here if the diff is already open on that match, else separate.
- **The 12 `lenient` IDs (separate outcome).** Each needs the same live-store scan done here before losing its token; `MachineId::from_raw("peer")` in tests shows at least one has non-UUID spellings in use.
- **`plan_outgoing.repository_id` / `plan_received.repository_id` are channel ids (separate outcome, staged migration).** A rename to `channel_id` would stop the next reader from typing them as `RepositoryId`.
