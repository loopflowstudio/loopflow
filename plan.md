# Plan: Expose `Work.kind` on the wire and unify Rust/Swift Work classification

## Outcome & demo

Rust computes one canonical `Work.kind` (`personal_root | repository | area | task`) from one SQL `CASE` expression (`work_kind_sql`) that is also the only predicate used by `planning_order.rs`, `planning_write.rs`, `work_records.rs`, and `usage_rollups.rs`, and sends it on every `Work` wire object (`work.ls`, `work.show`, `lf work ls --all --json`, `lf work show --json`) at protocol revision 50.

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
| Inline SQL task/area predicates (`planning_order.rs:ORDER_MEMBER`, `planning_write.rs:TASK_PARENT`, `work_records.rs:1020,1066`, `usage_rollups.rs:885`) | **collapsed** → `work_kind_sql(alias)` in `rust/loopflow-storage/src/sqlite/work_detail.rs` | One `CASE` returning the four wire strings. `WORK_FACETS` selects it, `WorkEntity::read` parses it, and the four sites compare it to `'task'` / `'area'`. No second Rust-side rule, no boolean helper pair. Reads `sync_channel` instead of leaving `repository_id`. |
| `work_is_task_sql` / `work_is_area_sql` + Rust recompute of `kind` from facets in `WorkEntity::read` | **deleted before built** (concept review) | Two SQL booleans plus a Rust `if` chain would be three statements of the rule this Task exists to state once. |
| `WorkScopes.init` structural `personalRoot` heuristic (`roots.count == 1 && parentId == nil && !isRepository && children[id] != nil`) | **collapsed** → `root.kind == .personalRoot` | Handles an empty `My Work` root cleanly without leaking it into `topLevel`. |
| `WorkKind` (`personal_root \| repository \| area \| task`) on `Work.kind` | **survives (new)** | Canonical planning kind computed once in Rust and carried on the wire; accurately handles Linear `issue`, Asana `task`, dual-linked Work (`external_issue_id` + newer `project` link), Org Areas, and local Areas. |
| `WorkScopes.canScope` (`work.isRepository \|\| openChildCount(id) > 0`) | **survives** | Distinct structural predicate for Desktop window scoping and Mobile list drill-down (open repositories and open Work with open children, regardless of tracker kind). |
| `Work.repository: Option<Repository>` | **survives** | Carries repository metadata (`remote_url`). Storage derives it from `kind` (`(kind == Repository).then_some(..)`), so the server cannot send the two disagreeing; `is_repository()` / `isRepository` read `kind`. Folding the payload into `kind` is a deferred finding. |
| `Work.tracker: Option<TrackerBinding>` | **survives** | Carries newest active tracker link metadata for display and linking; no longer inspected in Swift to guess Wave/Area kind. |

**Migration-only pieces (protocol cutover, no SQLite migration):**
- Protocol revision bump `49 → 50` (`REVISION` / `MIN_REVISION` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`, server handshake fixtures `hello.json`, `welcome.json`, `status.json`, regenerated `tests/fixtures/dto/server_schema.json`, `docs/server.md`, `rust/loopflow/src/server/README.md`, and upgrade note `release/unreleased/work-kind-wire.md`).

## Source of truth & affected surfaces

### Canonical classification rule (Rust, SQLite `tasks` table)

Every `tasks` row is classified strictly from its own columns (`id`, `sync_channel`, `short_name`, `external_issue_id`) — zero extra joins, zero new DB columns. The four arms below are one SQL `CASE` in this order (`work_kind_sql(alias)`); nothing else restates them:

1. `w.id = WorkId::PERSONAL_ROOT_ID` (`6a270ff8-8482-5c54-9ba6-23d2786d9769`) → `WorkKind::PersonalRoot` (`"personal_root"`)
2. `w.id IS w.sync_channel` → `WorkKind::Repository` (`"repository"`)
3. `w.short_name IS NOT NULL AND w.external_issue_id IS NULL` → `WorkKind::Area` (`"area"`) — covers both Org Areas under `My Work` and repository Areas/Waves (local or tracker-project-linked)
4. Otherwise (`w.short_name IS NULL OR w.external_issue_id IS NOT NULL`) → `WorkKind::Task` (`"task"`) — covers all Tasks, including Linear `issue` and Asana `task` items (both set `external_issue_id` via `work_records.rs:1377`), named Tasks with `short_name`, and dual-linked issues that also have a newer tracker `project` link (`ops/tracker.rs:334`).

**NULL rows decide the arm order.** `My Work` has `repository_id` and `sync_channel` both NULL (one row on the live store; the two columns are equal on all 2,743 rows, so the column swap itself changes nothing). Today `t.id<>t.repository_id` evaluates to NULL there and silently keeps `My Work` out of order members and usage ranking. A bare `NOT (t.id IS t.sync_channel)` would admit it as an unnamed Task. Arm 1 runs first, so `work_kind_sql(t)='task'` keeps it out. A missing `LEFT JOIN` parent (`id` NULL) lands in arm 2 and is therefore not a Task parent, as today.

**Named issues.** Work with both `short_name` and `external_issue_id` is `task` here, while `nearest_area`, `named_address`, and memory `owner_kind` (`work_records.rs:1456`) treat any named Work as an area. The live store has zero such rows; see `## Deferred findings`.

### Affected consumers

- **Rust wire model:** `rust/loopflow-model/src/contract/work.rs` (`WorkKind`, `Work.kind`, `Work::is_repository()`), `rust/loopflow-model/src/contract/mod.rs` (re-export `WorkKind`), `rust/loopflow-model/src/contract/tests.rs`.
- **Rust storage:**
  - `rust/loopflow-storage/src/sqlite/work_detail.rs`: add `pub(super) fn work_kind_sql(alias)`; `WORK_FACETS` selects it in place of `w.id IS w.sync_channel`; `WorkEntity::read` parses the string into `WorkKind` (an unknown string is `StoreError::InvalidData`) and derives `repository` from it; add projection test covering `personal_root`, `repository`, `area` (Org Area + repo Area), and `task` (unnamed + named issue + dual-linked issue+project).
  - `rust/loopflow-storage/src/sqlite/planning_order.rs` (`ORDER_MEMBER`), `planning_write.rs` (`TASK_PARENT`), `work_records.rs` (lines 1020, 1066), `usage_rollups.rs` (line 885): replace inline SQL predicates with `work_kind_sql(..)='task'` / `='area'`.
- **Glossary:** `docs/glossary.md` Area row gains the clause that Work linked as a tracker issue stays a Task even when named, so the doc and `kind` agree.
- **Rust protocol, schema & docs:** `rust/loopflow-execution/src/machine/wire.rs`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome,work_detail,work_tree_result}.json`, `tests/fixtures/dto/{contract_work,server_schema}.json`, `rust/loopflow/src/server/README.md`, `docs/server.md`, `release/unreleased/work-kind-wire.md`.
- **Swift wire model & protocol:** `swift/Loopflow/Models/Contract/WorkContract.swift` (`WorkKind`, required `kind` field in `CodingKeys`/`init(from:)`/`encode(to:)`, `isRepository`), `swift/Loopflow/Services/ServerProtocol.swift` (`revision = 50`, `minRevision = 50`).
- **Swift consumers:**
  - `swift/Loopflow/Models/WorkScopes.swift`: `personalRoot = roots.first { kind == .personalRoot }` and `topLevel` is `roots` with that root replaced by its children (empty when it has none), so `My Work` never becomes a row, whether it is empty or shares the list with another root; keep `canScope(_:)` as `isOpenWork(work) && (work.isRepository || openChildCount(id) > 0)`.
  - `swift/LoopflowMac/Services/SettingsProjects.swift`: implement `waves(under:in:)` by recursing over `WorkScopes(works: works).children` from the repository, stopping at ended Work (as today, nothing under an ended parent is offered), and including Work where `work.kind == .area || scopes.canScope(id)`. Names stay the slash-joined path of `displayName` (`product/mobile`).
- **Swift & iOS tests:** `ContractFixtureTests.swift`, `ConfigurationSettingsTests.swift`, `WorkPortfolioTests.swift` (`PortfolioFixture`), `WorkflowStage.swift`, `WorkSearchProjectionTests.swift`, `WorkScopesTests.swift`, `swift/LoopflowiOSTests/TaskFeedTests.swift`.

### Absent & error states

- `Work.kind` is required and non-nullable on the wire (no serde default, no Swift fallback). Omitting `"kind"` or sending an unknown string fails decoding in both Rust and Swift.
- Protocol revision 50 requires an exact handshake match (`x-revision: 50`, `x-min-revision: 50`); mismatched clients/servers fail with `incompatible` rather than silently misclassifying Work.
- Storage builds `repository` from `kind`, so `kind == Repository` iff `repository.is_some()` holds by construction rather than by a guard.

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
2. In `rust/loopflow-storage/src/sqlite/work_detail.rs`, add `work_kind_sql(alias)` (one `CASE`, arms in the order above), select it in `WORK_FACETS`, parse it in `WorkEntity::read`, and route `planning_order.rs`, `planning_write.rs`, `work_records.rs`, and `usage_rollups.rs` through `work_kind_sql(..)='task'` / `='area'`. Add unit tests verifying all four `WorkKind` values (including Org Areas, childless local Areas, named tracker issues, and dual-linked issue+project Work), that `My Work` (NULL `sync_channel`) is neither an order member nor in the usage ranking, and zero growing scans.
3. Bump `REVISION` and `MIN_REVISION` from `49` to `50` in `rust/loopflow-execution/src/machine/wire.rs`, update `contract_work.json` and `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome,work_detail,work_tree_result}.json`, and regenerate `tests/fixtures/dto/server_schema.json`. (Docs and upgrade note already written in `write-docs`; verify alignment after schema generation.)
4. Run focused Rust tests (`loopflow-model`, `loopflow-storage`, `loopflow` `server::schema` + `dto_fixtures`).

## Docs updated (`write-docs`)

- `docs/glossary.md`
- `docs/work.md`
- `docs/server.md`
- `docs/surfaces.md`
- `rust/loopflow/src/server/README.md`
- `release/unreleased/work-kind-wire.md`

### Pass 2: Swift `WorkKind` mirror, `WorkScopes` + `SettingsProjects` routing, and tests

1. Add `WorkKind` and required `kind: WorkKind` to `swift/Loopflow/Models/Contract/WorkContract.swift` (with `isRepository` checking `kind == .repository`) and bump `ServerProtocol.revision` / `minRevision` to `50`.
2. Update `swift/Loopflow/Models/WorkScopes.swift` so `personalRoot` is the root whose `kind == .personalRoot` and `topLevel` swaps that root for its children (an empty `My Work`, or `My Work` beside an orphan root, never shows as a row) while keeping `canScope` strictly open-children-driven (`work.isRepository || openChildCount(id) > 0`).
3. Rewrite `SettingsProjects.waves(under:in:)` in `swift/LoopflowMac/Services/SettingsProjects.swift` to recurse over `WorkScopes(works: works).children`, stop at ended Work, and include Work where `work.kind == .area || scopes.canScope(id)`, named by the slash-joined `displayName` path.
4. Update Swift/iOS test builders (`ConfigurationSettingsTests.swift`, `ContractFixtureTests.swift`, `WorkPortfolioTests.swift`, `WorkflowStage.swift`, `WorkSearchProjectionTests.swift`, `WorkScopesTests.swift`, `TaskFeedTests.swift`) and add assertions for childless local Areas, parent Tasks with open children, empty `My Work` root, and strict missing/unknown `kind` rejection.
5. Run focused Swift tests (`ContractFixtureTests`, `ConfigurationSettingsTests`, `WorkScopesTests`, `WorkScopeTests`, `ServerProtocolTests`), `scripts/check_architecture.py`, and `scripts/check_repo_rules.py`.

## Review targets

Set by the plan-stage concept review; the built review checks each against the diff.

1. The classification rule is written once. `grep -n "short_name IS NULL OR\|short_name IS NOT NULL AND .*external_issue_id IS NULL" rust/loopflow-storage/src/sqlite/{planning_order,planning_write,work_records,usage_rollups}.rs` finds nothing at the four routed sites, `work_detail.rs` holds one `CASE`, and `WorkEntity::read` contains no `short_name` / `external_issue_id` branching.
2. `My Work` reads as `personal_root`, and a storage test shows it is not an order member and not in the usage ranking after the move off `repository_id`.
3. Swift never infers kind: `grep -rn 'tracker?.kind == "project"' swift` is empty, and `WorkScopes.init` has no `!root.isRepository, let projects = children[id]` guess.
4. `SettingsProjects.waves` offers a childless local Area and a parent Task with an open child, omits a childless Task, and offers nothing beneath an ended parent.
5. Decoding a `Work` without `kind`, or with an unknown `kind`, fails in Rust and in Swift.

## Deferred findings

For `ship-review`. None blocks this outcome.

- **`kind` and `repository` are one fact in two wire fields.** `kind: repository` and `repository: {remote_url}` must agree; the server now cannot disagree with itself, but a hand-built fixture can. One field would carry it (`remote_url` on `Work`, or a payload on the kind). Separate outcome: about 32 non-test call sites read `repository` / `is_repository()`, plus another wire revision.
- **Named issue (`short_name` + `external_issue_id`) is classified two ways in Rust.** `kind`, `ORDER_MEMBER`, `TASK_PARENT`: Task. `nearest_area`, `work_tree.rs:named_address`, `work_records.rs:1456` (`owner_kind` → `"wave"`), `scope_defaults.rs`: area. `children.rs:TASK_VISIBLE` (`short_name IS NULL`) hides it from Task lists while `ORDER_MEMBER` ranks it. Zero rows on the live store (33 named, none issue-linked; `ops/tracker.rs:334` can create one). Note only until a real row exists; then route these sites through `work_kind_sql` as a separate outcome.
- **Three more classifiers stay inline:** `work_tree.rs:named_address` (still reads leaving `repository_id`), `work_records.rs:1456`, `execution/config.rs:945`. Each is repository / `My Work` / named and could read `work_kind_sql` or `Work.kind`. Separate outcome, small; LOO-1279 will touch the `repository_id` ones anyway.
- **Settings lists parent Tasks under the heading "Waves".** The live store has 59 open unnamed parents with open children against 33 named Areas, so the section is mostly parent Tasks named by slash-joined titles. This is existing behaviour and matches the settled scope rule (any open Work with open children); the heading and the long names are a Settings copy/design question, not a `kind` question. Challenge to recorded direction, not acted on.
- **Wire cost vs. use.** After PR #2289 the only Swift readers of `kind` are `personalRoot` detection and the Settings `.area` test. Both could be met without a wire field (`shortName != nil`, a mirrored root ID constant). The field stays because the Task brief asks for it and shared predicates travel on the wire; revision bumps are routine (49 so far, `MIN_REVISION == REVISION`).
