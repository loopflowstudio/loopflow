# Plan: Expose `Work.kind` on the wire and unify Rust/Swift Work classification

## Outcome & demo

Rust computes one canonical `Work.kind` (`personal_root | repository | area | task`) from the single SQLite classification predicate shared with `planning_order.rs`, `planning_write.rs`, `work_records.rs`, and `usage_rollups.rs`, and sends it on every `Work` wire object (`work.ls`, `work.show`, `lf work ls --all --json`, `lf work show --json`) at protocol revision 50.

In Swift, `SettingsProjects.waves(under:in:)` routes through `WorkScopes` and `Work.kind` (`work.kind == .area || scopes.canScope(id)`), removing the hardcoded `work.tracker?.kind == "project"` check and hand-rolled tree grouping. Childless local Areas/Waves (e.g. `.lf/wave/release/config.yaml`), tracker Projects, and parent Tasks with open children all appear in Settings' **Waves** picker, while childless Tasks (Linear `issue`, Asana `task`, or unnamed local Tasks) stay excluded. `WorkScopes.init` uses `root.kind == .personalRoot` instead of guessing the personal root structurally, while `WorkScopes.canScope` deliberately remains open-children-driven (`work.isRepository || openChildCount(id) > 0`), preserving the settled ontology from PR #2289 (`01e266`), PR #2295, and PR #2311 (`docs/view-ontology.md`).

No `swift/` UI view files or visual surfaces change (Settings' existing `Waves` dropdown renders `[SettingsProjects.Wave]` unchanged), so no `Visual Intent` block or screenshot diff is needed.

### Headless acceptance check

```bash
# Rust contract round-trip, SQLite projection & query-plan checks, and rev-50 schema parity
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model contract_work < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage work_detail < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow server::schema < /dev/null

# Swift contract round-trip, protocol rev 50, SettingsProjects waves, and Desktop/Mobile scope parity
swift test --package-path swift --filter 'ContractFixtureTests|ConfigurationSettingsTests|WorkScopesTests|WorkScopeTests|ServerProtocolTests'

# Architecture & repo rules
uv run python scripts/check_architecture.py && uv run python scripts/check_repo_rules.py
```

And a CLI smoke check against a real store confirms `lf work ls --all --json` and `lf work show <work> --json` include `"kind"` (`"personal_root"`, `"repository"`, `"area"`, or `"task"`) on every `Work` object and lineage entry.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `WorkTreeProjection.isScope` | **deleted** (already removed in PR #2289) | Superseded by `WorkScopes.canScope` in PR #2289 (`01e266`), PR #2295, and PR #2311; not restored. |
| `SettingsProjects` custom `children` map & `work.tracker?.kind == "project"` check | **collapsed** → `WorkScopes` + `Work.kind` | Eliminates duplicate tree walk (which lacked deduplication/cycle guards) and fixes missing childless local Areas. |
| Inline SQL task/area predicates (`planning_order.rs:ORDER_MEMBER`, `planning_write.rs:TASK_PARENT`, `work_records.rs:1020,1066`, `usage_rollups.rs:885`) | **collapsed** → `work_is_task_sql` / `work_is_area_sql` in `rust/loopflow-storage/src/sqlite/work_detail.rs` | Single SQL definition alongside `WORK_COLUMNS` and `WORK_OPEN`, using `sync_channel` instead of leaving `repository_id`. |
| `WorkScopes.init` structural `personalRoot` heuristic (`roots.count == 1 && parentId == nil && !isRepository && children[id] != nil`) | **collapsed** → `root.kind == .personalRoot` | Handles an empty `My Work` root cleanly without leaking it into `topLevel`. |
| `WorkKind` (`personal_root \| repository \| area \| task`) on `Work.kind` | **survives (new)** | Canonical planning kind computed once in Rust and carried on the wire; accurately handles Linear `issue`, Asana `task`, dual-linked Work (`external_issue_id` + newer `project` link), Org Areas, and local Areas. |
| `WorkScopes.canScope` (`work.isRepository \|\| openChildCount(id) > 0`) | **survives** | Distinct structural predicate for Desktop window scoping and Mobile list drill-down (open repositories and open Work with open children, regardless of tracker kind). |
| `Work.repository: Option<Repository>` | **survives** | Carries repository metadata (`remote_url`); `is_repository()` / `isRepository` checks `kind == .repository` (invariant: matches `repository != nil`). |
| `Work.tracker: Option<TrackerBinding>` | **survives** | Carries newest active tracker link metadata for display and linking; no longer inspected in Swift to guess Wave/Area kind. |

**Migration-only pieces (protocol cutover, no SQLite migration):**
- Protocol revision bump `49 → 50` (`REVISION` / `MIN_REVISION` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`, server handshake fixtures `hello.json`, `welcome.json`, `status.json`, regenerated `tests/fixtures/dto/server_schema.json`, `docs/server.md`, `rust/loopflow/src/server/README.md`, and upgrade note `release/unreleased/work-kind-wire.md`).

## Source of truth & affected surfaces

### Canonical classification rule (Rust, SQLite `tasks` table)

Every `tasks` row is classified strictly from its own columns (`id`, `sync_channel`, `short_name`, `external_issue_id`) — zero extra joins, zero new DB columns:

1. `w.id = WorkId::PERSONAL_ROOT_ID` (`6a270ff8-8482-5c54-9ba6-23d2786d9769`) → `WorkKind::PersonalRoot` (`"personal_root"`)
2. `w.id IS w.sync_channel` → `WorkKind::Repository` (`"repository"`)
3. `w.short_name IS NOT NULL AND w.external_issue_id IS NULL` → `WorkKind::Area` (`"area"`) — covers both Org Areas under `My Work` and repository Areas/Waves (local or tracker-project-linked)
4. Otherwise (`w.short_name IS NULL OR w.external_issue_id IS NOT NULL`) → `WorkKind::Task` (`"task"`) — covers all Tasks, including Linear `issue` and Asana `task` items (both set `external_issue_id` via `work_records.rs:1377`), named Tasks with `short_name`, and dual-linked issues that also have a newer tracker `project` link (`ops/tracker.rs:334`).

### Affected consumers

- **Rust wire model:** `rust/loopflow-model/src/contract/work.rs` (`WorkKind`, `Work.kind`, `Work::is_repository()`), `rust/loopflow-model/src/contract/mod.rs` (re-export `WorkKind`), `rust/loopflow-model/src/contract/tests.rs`.
- **Rust storage:**
  - `rust/loopflow-storage/src/sqlite/work_detail.rs`: add `w.external_issue_id IS NOT NULL` to `WORK_FACETS`, compute `kind` in `WorkEntity::read`, export `work_is_task_sql` / `work_is_area_sql`, add projection test covering `personal_root`, `repository`, `area` (Org Area + repo Area), and `task` (unnamed + named issue + dual-linked issue+project).
  - `rust/loopflow-storage/src/sqlite/planning_order.rs` (`ORDER_MEMBER`), `planning_write.rs` (`TASK_PARENT`), `work_records.rs` (lines 1020, 1066), `usage_rollups.rs` (line 885): replace inline SQL predicates with `work_is_task_sql` / `work_is_area_sql`.
- **Rust protocol, schema & docs:** `rust/loopflow-execution/src/machine/wire.rs`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome,work_detail,work_tree_result}.json`, `tests/fixtures/dto/{contract_work,server_schema}.json`, `rust/loopflow/src/server/README.md`, `docs/server.md`, `release/unreleased/work-kind-wire.md`.
- **Swift wire model & protocol:** `swift/Loopflow/Models/Contract/WorkContract.swift` (`WorkKind`, required `kind` field in `CodingKeys`/`init(from:)`/`encode(to:)`, `isRepository`), `swift/Loopflow/Services/ServerProtocol.swift` (`revision = 50`, `minRevision = 50`).
- **Swift consumers:**
  - `swift/Loopflow/Models/WorkScopes.swift`: identify `personalRoot` via `root.kind == .personalRoot`; keep `canScope(_:)` as `isOpenWork(work) && (work.isRepository || openChildCount(id) > 0)`.
  - `swift/LoopflowMac/Services/SettingsProjects.swift`: implement `waves(under:in:)` using `WorkScopes(works: works)` and `work.kind == .area || scopes.canScope(id)` with `work.displayName`.
- **Swift & iOS tests:** `ContractFixtureTests.swift`, `ConfigurationSettingsTests.swift`, `WorkPortfolioTests.swift` (`PortfolioFixture`), `WorkflowStage.swift`, `WorkSearchProjectionTests.swift`, `WorkScopesTests.swift`, `swift/LoopflowiOSTests/TaskFeedTests.swift`.

### Absent & error states

- `Work.kind` is required and non-nullable on the wire (no serde default, no Swift fallback). Omitting `"kind"` or sending an unknown string fails decoding in both Rust and Swift.
- Protocol revision 50 requires an exact handshake match (`x-revision: 50`, `x-min-revision: 50`); mismatched clients/servers fail with `incompatible` rather than silently misclassifying Work.
- `WorkEntity::read` guarantees `work.kind == WorkKind::Repository` iff `work.repository.is_some()`.

## Boundaries & security

- **Query plans & latency:** Adding `w.external_issue_id IS NOT NULL` reads a column already on `tasks w` — zero extra joins, zero extra queries, and `work_detail` query-plan tests (`growing_scans.is_empty()`) must stay green.
- **Provider & launch parity:** Linear (`external_kind = 'issue'`) and Asana (`external_kind = 'task'`) both write `tasks.external_issue_id` (`work_records.rs:1377`), so both providers classify identically without client-side provider checks. Chat vs work-session launches do not alter `Work.kind` (`Work` is planning-only).
- **Security:** No auth, credentials, telemetry, outbound data, or untrusted input paths change (`lf security-review` is not needed).

## What goes

- **Deleted in the same change:**
  - `SettingsProjects.swift`'s private `Dictionary(grouping: works.filter { $0.ended == nil }, by: \.parentId)` tree builder and `work.tracker?.kind == "project"` check.
  - `WorkScopes.init`'s structural `personalRoot` guess (`root.parentId == nil && !root.isRepository && children[id] != nil`).
  - Inline duplicated SQL task/area expressions in `planning_order.rs`, `planning_write.rs`, `work_records.rs`, and `usage_rollups.rs`.
- **Exclusions:**
  - Do **not** revert `WorkScopes.canScope` to check `Work.kind` (preserves PR #2289 `01e266`, PR #2295, and PR #2311 open-children scoping).
  - Do **not** add a SQLite migration or persisted `kind` column on `tasks`.
  - Do **not** modify `swift/` UI views or `LoopflowDesign` controls.

## Passes

### Pass 1: Rust `WorkKind`, unified SQL predicates, protocol rev 50, and DTO fixtures

1. Add `WorkKind` (`PersonalRoot`, `Repository`, `Area`, `Task`) and `pub kind: WorkKind` to `rust/loopflow-model/src/contract/work.rs` (re-exported in `contract/mod.rs`), with `Work::is_repository()` checking `self.kind == WorkKind::Repository`.
2. In `rust/loopflow-storage/src/sqlite/work_detail.rs`, add `work_is_task_sql` and `work_is_area_sql`, project `kind` in `WorkEntity::read` via `w.external_issue_id IS NOT NULL`, and route `planning_order.rs`, `planning_write.rs`, `work_records.rs`, and `usage_rollups.rs` through those shared SQL helpers. Add unit tests verifying all four `WorkKind` values (including Org Areas, childless local Areas, named tracker issues, and dual-linked issue+project Work) and zero growing scans.
3. Bump `REVISION` and `MIN_REVISION` from `49` to `50` in `rust/loopflow-execution/src/machine/wire.rs`, update `contract_work.json` and `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome,work_detail,work_tree_result}.json`, regenerate `tests/fixtures/dto/server_schema.json`, update `docs/server.md` and `rust/loopflow/src/server/README.md`, and add `release/unreleased/work-kind-wire.md`.
4. Run focused Rust tests (`loopflow-model`, `loopflow-storage`, `loopflow` `server::schema` + `dto_fixtures`).

### Pass 2: Swift `WorkKind` mirror, `WorkScopes` + `SettingsProjects` routing, and tests

1. Add `WorkKind` and required `kind: WorkKind` to `swift/Loopflow/Models/Contract/WorkContract.swift` (with `isRepository` checking `kind == .repository`) and bump `ServerProtocol.revision` / `minRevision` to `50`.
2. Update `swift/Loopflow/Models/WorkScopes.swift` so `personalRoot` checks `root.kind == .personalRoot` (handling an empty `My Work` root cleanly) while keeping `canScope` strictly open-children-driven (`work.isRepository || openChildCount(id) > 0`).
3. Rewrite `SettingsProjects.waves(under:in:)` in `swift/LoopflowMac/Services/SettingsProjects.swift` to walk `WorkScopes(works: works)` and include open Work where `work.kind == .area || scopes.canScope(id)` using `work.displayName`.
4. Update Swift/iOS test builders (`ConfigurationSettingsTests.swift`, `ContractFixtureTests.swift`, `WorkPortfolioTests.swift`, `WorkflowStage.swift`, `WorkSearchProjectionTests.swift`, `WorkScopesTests.swift`, `TaskFeedTests.swift`) and add assertions for childless local Areas, parent Tasks with open children, empty `My Work` root, and strict missing/unknown `kind` rejection.
5. Run focused Swift tests (`ContractFixtureTests`, `ConfigurationSettingsTests`, `WorkScopesTests`, `WorkScopeTests`, `ServerProtocolTests`), `scripts/check_architecture.py`, and `scripts/check_repo_rules.py`.
