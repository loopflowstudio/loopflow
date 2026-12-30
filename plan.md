# One Work ID type in Rust

Task 6a74fe. Follow-up to protocol 61 (PR #2445).

## Problem

Rust spells one identity two ways. `TaskId` (`loopflow-model/src/durable.rs:79`)
accepts any string; `WorkId` (`loopflow-model/src/id.rs:343`) accepts a bare
UUID or a `repo_`/`proj_`/`task_` UUID and nothing else. Storage hands out
`TaskId`, the Work tree and the wire want `WorkId`, so code converts back and
forth through `as_str()`, and each conversion is a fallible parse of a value
that was already an ID.

`TaskId` does not mean "this Work is a Task" either: the `tasks` table already
holds 80 `repo_` rows on the live store. The type carries no fact `WorkId`
lacks. One concept, one type: `WorkId`.

## Observations (measured at 1fb929b777)

- `TaskId` appears on 1,388 lines in 220 Rust files; 1,293 lines outside `tests/` dirs.
- Conversions outside test files in `loopflow-execution` + `loopflow`: 150
  (`WorkId::parse(x.as_str())`, `TaskId::from_raw(work.as_str())`, `TaskId::parse`).
  The brief's "~20" names only the ones below `route_to`; the real set is larger.
  Heaviest: `lf/commands/work_route.rs` (10), `ops/machine_state.rs` (10),
  `engine/steer.rs` (8), `server/service.rs`, `commands/write.rs`, `work.rs`, `waves.rs` (7 each).
- SQLite decode sites using `TaskId::from_raw(row.get::<_, String>(n)?)`: ~60 in `loopflow-storage/src/sqlite/`.
- Live store `~/.lf/loopflow.db`, read-only: every ID is already a valid `WorkId`.
  Zero rows fail in `tasks.id` (3,072), `tasks.parent_task_id`, `agent_sessions.task_id`
  (45,393 non-null), `task_events.task_id` (83,643), `runs`, `run_attempts`,
  `workspaces.work_id`, `work_local`, `work_moves`, `task_ownership`,
  `creation_receipts`, `pull_requests`, `task_summaries`. Shapes present:
  bare UUID, `task_`+32 hex, `repo_`+32 hex, all lowercase.
  Not checked: IDs inside JSON columns (`work_moves.packet_json`,
  `task_events.kind_json`) and ownership comments fetched from the tracker.
- The two types mint differently. `TaskId::new()` makes a UUIDv8 carrying the
  `lfw\0` marker so a tracker-only import recovers the same ID
  (`From<Uuid>`, `from_issue`). `WorkId::new()` makes a plain v4 and is called
  only from tests. A v4 Work ID sent to the tracker would come back as
  `task_<hex>` on another Machine: a different ID.
- Swift `WorkId` is nominal and lenient by design
  (`swift/Loopflow/Models/Contract/ContractIdentities.swift:9`). Swift
  `TaskFileSnapshot.taskId` is already `WorkId`; `SessionWorkspace.taskId` is the
  one `String?` left in `swift/Loopflow/Models`.
- `tests/fixtures/dto/server_schema.json` pins a `TaskId` definition (12 mentions).
- Two wire requests are typed `TaskId` today and so accept any string:
  `TrackerSyncTarget::Claim.work_id` and `RentalPlace.work_id`
  (`loopflow-execution/src/machine/wire.rs:258,551`).

## What to build

An **indivisible change**, one PR, built in the slices below. Splitting the
type across PRs means an alias living on main, which is the thing being deleted.

### Data structure

`WorkId` is the only Work identity. It absorbs what `TaskId` knew:

```rust
// loopflow-model/src/id.rs
impl WorkId {
    /// UUIDv8 with the creation marker, so a tracker import recovers this ID.
    pub fn new() -> Self;                 // body of today's TaskId::new
    /// The Work ID for a tracker issue: the marked UUID itself, else task_<hex>.
    pub fn from_issue(id: &str) -> Self;  // body of today's TaskId::from_issue + From<Uuid>
}
```

`uuid_id!` generates `new()` for every ID; `WorkId` needs its own, so the macro
takes the mint as a parameter or `WorkId` is written out by hand. `WaveId` and
the others keep v4.

Gone with `TaskId`: `from_raw`, `From<String>`, `#[serde(from = "String")]`,
`From<Uuid>` as a public conversion. Nothing replaces them. A string becomes a
`WorkId` in exactly three places: SQLite decode (`FromSql`, already strict),
serde decode (already strict), and `WorkId::parse` on typed-in text.

Dependent types change spelling only: `WorkRef::Task(WorkId)`,
`ActionOwner::Task`, `SteerOwner::Task`, `Task.id`, `Task.parent_task_id`,
`TaskOwnershipEntry.task_id`, `SessionWorkspace.task_id`, and so on. Field
names, JSON keys and column names stay.

### Key function shapes

- Decode: `row.get::<_, WorkId>(n)?` / `row.get::<_, Option<WorkId>>(n)?`
  replaces `TaskId::from_raw(row.get::<_, String>(n)?)`. A malformed stored ID
  is a `rusqlite` conversion error on that read. The Work tree reads
  (`sqlite/work_tree.rs:197`) already fail this way on the same rows.
- Storage and execution signatures take `&WorkId` where they took `&TaskId`.
  `work_by_id(&WorkId)` and `task(&WorkId)` then accept the same value with no
  conversion between them.
- Below `route_to` / `pinned_work_route`, pass the `&WorkId` through.
  `addressed_task(&store, work.as_str(), None)`, `task_on(work.as_str(), ..)`
  and `remote_task(work.as_str(), None)` in `work_route.rs:136-154` run a
  selector lookup on an exact ID. Each gets a by-ID path, or the selector
  function splits so the exact-ID half is callable directly. Selector parsing
  stays only where a person's text enters (`WorkSelector::parse`).

### Wire fields

Rust DTO fields become `WorkId`; emitted bytes are unchanged for every valid ID.

| DTO | Field | File |
| --- | --- | --- |
| `TaskRow` | `id`, `parent_id: Option<WorkId>` | `loopflow/src/lf/commands/task_row.rs:18` |
| `TaskSnapshot` | `task_id` | `loopflow-execution/src/ops/task.rs:210` |
| `TaskControlResult` | `task_id` | `ops/task.rs:202` |
| `TaskFileSnapshot` | `task_id` | `ops/task.rs:356` |
| `TaskRuntimeSnapshot` | `work_id` | `loopflow/src/lf/commands/waves.rs:178` |
| `SessionBindingPreview` | `task_id` | `ops/session.rs:2199` |
| Swift `SessionWorkspace` | `taskId: WorkId?` | `swift/Loopflow/Models/SessionRecord.swift:131` |

Left as strings on purpose: `issue_id`, `issue_identifier`,
`TaskSnapshot.repository_id`. They are tracker or repository identities, not
this Task's subject.

`server_schema.json` loses its `TaskId` definition; every reference points at
`WorkId`. Regenerate the fixture, do not hand-edit.

No Swift UI changes. `SessionWorkspace` call sites that read `taskId` as a
`String` take `.rawValue` or, better, compare `WorkId` to `WorkId`.

## Delete — do not maintain

- `struct TaskId` and all its impls (`durable.rs:77-164`). Survives: the
  `WORK_CREATION_MARKER` mint and the issue-to-ID rule, moved onto `WorkId`.
- Every `WorkId::parse(<WorkId>.as_str())` and `TaskId::from_raw(<WorkId>.as_str())`.
  What remains of `WorkId::parse(x.as_str())` must take a `RepositoryId`,
  `ProjectId`, `WaveId` or `&str`.
- Tests that assert lenient acceptance of non-UUID Task IDs, and the round-trip
  assertion at `loopflow-storage/src/work/task/mod.rs:777`.
- The `TaskId` schema definition in `tests/fixtures/dto/server_schema.json`.
- No `pub type TaskId = WorkId` on main. It may exist inside the branch while
  the compiler drives slice 2; the last slice removes it.

## Constraints

- No SQLite migration. Stored values are untouched.
- `WorkId::new()` must mint the marked UUIDv8 before any production code calls
  it. Pin with a test: `WorkId::from_issue(WorkId::new().as_str()) == that id`,
  and a v4 issue UUID still maps to `task_<hex>`.
- Stricter decode must not make a real store unreadable. Measured clean for
  columns; JSON blobs and tracker ownership comments are the unmeasured part
  (see Verify).
- Wire DTO rules from the style guide hold: no defaults, required-nullable keys
  via `Option::deserialize`, fixtures in `tests/fixtures/dto/`.
  `TaskRow.parent_id` keeps `deserialize_with = "Option::deserialize"`.
- One Cargo command at a time; focused tests here, suites in CI.

## Slices, riskiest first

1. **Model.** Move mint and `from_issue` onto `WorkId`, delete `struct TaskId`,
   leave `pub type TaskId = WorkId` in `durable.rs` for the branch only. Model
   tests for mint, issue mapping, serde and SQLite round-trip.
2. **Decode and strictness.** Fix what the compiler rejects: every `from_raw`,
   `From<String>`, `.into()` from `String`. SQLite sites become
   `row.get::<_, WorkId>`. Non-SQL strings get `WorkId::parse(..)?` with the
   error surfaced, never `unwrap`. Fix test literals that were never IDs.
   Then run the real-store check below; this is where the change can hurt.
3. **Round-trips and routing.** Remove the same-type parses (the compiler does
   not flag these; work from the grep). Thread `&WorkId` below `route_to` and
   replace the three selector lookups with by-ID reads.
4. **Wire fields.** The table above, Swift `SessionWorkspace`, regenerated
   schema fixture, DTO round-trip tests in Rust and Swift.
5. **Rename.** `TaskId` → `WorkId` by word-boundary replace across `rust/`,
   fix duplicate imports, delete the alias. Its own commit, nothing else in it.

## Verify

Headless, each with the expected result:

```bash
# 1. The type is gone.
grep -rnw TaskId rust swift docs tests/fixtures            # no output

# 2. No same-type round-trips survive. Read each hit: argument is not a WorkId.
grep -rnE 'WorkId::parse\([^)]*\.as_str\(\)' rust --include='*.rs' | grep -v '/tests/'

# 3. Focused tests (LF_* unset, stdin closed, one at a time).
cargo test -p loopflow-model --lib id::
cargo test -p loopflow-storage --lib sqlite::task_work::
cargo test -p loopflow-storage --lib sqlite::children::
cargo test -p loopflow --lib lf::commands::work_route::

# 4. Real store. Copy, never the live file.
mkdir -p /tmp/lf-6a74fe && sqlite3 "file:$HOME/.lf/loopflow.db?mode=ro" ".backup /tmp/lf-6a74fe/loopflow.db"
LF_HOME=/tmp/lf-6a74fe target/debug/lf machine state --json | jq '.works | length'
LF_HOME=/tmp/lf-6a74fe target/debug/lf work ls --json     | jq 'length'
```

Step 4 expects exit 0 and the same two counts from a `main` build and the
branch build against the same copy. A decode error naming an ID is the finding:
stop and record the value's shape before deciding anything. Confirm the copied
home needs nothing else (config, session token) before trusting a failure; the
exact `LF_HOME` layout was not exercised during design.

Before/after number for the PR: conversion count outside test files in
`loopflow-execution` + `loopflow` (150 now) and `TaskId` line count (1,388 → 0).

## Proposed, not decided

- **Protocol stays at 61.** No valid message changes bytes, and the protocol-61
  note is still in `release/unreleased/`. Extend
  `release/unreleased/work-id-wire-parity.md` with the newly typed fields and the
  two requests (`tracker.sync` claim, `rental.place`) that now refuse a non-ID.
  If 61 has shipped in a release by implementation time, this becomes 62.
- **One PR.** Size is past the 1,000-line signal, but about 1,400 of those lines
  are the slice-5 replace. Fallback if the diff proves unreviewable: land
  slices 1-4 with the alias, then slice 5 as a stacked Task the same day.

## Out of scope, worth a later Task

- `RepositoryId` / `ProjectId` / `WaveId` → `WorkId` still goes through
  `WorkId::parse(x.as_str())`. The prefixed IDs deserialize leniently
  (`from_raw`), so an infallible `From` would be unsound until they are strict.
- Renaming `task_id` fields, JSON keys and columns to `work_id`.
- Swift `WorkId` format validation (lenient by stated design).

Wave placement: unchanged, `flow`, under LOO-1270.
