# LOO-1187: One Work identity on the wire and one plan carrier, through your own hub Machine

Lock the boundary later multi-Machine and hosted-hub work builds on: one wire identity (`WorkId` / `WorkRef`) for any piece of Work, one versioned hub carrier interface (`plan.apply` / `plan.changes`) owned exclusively by the Machine server, and a wire-types reference covering the three planes (plan records, run receipts, live execution).

## User-visible outcome

- **Two Machines with a hub (`lf machine hub <machine>`):** Waves, Projects, Tasks, comments, and memory notes created or edited on either Machine appear on the other through the hub alone. No `refs/loopflow/plan/*` Git refs are pushed or fetched.
- **Hub-ordered edits:** When the same memory note (or any plan field) is edited on both Machines, both converge to the hub's arrival order—never wall-clock comparison or client-side merging. Disjoint fields edited offline on the same record (e.g., title on laptop, description on hub) both survive.
- **Offline resilience:** Stopping the hub leaves local CLI commands, agent launches, and Graph runs unaffected with zero hub wait or failure. Unsent changes stay durably recorded in SQLite, show in `lf repo tracker`, and drain automatically from the Machine server once the hub returns.
- **Explicit protocol mismatch:** If a spoke and hub speak different plan protocol versions, the exchange fails with an error naming which side to upgrade (`upgrade the hub` or `upgrade this Machine`).
- **One Work identity:** `lf memory list --json` and `lf memory show --json` emit `WorkRef` (`{"kind": "repository"|"wave"|"task", "id": "..."}`) instead of `MemoryOwner` (`{"owner_kind": ..., "owner_id": ...}`).
- **One carrier status:** `lf repo tracker` shows `Hub <machine>.` (with unsent count, errors, or not-taken reason) when a hub is named, or `Plan: this Machine.` without one. Linear and Asana trackers keep working alongside a hub (carrying Waves and work memory through the hub while the tracker owns Tasks and Projects).

## Demo and acceptance check

Start two Machine servers (`mini` as hub, `laptop` naming `mini` as hub via `lf machine hub mini`), each holding a clone bound to the same `RepositoryId` (`lf config repo --bind <id>`) with an `origin` bare remote:

```bash
# 1. Create a Wave, Task, and memory note on laptop; verify on hub without any Git plan refs
lf wave create sync-demo
lf task create --wave sync-demo "Ship carrier boundary"
lf memory add --wave sync-demo "Initial note"
lf memory sync                                  # delegates to laptop's Machine server
git --git-dir=<origin.git> for-each-ref refs/loopflow/plan   # empty

# 2. Stop hub; edit the same note on both Machines (with skewed wall clocks) and run local work
#    - on hub (stopped from network): lf memory edit <mem> "Hub edit"
#    - on laptop (hub unreachable):   lf memory edit <mem> "Laptop edit"
#                                     lf task create --wave sync-demo "Offline task"
#                                     lf repo tracker   # shows Hub mini, failing since ..., 2 unsent
#    - local writes and launches succeed immediately without waiting on the hub

# 3. Restart hub; wait for laptop's Machine server retry (or run `lf memory sync`)
#    - hub orders "Laptop edit" after "Hub edit"; both Machines read "Laptop edit"
#    - "Offline task" appears on hub; `lf repo tracker` reports `Hub mini.` (0 unsent)
#    - reverse order: edit on hub after laptop synced -> laptop takes hub's edit even if
#      laptop's wall clock is ahead of hub's
#    - Git remote still has zero refs under refs/loopflow/plan/
```

Automated headless acceptance test: `cargo test -p loopflow --test machine_commands the_later_change_shows_on_both_machines_through_the_hub` (exercising two real `lf server run` processes over `ssh ... lf server connect`, plus unit tests for protocol version mismatch, skewed-clock hub ordering, disjoint-field edits, and lost `plan.apply` replies).

## Source of truth

- **Local work:** Each Machine's local SQLite store (`waves`, `projects`, `tasks`, `task_comments`, `work_memories`). Storage keeps its existing tables in this Task.
- **Shared plan order:** The hub's monotonic `plan_changes.seq` per repository. The hub is the single sequencer; spokes never compare timestamps or merge records from peers.
- **Unsent local mutations (spoke):** New `plan_local_writes(seq, repo, owner_table, owner_id, field, value_json)` table (`UNIQUE(owner_table, owner_id, field)`), written only on local saves (`WriteOrigin::Local`) and never on hub imports. Bounded to at most one row per `(record, field)`.
- **Hub idempotency:** New `hub_applied_changes(repo, machine_id, owner_table, owner_id, last_client_seq)` table (`PRIMARY KEY(repo, machine_id, owner_table, owner_id) WITHOUT ROWID`) so retried `plan.apply` pages after a dropped reply never re-apply stale values or clobber later hub writes.
- **Wire types:** `loopflow-model` (`rust/loopflow-model/src/durable.rs` and `rust/loopflow-model/src/plan.rs`), with zero dependency on `loopflow-storage` and no SQLite table names on the wire.
- **Ancestry:** One public walker, `loopflow_storage::work::ancestry::WorkAncestry`, operating on `WorkRef` (`Task -> parent Task -> Project -> Wave -> parent Wave -> Repository`, resolving retired Waves to their nearest surviving ancestor and repository locators to the checkout's selected `RepositoryId`).

## Choices made for review

1. **Delete Git plan refs (`plan_git.rs`, `plan_refs`, `plan_stamps`).**
   - *Passed over:* Keeping Git plan refs for users with no always-on Machine.
   - *Why:* Git plan refs (`refs/loopflow/plan/<machine>`) require peer-to-peer LWW timestamp merging (`plan_stamps`, `(at, machine)` clocks, `StampedRecord`). Keeping them would force two incompatible consistency models side-by-side and directly contradict "the hub orders writes; Machines never merge each other's records." Without a hub, a single Machine works locally (`Plan: this Machine.`), trackers (Linear/Asana) still sync across Machines as today, and a later hosted hub speaks this same carrier interface.
2. **`WorkRef::Repository(RepositoryId)` and lossless `WorkId <-> WorkRef` bijection.**
   - *Passed over:* Unit `WorkRef::Repository` without an ID.
   - *Why:* Every Work node on the wire needs a globally unambiguous `WorkId` (`repo_<32hex>`, `<wave-uuid>`, `proj_<32hex>`, `task_<32hex>`—all four spellings are mutually disjoint). Carrying `RepositoryId` on `WorkRef::Repository(RepositoryId)` keeps `WorkRef::id(&self) -> &str` and `WorkRef::work_id(&self) -> WorkId` total, matches Swift's existing `WorkReference { kind, id }` without making `id` optional, and converts losslessly to/from `WorkId`. In SQLite, `work_memories` keeps its existing `owner_kind = 'repository', owner_id = NULL` schema; `MemoryReading.selected` becomes `Option<WorkRef>` (`None` when a checkout has no store or unregistered repo, honoring "reads never provision").
3. **Field-level `plan_local_writes` + per-record `hub_applied_changes` instead of whole-row snapshots.**
   - *Passed over:* Sending whole rows on `plan.apply` (as `plan_carriers.rs` does today with `StampedRecord`).
   - *Why:* Without field timestamps, applying a whole row from a spoke would clobber disjoint fields edited on the hub while the spoke was offline (e.g., laptop edits `title`, hub edits `description`). Recording changed fields in `plan_local_writes` with `UNIQUE(owner_table, owner_id, field)` stays O(records × fields), sends only what the spoke changed, and pairs with per-record `hub_applied_changes(repo, machine_id, owner_table, owner_id, last_client_seq)` so retries after dropped replies and partial `not_taken` batches stay strictly idempotent.
4. **Explicit `protocol_version: u32` (`PLAN_PROTOCOL_VERSION = 1`) on `plan.apply` and `plan.changes` messages.**
   - *Passed over:* Relying only on the Machine server's `hello`/`welcome` `REVISION`.
   - *Why:* A future hosted hub speaks the plan carrier interface without `lf server connect`'s SSH handshake. Putting `protocol_version` on both request and response enforces exact-match versioning on every carrier, with mismatch errors naming which side to upgrade (`upgrade the hub` vs `upgrade this Machine`), and zero capability negotiation. We also bump server `REVISION` (11 -> 12) for the updated wire shapes.
5. **Minimal Swift DTO decoder updates only (Desktop UX stays in LOO-1206).**
   - *Passed over:* Leaving `swift/` untouched (which breaks CI's `ServerProtocolTests` and `DTOFixtureTests`) or redesigning Desktop views.
   - *Why:* `ServerProtocolTests` validates `tests/fixtures/dto/server_schema.json` and `memory_reading.json`. Updating only the Swift wire decoders (`WorkMemory.swift`, `WorkStatus.swift`, `RepositoryPlan.swift`, 3 exhaustive `WorkReference.Kind` switch arms in `WorkModel.swift`, and removing 3 `plan.git` lines in `RepositoryPlanView.swift` / `WorkMemoryView.swift`) keeps CI green while deferring all Desktop UX work to LOO-1206.

## Affected surfaces and consumers

- **`loopflow-model`** (`rust/loopflow-model/src/durable.rs`, new `plan.rs`): `WorkId`, `WorkRef::Repository(RepositoryId)`, removal of `MemoryOwner`, `ProjectStatus` / `Disposition` / `CommentContent` moved from `loopflow-storage`, `PLAN_PROTOCOL_VERSION`, `PlanApplyRequest` / `PlanApplyResponse`, `PlanChangesRequest` / `PlanChangesResponse`, `PlanMutation`, `PlanRecord`, `PlanRecordKind`, `PlanField`, `NotTakenRecord`, `RunReceiptId`, `RunReceipt`.
- **`loopflow-storage`** (`work/ancestry.rs`, `work/edit.rs`, `sqlite/planning_write.rs`, `sqlite/plan_carriers.rs`, `sqlite/work_memories.rs`, `sqlite/task_ownership.rs`, `sqlite/task_comments.rs`, `sqlite/repositories.rs`, `sqlite/revisions.rs`, `query_plans.rs`, `SCHEMA.md`, new migration): public `WorkAncestry` on `WorkRef`, `plan_local_writes` + `hub_applied_changes` tables, hub-ordered apply/import, `-- leaving:` marks for `plan_stamps` and `plan_refs`.
- **`loopflow-execution`** (`ops/plan_hub.rs`, `ops/plan_carriers.rs`, `ops/planning_sync.rs`, `ops/memory.rs`, `ops/task.rs`, `ops/task_ownership.rs`, `ops/wave_lifecycle.rs`, `ops/tracker_events.rs`, `ops/session_move.rs`, `machine/wire.rs`, `machine/task.rs`, `prompt/mod.rs`): `PlanCarrierClient` trait + `SshPlanCarrier`, `ServerOperation::PlanSync`, removal of all direct hub/carrier network calls from CLI/hook/Graph paths, deletion of `ops/plan_git.rs`.
- **`loopflow` CLI & server** (`server/plan_sync.rs`, `server/service.rs`, `server/maintenance.rs`, `server/subscriptions.rs`, `server/schema.rs`, `lf/commands/memory.rs`, `lf/commands/tracker.rs`, `lf/commands/machine.rs`, `lf/commands/waves.rs`, `lf/commands/write.rs`): server-owned plan-sync worker watching `StoreChanges` + periodic pull + `plan.sync` dispatch; CLI `lf task sync` / `lf memory sync` / `lf wave status --sync` calling the local server's `plan.sync`; `lf machine hub` waking the local server best-effort.
- **DTO fixtures & Swift decoders:** `tests/fixtures/dto/server_schema.json`, `rust/loopflow-execution/tests/fixtures/dto/server/memory_reading.json`, `tests/fixtures/dto/subscribe_frames.json`, `swift/Loopflow/Models/{WorkMemory,WorkStatus,RepositoryPlan}.swift`, `swift/Loopflow/Services/ServerProtocol.swift`, minimal compile updates in `WorkModel.swift` / `RepositoryPlanView.swift` / `WorkMemoryView.swift`, and `swift/LoopflowTests/{ServerProtocolTests,DTOFixtureTests}.swift`.
- **Docs:** New `docs/dev/wire.md` (three planes), updated `docs/dev/planning.md`, `docs/dev/reference.md`, `rust/loopflow/src/server/README.md`, `docs/work.md`, `docs/ops.md`, `docs/glossary.md`.

## Absent and error states

| Condition | Behavior |
|---|---|
| No hub configured (`hub: null` or Machine is its own hub) | Server sync loop stays idle (zero network work). `lf repo tracker` prints `Plan: this Machine.` (or `Tracker: <t>.`). `lf memory sync` / `lf task sync` (trackerless) succeeds as a local no-op. |
| Hub unreachable or stopped | Local writes, reads, launches, and Graph steps never talk to the hub and succeed immediately. Server sync loop records `error` and `failing_since` on `plan_carriers`, backs off (2s -> 60s), and drains all unsent `plan_local_writes` automatically when the hub returns. |
| Hub lacks checkout for `repository` | Hub returns actionable error naming `lf config repo --bind <id>`. Server records the error on that repository's `plan_carriers` row and backs off only that repository (other repositories continue syncing). |
| Plan protocol version mismatch | Hub rejects with `ErrorCode::Incompatible` (and client validates response version too): `hub speaks plan protocol vH, client speaks vC; upgrade the hub` (if `C > H`) or `upgrade this Machine` (if `C < H`). No partial writes. |
| Wave name collision (`not_taken`) | Hub applies all non-conflicting records in the batch, leaves colliding Wave (and dependent Project/Tasks) out of `hub_applied_changes`, and returns `not_taken` with actionable rename hint. Sender keeps its cursor behind the unapplied record and surfaces `not_taken` in `lf repo tracker`. |
| Local server not running during `lf task sync` / `lf memory sync` (when hub is set) | Command fails cleanly with `Loopflow server is not running; only the Machine server syncs with a hub (run lf server status or lf install server)`. Ordinary local writes/reads never require the server to be running. |
| Dropped `plan.apply` reply after hub commit | Sender retains `sent_seq` and retries. Hub checks `hub_applied_changes` (`client_seq <= last_client_seq`), skips already-applied records without clobbering newer hub edits, and answers cleanly. |
| Unregistered repo / missing store on `lf memory list` | Returns empty list (`selected: null`, `entries: []`) without creating a store or provisioning a `RepositoryId`; explicit `--wave`/`--task` errors with `No Work is registered in this checkout`. |
| Unknown `PlanField` or malformed record | Rejected as `InvalidData` (no silent field dropping across incompatible versions; exact protocol version governs schema). Record targeting another repository is rejected by `owner_belongs_elsewhere`. |

## Operational boundary

- **Local write & launch latency:** 0 ms hub I/O on CLI writes, reads, hooks, and agent launches.
- **Sync wake latency:** Server's `StoreChanges` watcher wakes within ~50 ms of any local `planning` commit; periodic pull runs every 15 s when a hub is configured and healthy.
- **Backoff:** Exponential per-hub (on transport failure) and per-repository (on repository-level error): 2 s -> 4 s -> 8 s -> 16 s -> 32 s -> 60 s cap; cleared immediately on explicit `plan.sync` or successful exchange.
- **Message budget:** `BUDGET = MAX_MESSAGE / 2` (512 KiB) per `plan.apply` / `plan.changes` page, staying inside control-connection limits without upload tickets.
- **Scale:** Designed for 10,000+ recorded Tasks and hundreds of concurrent agents sharing one SQLite WAL lock. `plan_local_writes` has at most 1 row per `(record, field)` and is queried by `(repo, seq)` / `(repo, owner_table, seq)`; `hub_applied_changes` is a `WITHOUT ROWID` PK lookup. All new queries are verified in `query_plans.rs` (`EXPLAIN QUERY PLAN`).
- **Concurrency:** Single server plan-sync worker serializes exchanges per repository (no multi-process file-lock contention from CLI/hooks).

## Security and privacy

- **Data boundary:** Only plan records (Work metadata, work memory, comments/ownership markers, tracker link fields) travel on the plan plane. Sessions, transcripts, prompts, checkout paths, and credentials never travel. `SshPlanCarrier` always sends `Secrets::default()` (empty).
- **Process boundary:** No agent process, hook, or CLI command opens SSH to the hub; only the Machine server process does.
- **Repository isolation:** `plan.apply` and `plan.changes` resolve `repository` via `repository_plans` and reject any record whose existing owner belongs to a different repository (`owner_belongs_elsewhere`).
- **Transport auth:** Uses existing SSH route authentication and `EXPECTED_MACHINE_ID_ENV` verification (`lf machine add`). No new listening ports, credentials, or hosted endpoints.
- **Review gate:** Run `lf security-review` on the branch diff before delivery to verify secret/transcript non-leakage, cross-repo isolation, and untrusted input validation in `plan.apply`.

## Exclusions

- Collapsing SQLite `waves`, `projects`, and `tasks` tables into one `work` table.
- Representing tracker links as standalone records.
- Rentals dialed from the hub over SSH with Wave-scoped write enforcement (follow-up Task).
- Hosted hub service, accounts, sign-in, or per-Work access control.
- Desktop UI/UX changes (LOO-1206), beyond minimal Swift DTO decoder updates required by shared fixtures.
- Emitting or persisting `RunReceipt` rows (wire type defined and documented here; written by later work).

## What goes

**Removed files and modules:**
- `rust/loopflow-execution/src/ops/plan_git.rs` (entire Git-ref plan carrier and its tests).

**Removed types, functions, and paths:**
- `loopflow_model::durable::MemoryOwner` (replaced by `WorkRef` / `WorkId`).
- `loopflow_storage::work::edit::{StampedRecord, StampedValue}` (replaced by `loopflow_model::plan::{PlanRecord, PlanMutation, PlanField}`).
- `loopflow_storage::sqlite::plan_carriers::{Carrier::Git, plan_ref_tips, record_plan_ref, plan_read}`.
- `loopflow_storage::sqlite::planning_write::{stamped, stamp, stamps, next_at, CLOCK_MS}` (LWW timestamp merge path; `task_ownership::next_order_in` uses wall-clock ms + `latest` directly).
- `loopflow_execution::ops::plan_carriers::{before_first_read, before_claim, look_first, after_command, poll_owned, send, read}` (replaced by server-owned `server/plan_sync.rs` + `ServerOperation::PlanSync`).
- `rust/loopflow/src/server/maintenance.rs` Git plan polling (`plan_git::exchange_unowned`).
- `GitCarrier` and `PlanCarriers.git` in `rust/loopflow/src/lf/commands/tracker.rs` and `swift/Loopflow/Models/RepositoryPlan.swift`.

**Tables marked leaving (additive migration, dropped after staging window):**
- `plan_stamps` (`-- leaving: plan_stamps LOO-1187`).
- `plan_refs` (`-- leaving: plan_refs LOO-1187`).

**Behavior and data that must survive:**
- Existing `waves`, `projects`, `tasks`, `task_comments`, `work_memories`, and `repository_plans` rows across upgrade.
- Linear and Asana tracker sync (`tracker_actions`, `tracker_events`, `CarrierScope::LoopflowOnly` carrying Waves and work memory via hub alongside a tracker).
- First-wins Task ownership ingestion (`comments_arrived`, `task_ownership::ingest_marker_in`, direction comments creating steers on the owning Machine).
- `the_owner_server_picks_up_a_steer_from_its_hub` (hub comment arriving on the owner server and creating a steer).
- Direct Machine-to-Machine live execution routing (`peers.rs`, `lf --machine`, terminal bridges, Task shells, file reads/saves).

## Passes

### Pass 1: `WorkId`, `WorkRef`, public `WorkAncestry`, and three-plane wire types + `docs/dev/wire.md`

Lock the model and wire boundary before touching sync behavior.
- Add `WorkId` (`#[serde(transparent)]`) and `WorkRef::Repository(RepositoryId)` in `rust/loopflow-model/src/durable.rs` with lossless `WorkId <-> WorkRef` conversion; delete `MemoryOwner`.
- Move `ProjectStatus`, `Disposition`, and `CommentContent` into `loopflow-model` (re-exporting in `loopflow-storage` where helpful) and add `rust/loopflow-model/src/plan.rs` defining `PLAN_PROTOCOL_VERSION`, `PlanApplyRequest`, `PlanApplyResponse`, `PlanChangesRequest`, `PlanChangesResponse`, `PlanMutation`, `PlanRecord`, `PlanRecordKind`, `PlanField`, `NotTakenRecord`, `RunReceiptId`, and `RunReceipt` (strict DTO serde, no defaults, `JsonSchema`).
- Make `WorkAncestry` public in `rust/loopflow-storage/src/work/ancestry.rs` operating on `WorkRef` (Task -> parent Task -> Project -> Wave -> parent Wave -> Repository, retired Wave resolution, repository locator resolution) and add `SqliteStore::resolve_work` / `SqliteStore::work_ancestors`.
- Migrate `work_memories.rs`, `planning_write.rs`, `ops/memory.rs`, `commands/memory.rs`, `prompt/mod.rs`, `server/schema.rs`, `memory_reading.json`, `server_schema.json`, and Swift's `WorkMemory.swift` / `WorkStatus.swift` / `WorkModel.swift` / `ServerProtocolTests.swift` from `MemoryOwner` to `WorkRef` (and `MemoryReading.selected: Option<WorkRef>`).
- Write `docs/dev/wire.md` documenting all three planes (plan records, run receipts, live execution) and link it from `docs/dev/reference.md`.
- **Proves:** `WorkId`/`WorkRef` replace `MemoryOwner` end-to-end with zero storage types in `loopflow-model::plan`, and Rust + Swift DTO/protocol tests pass.

### Pass 2: Hub-ordered plan storage, `PlanCarrierClient`, and versioned `plan.apply` / `plan.changes`

Replace peer-to-peer LWW timestamp merging with hub-ordered writes over the single carrier interface.
- Create one additive migration (`scripts/new_migration.py`) adding `plan_local_writes` (with `store_revisions` triggers) and `hub_applied_changes`, and marking `plan_stamps` and `plan_refs` `-- leaving: ... LOO-1187`; update `repositories.rs`, `revisions.rs`, `query_plans.rs`, and regenerate `SCHEMA.md`.
- Update `planning_write.rs` and `sqlite/plan_carriers.rs`: local saves write changed fields to `plan_local_writes` (removing `plan_stamps` reads/writes); hub `apply_from_spoke` deduplicates by `(repo, machine_id, table, id, last_client_seq)` and orders accepted mutations into hub `plan_changes`; spoke `apply_from_hub` writes hub `PlanRecord`s unconditionally while preserving any concurrently-written still-unsent local fields in `plan_local_writes`. Remove `StampedRecord` / `StampedValue`.
- Define `PlanCarrierClient` (`apply`, `changes`) in `loopflow-execution/src/ops/plan_hub.rs` with `SshPlanCarrier` as its first implementation; enforce exact `PLAN_PROTOCOL_VERSION` matching on both hub and client with errors naming which side to upgrade.
- Wire `ServerOperation::PlanApply` and `ServerOperation::PlanChanges` to `loopflow_model::plan` types, bump server `REVISION` (11 -> 12) in Rust and Swift (`ServerProtocol.swift`), and update schema fixtures.
- **Proves:** Storage and execution tests verify hub-ordered convergence under skewed wall clocks, disjoint-field survival, dropped-reply idempotency, Wave name collision (`not_taken`), and protocol version mismatch errors in both directions.

### Pass 3: Server-only sync worker and deletion of Git plan refs

Move all hub communication into the Machine server and remove the Git-ref carrier.
- Add `rust/loopflow/src/server/plan_sync.rs`: single server background worker started in `server::service::run()`, watching `StoreChanges` for local `planning` writes, pulling periodically (15 s) with per-hub and per-repo exponential backoff (2 s -> 60 s), and serving `ServerOperation::PlanSync { directory }` on demand.
- Route explicit sync commands (`lf task sync`, `lf memory sync`, `lf wave status --sync`, `session_move` / `--machine`) through the local server's `plan.sync`; have `lf machine hub` wake the local server best-effort. Remove all direct hub/carrier network calls from CLI writes/reads, hooks (`check_directory`), and Graph processes (`watch_owned_work`).
- Delete `rust/loopflow-execution/src/ops/plan_git.rs`, `Carrier::Git`, `maintenance.rs` Git plan polling, `before_first_read`, and `GitCarrier` across Rust (`tracker.rs`), fixtures (`memory_reading.json`, `subscribe_frames.json`, `server_schema.json`), and Swift (`RepositoryPlan.swift`, `RepositoryPlanView.swift`, `WorkMemoryView.swift`, `DTOFixtureTests.swift`, `ServerProtocolTests.swift`).
- **Proves:** Local writes, reads, and launches never contact the hub; stopping the hub causes zero local failures or delays; unsent records drain automatically when the hub returns; no `refs/loopflow/plan/*` refs are written or fetched.

### Pass 4: End-to-end acceptance, docs reconciliation, and security review

Verify the full multi-Machine boundary and leave docs accurate.
- Update integration tests in `rust/loopflow/tests/machine_commands.rs` (`the_later_change_shows_on_both_machines_through_the_hub`, `of_two_claims_made_apart_the_first_holds_on_both_machines`, `the_owner_server_picks_up_a_steer_from_its_hub`) and `rust/loopflow/tests/work/local_planning.rs` to prove the complete Done-when scenario over real `lf server run` + `ssh ... lf server connect`.
- Update `docs/dev/planning.md`, `docs/dev/reference.md`, `rust/loopflow/src/server/README.md`, `docs/work.md`, `docs/ops.md`, and `docs/glossary.md` to match the single hub carrier, server-only sync, and deleted Git plan refs.
- Run `lf security-review` on the branch diff and run affected suites via `uv run python scripts/test.py`.
- **Proves:** Every Done-when requirement passes end-to-end and security review is clean.

## Done when

On a laptop and a second Machine named as hub, a Wave, a Task, and a memory note made on one appear on the other through the hub alone, with the Git-ref exchange deleted and never running; two edits to the same note made on both Machines end in the hub's order on both (independent of wall clocks); stopping the hub leaves local work and launches unaffected, with unsent records draining automatically once the hub returns; a plan protocol version mismatch fails with an error naming which side to upgrade; `MemoryOwner` is gone in favor of `WorkId` / `WorkRef` and one public `WorkAncestry` walker; and `docs/dev/wire.md` specifies all three wire planes.
