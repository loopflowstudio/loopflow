# Unify Rust `TaskId` into `WorkId` and Type Remaining Wire Work IDs

Task `6a74fe` · Follow-up to PR #2445 (`56770f7d16`, protocol 61).
No `swift/` UI changes; Visual Intent is not applicable.

## Outcome & demo

Rust has one Work identity type (`WorkId`), enforced at SQLite decode and across every Work/Task wire boundary, eliminating the lenient `TaskId` wrapper, ~150 same-type string round-trips, and selector lookups below Work routing. Remaining untyped wire Work ID fields (`TaskRow.id`/`parent_id`, `TaskSnapshot.task_id`, `TaskControlResult.task_id`, `TaskFileSnapshot.task_id`, `TaskRuntimeSnapshot.work_id`, `SessionBindingPreview.task_id`, and Swift `SessionWorkspace.taskId`) carry `WorkId`, and the server protocol advances to **62** (`REVISION = 62`, `MIN_REVISION = 62`).

**Headless acceptance check** (from repo root, `LF_*` unset on Cargo commands, read-only copy of live store):

```bash
# 1. TaskId is gone across code, docs, and fixtures
! grep -rnw TaskId rust swift docs tests/fixtures

# 2. No WorkId -> str -> WorkId round-trips remain outside tests
grep -rnE 'WorkId::parse\([^)]*\.as_str\(\)' rust --include='*.rs' | grep -v '/tests/'
# Verify every remaining hit converts RepositoryId, ProjectId, WaveId, or &str.

# 3. Repo rules (including protocol 62 wire-shape check) & focused tests pass
uv run python scripts/check_repo_rules.py
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model --lib id:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::children:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test dto_fixtures < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib lf::commands::work_route:: < /dev/null

# 4. Real-store parity on BOTH Machines' stores (copies only, then cleaned up).
#    Each Machine keeps its own store; strict decode must hold on the hub's too.
mkdir -p /tmp/lf-6a74fe/{laptop,mini}
sqlite3 "file:$HOME/.lf/loopflow.db?mode=ro" ".backup /tmp/lf-6a74fe/laptop/loopflow.db"
ssh -o BatchMode=yes mini-heart 'sqlite3 "file:$HOME/.lf/loopflow.db?mode=ro" ".backup /tmp/lf-6a74fe-mini.db"' \
  && scp -q mini-heart:/tmp/lf-6a74fe-mini.db /tmp/lf-6a74fe/mini/loopflow.db \
  && ssh mini-heart 'rm -f /tmp/lf-6a74fe-mini.db'
for store in laptop mini; do
  for bin in "$(command -v lf)" target/debug/lf; do   # installed lf = origin/main baseline
    LF_HOME=/tmp/lf-6a74fe/$store "$bin" machine state --json | jq '.works | length'
    LF_HOME=/tmp/lf-6a74fe/$store "$bin" work ls --json | jq 'length'
  done
done
rm -rf /tmp/lf-6a74fe   # also ends any server started for these LF_HOMEs
```

Step 4 proves nothing if a command answers from the live `~/.lf` server: confirm each read came from the copy (a deliberately renamed Work title in the copy, or `lf doctor` naming the `LF_HOME`). The baseline and branch binaries must report equal counts per store. If the baseline binary migrates the copy differently from the branch, take a fresh copy per binary. Stop any server left running for a temporary `LF_HOME` by PID.

Acceptance bar: exit 0 on every command, zero `TaskId` hits, `check_repo_rules.py` passes on protocol 62, DTO round-trip tests pass in Rust and Swift, and `machine state` / `work ls` counts on copies of the laptop's and the hub's (`mini`) stores match the installed baseline `lf`.

## Noun inventory

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `WorkId` (`loopflow-model/src/id.rs`) | **survives** | Sole Rust Work identity: strict parse/serde/`FromSql` (`bare UUID` or `repo_`/`proj_`/`task_` UUID), absorbs `WORK_CREATION_MARKER` UUIDv8 mint (`WorkId::new`) and tracker issue mapping (`WorkId::from_issue`, `WorkId::from_issue_uuid`). |
| `TaskId` (`loopflow-model/src/durable.rs`) | **deleted** | Duplicate lenient string wrapper; `tasks` already holds `repo_` rows, so it carries no invariant `WorkId` lacks. |
| `TaskId::from_raw`, `From<String>`, `#[serde(from = "String")]`, `From<Uuid>` | **deleted** | Unchecked string/UUID coercions. Replaced by strict `FromSql`, strict serde, `WorkId::parse`, and explicit `WorkId::from_issue_uuid`. |
| `WorkSelector` (`loopflow-model/src/id.rs`) | **survives** | Parses human-typed CLI/user text (short hex prefixes, `LOO-1`, names, paths) at the entry boundary only. |
| `machine::task::addressed_task` | **deleted** | All 5 callers of `machine::task` routing (`route_to`, `pinned_work_route`, `terminal_machine`, `write.rs`, test) already hold `&WorkId`. |
| `machine::task::{remote_task, task_on, remote_ownership_writer}` | **survives (reshaped)** | Take `&WorkId` instead of `selector: &str`, checking exact routable Task membership (`tasks.id = ?1 AND tasks.id <> tasks.repository_id`) instead of running selector scans. |
| `directory: Option<&Path>` on those three helpers | **deleted** | It only scopes short IDs and tracker labels to a repository; an exact `WorkId` names one row. Every production caller already passes `None` (the one `Some` is a `write.rs` test). |
| `WorkRef::Task`, `ChildRef::Task`, `ActionOwner::Task` | **survives (payload renamed only)** | Kind tags that pick a table (`tasks` / `projects` / `waves`), not an identity type. After Pass 4 the payload reads `WorkId`; the variant names stay. Collapsing the kind-tagged refs is a separate outcome (see Deferred findings). |
| `WorkSelector::id()` opaque-historical fallback | **survives (deferred)** | Once decode is strict no stored row can hold an opaque ID, so the fallback matches nothing; deleting it changes the selector query and is not needed for this outcome. |
| `work_route::terminal_machine` | **survives (reshaped)** | Takes `Option<&WorkId>` instead of `Option<&str>` (`service.rs:2595` already has `Option<WorkId>`). |
| `TaskRow.{id, parent_id}`, `TaskSnapshot.task_id`, `TaskControlResult.task_id`, `TaskFileSnapshot.task_id`, `TaskRuntimeSnapshot.work_id`, `SessionBindingPreview.task_id` | **collapsed** | Untyped `String` / `Option<String>` wire fields collapsed into `WorkId` / `Option<WorkId>` (emitted JSON bytes unchanged for valid IDs). |
| Swift `SessionWorkspace.taskId` | **collapsed** | `String?` (already wrapped via `WorkId($0).rawValue` on decode) collapsed directly into `WorkId?`. |
| `server_schema.json` `$defs.TaskId` | **deleted** | Collapsed into `#/$defs/WorkId` across all 11 schema references; regenerated via `lf server describe --json`. |
| Protocol revision `62` | **survives (bumped)** | Required by `scripts/check_repo_rules.py` (`_check_protocol_revision_bump`) because `server_schema.json` wire shape changes relative to `origin/main` (protocol 61). |

**Migration-only pieces (branch-internal, deleted before merge):**
- Temporary `pub type TaskId = WorkId;` in `loopflow-model/src/durable.rs` during Passes 1–3 so the compiler isolates decode/coercion fixes from the mechanical rename; deleted in Pass 4.

## Source of truth & affected surfaces

**Canonical identity:** `loopflow_model::id::WorkId` (`bare UUID`, `repo_<uuid>`, `proj_<uuid>`, `task_<uuid>`, all lowercase).
- **Minting:** `WorkId::new()` mints the UUIDv8 carrying `WORK_CREATION_MARKER = b"lfw\0"` (moved from `TaskId::new()`). `uuid_id!` stays v4 for `WaveId`, `TraceId`, `LfProcessId`, `TerminalId`, `AgentProcessId`, `SteerId`, `AttachmentToken`; `WorkId` implements `new()` with the creation marker (either written out or via a macro mint hook). A plain v4 UUID would round-trip through Linear/Asana as `task_<hex>` on another Machine (a different ID); pin both marked-v8 and plain-v4 behavior with unit tests.
- **Tracker admission (Linear + Asana):** `WorkId::from_issue(&str)` and `WorkId::from_issue_uuid(Uuid)` preserve identical mapping for both trackers (`sqlite/tracker_actions.rs::attach_in`, `ops/tracker.rs`, `linear/actions.rs`, `asana/actions.rs`).
- **SQLite decode (`rust/loopflow-storage/src/sqlite/`):** ~98 `TaskId::from_raw` / `parse` sites become `row.get::<_, WorkId>(n)?` / `row.get::<_, Option<WorkId>>(n)?` (using `WorkId`'s existing strict `FromSql`). Malformed stored IDs return `rusqlite::Error::FromSqlConversionFailure` — matching existing `sqlite/work_tree.rs` behavior.
  - **Probed live DB (`~/.lf/loopflow.db`, 1.0 GB, 140 tables):** 0 invalid IDs in all `tasks`/session/event/run/workspace/move/ownership/receipt/PR/summary columns, `work_moves.packet_json` (2 rows), and `task_events.kind_json` (83,643 rows). `usage_{daily,hourly}_rollups.work_id` store `""` for unattributed rows and stay `String` (never `TaskId`).
  - **Hub store (`mini`, 2,834 tasks):** a read-only shape check over SSH found 0 `tasks.id` values outside `task_` / `repo_` / `proj_` / dashed-UUID form. That check is weaker than the laptop probe (prefix shape, one column), so acceptance step 4 runs the branch binary against a copy of the hub's store before merge.
  - **Tracker ownership comments (`sqlite/task_ownership.rs::parse_marker`):** uses `serde_json::from_str::<TaskOwnershipEntry>(...).ok()`, so a malformed external comment decodes to `None` and is skipped without failing sync.
- **Routing (`work_route.rs`, `machine/task.rs`, `write.rs`, `server/service.rs`):**
  - `work_route::addressed_work(selector: &str)` stays the selector boundary: resolve via `store.resolve_task_id(selector, None)` when a local registry exists, falling back to `WorkId::parse(selector)` when absent/not local (so a bare external Linear UUID resolves to its local `task_<hex>` ID before entering exact-ID routing, while remote/unsynced `WorkId`s still pass through).
  - Below `route_to`, `pinned_work_route`, `terminal_machine`, and `write.rs` (`Runs::OnHub`): pass `&WorkId` straight to `machine::task::{remote_task, task_on, remote_ownership_writer}` (their `directory` parameter goes with the selector). Exact-ID membership checks `EXISTS(SELECT 1 FROM tasks t JOIN repository_plans w ON w.id=t.repository_id WHERE t.id=?1 AND t.id<>t.repository_id)` so repository rows continue to return `None` (handled locally) without running prefix/identifier queries.
  - Chat vs Work session launches: `SessionOpen`/`SessionAttach`/`SessionRestart`/`SessionImageSave` pass `work_id: Option<WorkId>` directly to `terminal_machine(session_id, work_id.as_ref(), machine)` — `None` falls back to `session_machine` (chat/unbound sessions), `Some(work)` routes by exact `WorkId`.
- **Wire DTOs & schema (`server_schema.json`, protocol 62):**
  - Rust DTO fields typed to `WorkId` / `Option<WorkId>` (preserving `#[serde(deserialize_with = "Option::deserialize")]` on `TaskRow.parent_id` and all existing required-nullable fields):
    - `TaskRow`: `id: WorkId`, `parent_id: Option<WorkId>` (`rust/loopflow/src/lf/commands/task_row.rs`)
    - `TaskSnapshot`: `task_id: WorkId` (`rust/loopflow-execution/src/ops/task.rs`)
    - `TaskControlResult`: `task_id: WorkId` (`rust/loopflow-execution/src/ops/task.rs`)
    - `TaskFileSnapshot`: `task_id: WorkId` (`rust/loopflow-execution/src/ops/task.rs`)
    - `TaskRuntimeSnapshot`: `work_id: WorkId` (`rust/loopflow/src/lf/commands/waves.rs`)
    - `SessionBindingPreview`: `task_id: WorkId` (`rust/loopflow-execution/src/ops/session.rs`)
    - `TrackerSyncTarget::Claim.work_id` and `RentalPlace.work_id` (`machine/wire.rs`) automatically become strict `WorkId` (now rejecting non-UUID strings with `invalid`).
  - Swift: `SessionWorkspace.taskId: WorkId?` in `swift/Loopflow/Models/SessionRecord.swift` (decodes `WorkId` directly); `TaskFileSnapshot.taskId` is already `WorkId`.
  - Protocol 62 bump: `rust/loopflow-execution/src/machine/wire.rs`, `swift/Loopflow/Services/ServerProtocol.swift`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,readiness,status}.json`, `docs/server.md`, `rust/loopflow/src/server/README.md`, `tests/fixtures/dto/server_schema.json` (regenerated), and `release/unreleased/protocol-62-work-id-unification.md`.
  - **Fixture updates required:** Probed `tests/fixtures/dto/` found 68 non-UUID placeholder task/work IDs across `task_files.json`, `task_checkout.json`, `closed_task_page.json`, `plan_board.json`, `roadmap_snapshot.json`, `task_condition_states.json`, `task_delivery_rows.json`, `child_control_activity.json` (e.g. `"task-files"`, `"ts_1111..."`, `"wave-1"`, `"issue-now"`). Update fixtures deserialized into typed Rust/Swift structs to valid `WorkId`s and sync matching assertions in `rust/loopflow/tests/dto_fixtures.rs`, `rust/loopflow/src/lf/commands/screens.rs`, and `swift/LoopflowTests/DTOFixtureTests.swift`.

## Boundaries & security

- **No SQLite migration:** Stored bytes do not change; zero schema/trigger changes.
- **Scale & recovery:** Live store is ~1.0 GB (3,072 tasks, 83,643 task events, 45,393 sessions). Real-store backup takes ~2s; always test against a disposable copy in `/tmp/lf-6a74fe` and remove it afterward. If any unforeseen row fails `FromSql`, the error names the failing conversion on that query rather than silently corrupting state.
- **Protocol compatibility:** Bumping `REVISION`/`MIN_REVISION` from 61 to 62 refuses mismatched Desktop/Mobile/CLI/server builds cleanly at handshake with `incompatible`. Two requests (`tracker.sync` claim target and `rental.place`) now reject non-ID `work_id` strings with `invalid` before touching storage.
- **Security review:** Not required (`lf security-review` skipped) — no changes to auth, secrets, credential forwarding, outbound telemetry, or install/release scripts. Strict `WorkId` parsing narrows untrusted wire input strictly relative to `TaskId`.

## What goes

- `struct TaskId` and all its impls in `rust/loopflow-model/src/durable.rs` (plus the temporary `pub type TaskId = WorkId;` alias in Pass 4).
- Every `WorkId::parse(<WorkId>.as_str())`, `TaskId::from_raw(<WorkId>.as_str())`, and `TaskId::parse(<WorkId>.as_str())` round-trip (~150 non-test sites across `loopflow-execution` and `loopflow`).
- `machine::task::addressed_task` and selector-string plumbing below `route_to`, `pinned_work_route`, `terminal_machine`, and `write.rs`.
- Lenient non-UUID `TaskId` acceptance tests and the redundant `TaskId::parse` round-trip in `rust/loopflow-storage/src/work/task/mod.rs:776`.
- `$defs.TaskId` in `tests/fixtures/dto/server_schema.json`.

**Exclusions (out of scope):**
- `RepositoryId` / `ProjectId` / `WaveId` remain lenient `prefixed_uuid_id!` types (`WorkId::parse(x.as_str())` for those stays until a separate Task makes them strict).
- Renaming `task_id` struct fields, JSON keys, or SQLite columns to `work_id`.
- `SessionRecord.taskIds: [String]` in Swift and Swift `WorkId` format validation (lenient by design).

## Passes

Land as **one coherent PR** (4 passes; Pass 4 is its own mechanical rename commit for clean review):

1. **Model & strict decode (riskiest first).** Move `WORK_CREATION_MARKER` mint (`WorkId::new`), `WorkId::from_issue`, and `WorkId::from_issue_uuid` onto `WorkId` (pinning v8-marked and plain-v4 behavior in `loopflow-model` tests). Delete `struct TaskId`, leave temporary `pub type TaskId = WorkId;` in `durable.rs`. Fix every compiler error: replace ~98 SQLite `TaskId::from_raw` decode sites with `row.get::<_, WorkId>` / `Option<WorkId>`, replace non-SQL `from_raw`/`From<String>` with strict `WorkId::parse(..)?` (never `unwrap`), and update non-UUID test literals. Run focused model/storage tests + the real-store copy check (`machine state` & `work ls`).
2. **Round-trips & exact-ID routing.** Remove all same-type `WorkId::parse(<WorkId>.as_str())` / `TaskId::parse` round-trips across `loopflow-storage`, `loopflow-execution`, and `loopflow` (verified via grep). Reshape `machine::task::{remote_task, task_on, remote_ownership_writer}` and `work_route::terminal_machine` to take `&WorkId` with exact routable-task SQL lookup (`t.id = ?1 AND t.id <> t.repository_id`); delete `addressed_task`; ensure `addressed_work` resolves local selectors (including bare Linear issue UUIDs) before falling back to `WorkId::parse`. Run `work_route` tests.
3. **Wire fields, Swift parity, fixtures & protocol 62.** Type the 6 Rust DTOs (`TaskRow`, `TaskSnapshot`, `TaskControlResult`, `TaskFileSnapshot`, `TaskRuntimeSnapshot`, `SessionBindingPreview`) to `WorkId` / `Option<WorkId>` and Swift `SessionWorkspace.taskId` to `WorkId?`. Bump protocol to **62** in Rust (`wire.rs`), Swift (`ServerProtocol.swift`), handshake fixtures, `docs/server.md`, `rust/loopflow/src/server/README.md`, and add `release/unreleased/protocol-62-work-id-unification.md`. Regenerate `tests/fixtures/dto/server_schema.json`, update affected DTO fixtures and Rust/Swift DTO tests, and run `scripts/check_repo_rules.py`, `dto_fixtures`, and Swift `DTOFixtureTests` / `ServerProtocolTests`.
4. **Delete alias & mechanical rename.** Word-boundary replace `TaskId` → `WorkId` across `rust/` (and any remaining docs/comments), clean up duplicate imports, delete `pub type TaskId = WorkId;`, and commit as its own commit. Run full acceptance check from **Outcome & demo** (and `lf tech-review` if warranted before publishing).

## Edited docs

Updated before implementation for protocol 62 and unified `WorkId` wire rules:

- `docs/server.md` — protocol 62 exact-match requirement and strict `WorkId` request validation (`creation.get`, `harness.catalog`, `tracker.sync` claim target, `rental.place`) with example error frame.
- `rust/loopflow/src/server/README.md` — revision 62 and sole `WorkId` schema contract across operations.
- `release/unreleased/protocol-62-work-id-unification.md` — protocol 62 upgrade note covering lockstep client/server updates, strict `work_id` validation on `tracker.sync` claim targets and `rental.place`, and unified `$defs.WorkId` DTO typing.

## Deferred findings

For `ship-review`; none blocks this outcome.

- **Kind-tagged refs after the rename (separate outcome, medium).** `WorkRef::{Repository, Wave, Project, Task}` (54 uses, 44 of them `Task`), `ChildRef` and `ActionOwner` still tag a kind beside the ID, while `tasks` already holds `repo_` rows and `WorkId` accepts all three prefixes. `WorkRef::Task(WorkId::parse("repo_…"))` becomes representable. The tag currently selects a table in `sqlite/durable.rs::work_table`, so removing it depends on the `waves` / `projects` tables, not on this rename.
- **`RepositoryId` / `ProjectId` strictness (separate outcome, small each).** Their `WorkId::parse(x.as_str())` conversions stay and are the only hits acceptance step 2 may leave.
- **`WorkSelector::id()` fallback (separate outcome, small).** Dead once decode is strict; removal touches `task_candidates_in`.
- **Protocol 62 is forced by a schema name, not by bytes (note).** `$defs.TaskId` and `$defs.WorkId` are both `{"type":"string"}`; `_wire_shape` keeps `$defs` names, so dropping one requires the bump. The two request fields that newly reject non-ID strings (`tracker.sync` claim target, `rental.place`) are the only behavior a 61 client could observe. Lockstep `MIN_REVISION` follows the convention of the previous 61 revisions.
- **A bare tracker issue UUID arriving as a typed wire `work_id` (note, no real case found).** Today the selector scan below `route_to` would still route it; after exact-ID routing it reads as unknown Work. Desktop and Mobile only send IDs the server gave them; the CLI resolves through `addressed_work` first.
- **`TaskId::parse` returned `DurableDataError`, `WorkId::parse` returns `IdError` (note for Pass 1).** Callers that match on the error type change with the compiler; none is a wire error code.

