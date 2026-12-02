# LOO-1187: One Work identity on the wire and one plan carrier, through your own hub Machine

Lock the boundary later multi-Machine and hosted-hub work builds on: one wire identity (`WorkRef`, with `WorkId` as its bare spelling) for any piece of Work, one versioned hub carrier interface (`plan.apply` / `plan.changes`) owned exclusively by the Machine server, and a wire-types reference covering the three planes (plan records, run receipts, live execution).

Base: LOO-1145 (#2069) has merged into this branch. The pre-implementation concept review's findings 1–6 are taken below. The post-Pass-2 review (`scratch/concept-review.html`, against `4a0f63c2a2`) is folded in: findings 1–3 are taken into Pass 3, its questions 2 and 3 take the recommended option, question 1 keeps the brief's fence (choice 3).

## User-visible outcome

- **Two Machines with a hub (`lf machine hub <machine>`):** Waves, Projects, Tasks, comments, and memory notes created or edited on either Machine appear on the other through the hub alone. No `refs/loopflow/plan/*` Git refs are pushed or fetched.
- **Hub-ordered edits:** When the same memory note (or any plan field) is edited on both Machines, both converge to the hub's arrival order—never wall-clock comparison or client-side merging. Disjoint fields edited offline on the same record (e.g., title on laptop, description on hub) both survive.
- **Offline resilience:** Stopping the hub leaves local CLI commands, agent launches, and Graph runs unaffected with zero hub wait or failure. Unsent changes stay durably recorded in SQLite, show in `lf repo tracker`, and drain automatically from the Machine server once the hub returns.
- **Naming a hub on a Machine that already holds the plan:** the Machine reads first; for a record both hold, the hub's copy stands; the Machine sends only the records the hub lacks, then only what it changes.
- **Explicit protocol mismatch:** If a spoke and hub speak different plan protocol versions, the exchange fails with an error naming which side to upgrade (`upgrade the hub` or `upgrade this Machine`).
- **One Work identity:** `lf memory list --json` and `lf memory show --json` emit `WorkRef` (`{"kind": "repository"|"wave"|"project"|"task", "id": "..."}`) instead of `MemoryOwner` (`{"owner_kind": ..., "owner_id": ...}`).
- **One carrier status:** `lf repo tracker` shows `Hub <machine>.` (with unsent count, errors, or not-taken reason) when a hub is named, or `Plan: this Machine.` without one. When the hub has no checkout bound to this repository, the hub line shows that error with the `lf config repo --bind <id>` step. Linear and Asana trackers keep working alongside a hub (carrying Waves and work memory through the hub while the tracker owns Tasks and Projects).

## Demo and acceptance check

Start two Machine servers (`mini` as hub, `laptop` naming `mini` as hub via `lf machine hub mini`), each holding a clone bound to the same `RepositoryId` (`lf config repo --bind <id>`) with an `origin` bare remote:

```bash
# 1. Create a Wave, Task, and memory note on laptop; verify on hub without any Git plan refs
lf wave create sync-demo
lf task create --wave sync-demo "Ship carrier boundary"
lf memory add --wave sync-demo "Initial note"
lf task sync                                    # asks laptop's Machine server to exchange now
git --git-dir=<origin.git> for-each-ref refs/loopflow/plan   # empty

# 2. Stop hub; edit the same note on both Machines (with skewed wall clocks) and run local work
#    - on hub (stopped from network): lf memory edit <mem> "Hub edit"
#    - on laptop (hub unreachable):   lf memory edit <mem> "Laptop edit"
#                                     lf task create --wave sync-demo "Offline task"
#                                     lf repo tracker   # shows Hub mini, failing since ..., 2 unsent
#    - local writes and launches succeed immediately without waiting on the hub

# 3. Restart hub; wait for laptop's Machine server retry (or run `lf task sync`)
#    - hub orders "Laptop edit" after "Hub edit"; both Machines read "Laptop edit"
#    - "Offline task" appears on hub; `lf repo tracker` reports `Hub mini.` (0 unsent)
#    - reverse order: edit on hub after laptop synced -> laptop takes hub's edit even if
#      laptop's wall clock is ahead of hub's
#    - Git remote still has zero refs under refs/loopflow/plan/
```

Automated headless acceptance test: `cargo test -p loopflow --test integration machine_commands::the_later_change_shows_on_both_machines_through_the_hub` (exercising two real `lf server run` processes over `ssh ... lf server connect`, plus unit tests for protocol version mismatch, skewed-clock hub ordering, disjoint-field edits, a retried `plan.apply` page converging, and the first exchange after naming a hub keeping the hub's copy).

## Source of truth

- **Local work:** Each Machine's local SQLite store (`waves`, `projects`, `tasks`, `task_comments`, `work_memories`). Storage keeps its existing tables in this Task.
- **Shared plan order:** The hub's monotonic `plan_changes.seq` per repository. The hub is the single sequencer; spokes never compare timestamps or merge records from peers.
- **Unsent local fields (spoke):** New `plan_unsent(repo, owner_table, owner_id, field)` table, the set of fields changed locally and not yet taken by the hub. No value column: the page is built from the row as it stands; the hub's seq orders it. Written only on local saves (`WriteOrigin::Local`), never on hub imports. A field is cleared when the hub answers only if the row still holds the value sent; edited again mid-flight, it stays.
- **No hub idempotency table.** A retried page after a dropped reply writes the same values again; a write that changes nothing bumps nothing. Comments and created records are keyed by id, so repeats are harmless. (Review finding 1; the one interleaving this gives up is under Deferred findings.)
- **Wire types:** `loopflow-model` (`rust/loopflow-model/src/durable.rs` and `rust/loopflow-model/src/plan.rs`), with zero dependency on `loopflow-storage` and no SQLite table names on the wire. `WorkValue` (with `ProjectStatus`, `Disposition`, `CommentContent`) moves into `loopflow-model` and is the one field type: local writes, tracker events and the wire all use it. The wire record is today's `StampedRecord` without stamps: `{kind, id, fields: [WorkValue]}`.
- **Ancestry:** One public walker, `loopflow_storage::work::ancestry::WorkAncestry`, operating on `WorkRef` (`Task -> parent Task -> Project -> Wave -> parent Wave -> Repository`, resolving retired Waves to their nearest surviving ancestor and repository locators to the checkout's selected `RepositoryId`).

## Choices made for review

1. **Delete Git plan refs (`plan_git.rs`, `plan_refs`, `plan_stamps`).** *Passed over:* keeping them where no hub is named. *Why:* keeping them keeps peer-to-peer LWW stamp merging beside hub ordering, contradicting "the hub orders writes; Machines never merge each other's records"; the brief recommends deleting. **Surface at ship-review:** this removes merged, unreleased behavior (#1983 brought both Git plan refs and the hub on Nov 20; v0.16.0, Nov 15, has neither, checked with `git merge-base --is-ancestor`): two people sharing a plan through the Git remote alone, with no tracker or hub, stop seeing each other's Waves and Tasks until they share an SSH hub or the hosted hub (LOO-1188) exists. Not cheaply undone once the code is gone.
2. **`WorkRef` gains `Repository(RepositoryId)` and keeps `Project`.** Memory ownership, work status and ancestry share one enum; Swift's `WorkReference` gains one case. *Passed over:* the earlier plan's `repository|wave|task` kinds, which dropped Project while ancestry walks through one.
3. **`WorkId` ships, thin.** The brief names `WorkId` and `WorkRef`; the review recommends shipping only `WorkRef` until LOO-1199 gives a bare id a job (question 2), because "no prefix means Wave" is a fragile parsing rule. The fence is kept: `WorkId` is a `#[serde(transparent)]` newtype produced by `WorkRef::work_id()`, and `WorkRef::try_from(WorkId)` parses strictly (prefixes `repo_`/`proj_`/`task_`, else a valid UUID is a Wave, else error). Nothing stores or sends a bare `WorkId` in this Task. The post-Pass-2 review asks again (question 1, recommends removing it: a parser and a test, no caller, and "no prefix means a Wave" breaks when a fifth kind arrives). Kept because the brief's Done when names `WorkId`. **Surface at ship-review** as the open question: drop `WorkId` until LOO-1199, or keep it.
4. **One field type and one unsent set, no hub table** (review finding 1). *Passed over:* a new 34-variant `PlanField` beside `WorkValue`, `value_json` copies, and `hub_applied_changes`. *Why:* duplicated enum and a hub table growing with every record every Machine sent, to guard one unlikely interleaving; the wire shape is the same either way.
5. **First exchange after naming a hub: hub's copy stands** (review finding 3, question 4 a). The joining Machine reads first, keeps the hub's copy of every record both hold, and sends only records the hub lacks; from then on only what it changes. *Passed over:* one last merge by old stamps, which keeps the deleted code alive for one use; or the joining Machine's copy on top, which puts stale fields over newer ones.
6. **Repository pairing stays a hand bind** (review finding 4, question 3 a): `lf config repo --bind <id>` becomes a documented hub setup step in `docs/work.md`, and `lf repo tracker` shows the hub's no-checkout error on the hub line. *Passed over:* the hub matching clones by `origin` URL (needs a remote-spelling rule and a wire field). Hand bind is reversible; matching can come later.
7. **Explicit `protocol_version: u32` (`PLAN_PROTOCOL_VERSION = 1`) on `plan.apply` and `plan.changes`**, exact match, error names the side to upgrade. Independent of `lf server connect`'s handshake so a hosted hub speaks the same interface. Server `REVISION` bumps (11 -> 12) separately, for the memory DTO change Desktop decodes.
8. **Sync verbs ask the server** (review finding 5; post-Pass-2 question 2 a). `lf task sync` and, on a repository without Linear or Asana, `lf wave sync` both call the local server's `plan.sync`; neither exchanges in its own process. `lf memory sync` (#2069, unreleased) is deleted. `lf wave status --sync` does not route to the hub. *Passed over:* dropping the hub from `lf wave sync`, which leaves a verb that does nothing on a trackerless repository.
11. **Moving from Git refs to a hub is two release-note steps, no code** (post-Pass-2 finding 2, question 3 a). No released lf has a hub cursor or plan refs; the migration already resets any hub row to a first read. Release notes: let both Machines exchange on the old build, install, then run `lf machine hub <machine>` right away. Edits to shared records made between installing and naming the hub take the hub's copy at the first read; new records are sent. *Passed over:* recording edits before a hub is named, new code serving one move and the rare unname-then-rename case.
9. **Run receipts are defined in `docs/dev/wire.md` only** (review finding 6). `RunReceipt` / `RunReceiptId` Rust types wait for LOO-1198, which writes and reads them.
10. **Minimal Swift DTO decoder updates only** (Desktop UX stays in LOO-1206): `WorkMemory.swift`, `WorkStatus.swift`, `RepositoryPlan.swift`, `ServerProtocol.swift`, the `WorkReference.Kind` switch arms, and removing `plan.git` lines, so `ServerProtocolTests` and `DTOFixtureTests` stay green.

## Affected surfaces and consumers

- **`loopflow-model`** (`rust/loopflow-model/src/durable.rs`, new `plan.rs`): `WorkId`, `WorkRef::Repository(RepositoryId)`, removal of `MemoryOwner`, `WorkValue` with `ProjectStatus` / `Disposition` / `CommentContent` moved from `loopflow-storage`, `PLAN_PROTOCOL_VERSION`, `PlanApplyRequest` / `PlanApplyResponse`, `PlanChangesRequest` / `PlanChangesResponse`, `PlanRecord` (`{kind, id, fields: [WorkValue]}`), `PlanRecordKind`, `NotTakenRecord`.
- **`loopflow-storage`** (`work/ancestry.rs`, `work/edit.rs`, `sqlite/planning_write.rs`, `sqlite/plan_carriers.rs`, `sqlite/work_memories.rs`, `sqlite/task_ownership.rs`, `sqlite/task_comments.rs`, `sqlite/repositories.rs`, `sqlite/revisions.rs`, `query_plans.rs`, `SCHEMA.md`, new migration): public `WorkAncestry` on `WorkRef`, `plan_unsent` table, hub-ordered apply/import, first-exchange rule, `-- leaving:` marks for `plan_stamps` and `plan_refs`.
- **`loopflow-execution`** (`ops/plan_hub.rs`, `ops/plan_carriers.rs`, `ops/planning_sync.rs`, `ops/memory.rs`, `ops/task.rs`, `ops/task_ownership.rs`, `ops/wave_lifecycle.rs`, `ops/tracker_events.rs`, `ops/session_move.rs`, `machine/wire.rs`, `machine/task.rs`, `prompt/mod.rs`): `PlanCarrierClient` trait + `SshPlanCarrier`, `ServerOperation::PlanSync`, removal of all direct hub/carrier network calls from CLI/hook/Graph paths, deletion of `ops/plan_git.rs`.
- **`loopflow` CLI & server** (`server/plan_sync.rs`, `server/service.rs`, `server/maintenance.rs`, `server/subscriptions.rs`, `server/schema.rs`, `lf/commands/memory.rs`, `lf/commands/tracker.rs`, `lf/commands/machine.rs`, `lf/commands/waves.rs`, `lf/commands/write.rs`): server-owned plan-sync worker watching `StoreChanges` + periodic pull + `plan.sync` dispatch; CLI `lf task sync` calling the local server's `plan.sync` (`lf memory sync` removed); `lf machine hub` waking the local server best-effort.
- **DTO fixtures & Swift decoders:** `tests/fixtures/dto/server_schema.json`, `rust/loopflow-execution/tests/fixtures/dto/server/memory_reading.json`, `tests/fixtures/dto/subscribe_frames.json`, `swift/Loopflow/Models/{WorkMemory,WorkStatus,RepositoryPlan}.swift`, `swift/Loopflow/Services/ServerProtocol.swift`, minimal compile updates in `WorkModel.swift` / `RepositoryPlanView.swift` / `WorkMemoryView.swift`, and `swift/LoopflowTests/{ServerProtocolTests,DTOFixtureTests}.swift`.
- **Docs:** User docs drafted in place (`docs/work.md`, `docs/agent-api.md`, `docs/ops.md`, `docs/glossary.md`, `docs/security.md`, `docs/config.md`, `README.md`, `docs/index.md`); developer docs remain for Pass 1 (`docs/dev/wire.md`) and Pass 4 (`docs/dev/planning.md`, `docs/dev/reference.md`, `rust/loopflow/src/server/README.md`).

## Absent and error states

| Condition | Behavior |
|---|---|
| No hub configured (`hub: null` or Machine is its own hub) | Server sync loop stays idle (zero network work). `lf repo tracker` prints `Plan: this Machine.` (or `Tracker: <t>.`). `lf task sync` (trackerless) succeeds as a local no-op. |
| Hub unreachable or stopped | Local writes, reads, launches, and Graph steps never talk to the hub and succeed immediately. Server sync loop records `error` and `failing_since` on `plan_carriers`, backs off (2s -> 60s), and sends every field in `plan_unsent` automatically when the hub returns. |
| Hub newly named on a Machine already holding the plan | First exchange reads the hub's changes first; records both hold take the hub's copy; only records the hub lacks are sent. |
| Hub lacks checkout for `repository` | Hub returns actionable error naming `lf config repo --bind <id>`. Server records the error on that repository's `plan_carriers` row, `lf repo tracker` shows it on the hub line, and only that repository backs off. |
| Plan protocol version mismatch | Hub rejects with `ErrorCode::Incompatible` (and client validates response version too): `hub speaks plan protocol vH, client speaks vC; upgrade the hub` (if `C > H`) or `upgrade this Machine` (if `C < H`). No partial writes. |
| Wave name collision (`not_taken`) | Hub applies all non-conflicting records in the batch, skips the colliding Wave (and dependent Project/Tasks), and returns `not_taken` with an actionable rename hint. Their fields stay in `plan_unsent`; `lf repo tracker` shows `not_taken`. `lf wave create` no longer reads the hub first, so a name taken elsewhere in the last ~15 s collides the same way an offline create does today. |
| Local server not running during `lf task sync` (when hub is set) | Command fails cleanly with `Loopflow server is not running; only the Machine server syncs with a hub (run lf server status or lf install server)`. Ordinary local writes/reads never require the server to be running. |
| Dropped `plan.apply` reply after hub commit | Fields stay in `plan_unsent`; the retry writes the same values again (no-op writes bump nothing) and every Machine ends on the hub's order. |
| Unregistered repo / missing store on `lf memory list` | Returns empty list (`selected: null`, `entries: []`) without creating a store or provisioning a `RepositoryId`; explicit `--wave`/`--task` errors with `No Work is registered in this checkout`. |
| Unknown `WorkValue` field or malformed record | Rejected as `InvalidData` (no silent field dropping across incompatible versions; exact protocol version governs schema). Record targeting another repository is rejected by `owner_belongs_elsewhere`. |

## Operational boundary

- **Local write & launch latency:** 0 ms hub I/O on CLI writes, reads, hooks, and agent launches.
- **Sync wake latency:** Server's `StoreChanges` watcher wakes within ~50 ms of any local `planning` commit; periodic pull runs every 15 s when a hub is configured and healthy, one hub connection per tick covering only repositories with unsent fields or open Work, so an idle server stays near idle (#2051).
- **Backoff:** Exponential per-hub (on transport failure) and per-repository (on repository-level error): 2 s -> 4 s -> 8 s -> 16 s -> 32 s -> 60 s cap; cleared immediately on explicit `plan.sync` or successful exchange.
- **Message budget:** `BUDGET = MAX_MESSAGE / 2` (512 KiB) per `plan.apply` / `plan.changes` page, staying inside control-connection limits without upload tickets.
- **Scale:** Designed for 10,000+ recorded Tasks and hundreds of concurrent agents sharing one SQLite WAL lock. `plan_unsent` has at most 1 row per `(record, field)`, keyed by `(repo, owner_table, owner_id, field)`. All new queries are verified in `query_plans.rs` (`EXPLAIN QUERY PLAN`).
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
- `RunReceipt` Rust types and rows (defined on the wire page here; LOO-1198 writes and reads them).
- Claims (`task_ownership::next_order_in`) keep ordering by the writer's clock; `docs/dev/wire.md` names them as the one exception to hub order.

## What goes

**Removed files and modules:**
- `rust/loopflow-execution/src/ops/plan_git.rs` (entire Git-ref plan carrier and its tests).

**Removed types, functions, and paths:**
- `loopflow_model::durable::MemoryOwner` (replaced by `WorkRef` / `WorkId`).
- `loopflow_storage::work::edit::{StampedRecord, StampedValue}` (replaced by `loopflow_model::plan::PlanRecord`; `WorkValue` moves to `loopflow-model`).
- `lf memory sync` (#2069, unreleased).
- `loopflow_storage::sqlite::plan_carriers::{Carrier::Git, plan_ref_tips, record_plan_ref, plan_read}`.
- `loopflow_storage::sqlite::planning_write::{stamped, stamp, stamps, next_at, CLOCK_MS}` (LWW timestamp merge path; `task_ownership::next_order_in` uses wall-clock ms + `latest` directly).
- `loopflow_execution::ops::plan_carriers::{before_first_read, before_claim, look_first, after_command, poll_owned, send, read}` (replaced by server-owned `server/plan_sync.rs` + `ServerOperation::PlanSync`).
- `rust/loopflow/src/server/maintenance.rs` Git plan polling (`plan_git::exchange_unowned`).
- `GitCarrier` and `PlanCarriers.git` in `rust/loopflow/src/lf/commands/tracker.rs` and `swift/Loopflow/Models/RepositoryPlan.swift`.

**Tables marked leaving (additive migration, dropped after staging window):**
- `plan_stamps` (`-- leaving: plan_stamps LOO-1187`).
- `plan_refs` (`-- leaving: plan_refs LOO-1187`).

**Left outside the repository (name in release notes):**
- `refs/loopflow/plan/*` on each remote and `refs/loopflow/plan-seen/*` in each clone stay behind; release notes say how to delete them.
- A Machine that synced by Git refs and names no hub reads `Plan: this Machine.`; release notes say sync now needs `lf machine hub` or a tracker.

**Behavior and data that must survive:**
- Existing `waves`, `projects`, `tasks`, `task_comments`, `work_memories`, and `repository_plans` rows across upgrade.
- Linear and Asana tracker sync (`tracker_actions`, `tracker_events`, `CarrierScope::LoopflowOnly` carrying Waves and work memory via hub alongside a tracker).
- First-wins Task ownership ingestion (`comments_arrived`, `task_ownership::ingest_marker_in`, direction comments creating steers on the owning Machine).
- `the_owner_server_picks_up_a_steer_from_its_hub` (hub comment arriving on the owner server and creating a steer).
- Direct Machine-to-Machine live execution routing (`peers.rs`, `lf --machine`, terminal bridges, Task shells, file reads/saves).

## Passes

### Pass 1 complete (`2e9e6cc30f`): Work identity, memory ancestry, and three-plane wire types.

### Pass 2 complete (`d3b08c23a4`): Hub-ordered fields, versioned exchange, and Git carrier deletion.

All 26 focused Rust checks passed. The four two-Machine CLI checks passed for delivery with zero Git plan refs,
a lost reply, independent claims, and a hub-delivered steer. Swift decoded the
shared plan and memory fixtures. Migration checks passed with the merged order
supplied for this shallow checkout. In two SQLite probes at 10,000 plan records,
pending field lookup used the primary key and a 100-record pending page took
under 4 ms. The full Desktop suite stays with CI.

### Pass 3: Server-only sync worker

Move the hub communication into the Machine server.
- Add `rust/loopflow/src/server/plan_sync.rs`: single server background worker started in `server::service::run()`, watching `StoreChanges` for local `planning` writes, pulling periodically (15 s) with per-hub and per-repo exponential backoff (2 s -> 60 s), and serving `ServerOperation::PlanSync { directory }` on demand.
- Route explicit sync (`lf task sync`, `session_move` / `--machine`) through the local server's `plan.sync`; delete `lf memory sync`; have `lf machine hub` wake the local server best-effort. Remove `before_first_read` and all direct hub/carrier network calls from CLI writes/reads, hooks (`check_directory`), and Graph processes (`watch_owned_work`).
- Delete with the callers everything that existed to give each command its own deadline: `plan_hub::Why::{Asked, Read, Save}`, `plan_carriers::WAIT`, `QUIET`, `TURNS`, `FIRST_READ_COOLDOWN_SECS`, and the cross-process lock under `locks/plan-hub/`. `plan_carriers.rs` keeps only `scope`. The review counted 30 call sites: `lf memory` (6), wave listings and status (5), `lf repo tracker` (2), `lf task sync` (2), claims (3), Wave create (1), tracker save path (3), remote Task saves (1), the Graph's owned-work poll (1), Session moves (1), the server after each command (2), `lf wave sync` (2). A claim made while another Machine's claim is in flight is settled by first-wins ordering, as two offline claims are today.
- `lf wave sync` on a repository without a tracker calls `plan.sync` (choice 8); `ops/mod.rs:489` stops calling `tracker::refresh` directly for the hub.
- Finish removing the Git carrier from `plan_carriers` in `work_plan_carrier.sql`: mark `-- leaving: plan_carriers.sent_seq LOO-1187` and stop inserting it (`sqlite/plan_carriers.rs:331`); say in the migration that `carrier='git'` rows go with `plan_refs` at the contract step; add both marks to `rust/loopflow-storage/SCHEMA.md`.
- **Proves:** Local writes, reads, and launches never contact the hub; stopping the hub causes zero local failures or delays; unsent records drain automatically when the hub returns; no `refs/loopflow/plan/*` refs are written or fetched.

### Pass 4: End-to-end acceptance, docs reconciliation, and security review

Verify the full multi-Machine boundary and leave docs accurate.
- Update integration tests in `rust/loopflow/tests/machine_commands.rs` (`the_later_change_shows_on_both_machines_through_the_hub`, `of_two_claims_made_apart_the_first_holds_on_both_machines`, `the_owner_server_picks_up_a_steer_from_its_hub`) and `rust/loopflow/tests/work/local_planning.rs` to prove the complete Done-when scenario over real `lf server run` + `ssh ... lf server connect`.
- Reconcile `docs/dev/planning.md`, `docs/dev/reference.md`, `rust/loopflow/src/server/README.md`, and the pre-written user docs (`docs/work.md`, `docs/agent-api.md`, `docs/ops.md`, `docs/glossary.md`, `docs/security.md`, `docs/config.md`, `README.md`, `docs/index.md`) against the built behavior.

- `docs/dev/wire.md`: give run receipts a field table and say claims are ordered by the writing Machine's clock (review note D). `docs/work.md`: `lf wave sync` without a tracker exchanges with the hub too.
- Release notes: the two steps from choice 11, deleting leftover `refs/loopflow/plan/*` and `refs/loopflow/plan-seen/*`, and that Git-ref sync needs `lf machine hub` or a tracker.
- Run `lf security-review` on the branch diff and run affected suites via `uv run python scripts/test.py`.
- **Proves:** Every Done-when requirement passes end-to-end and security review is clean.

## Review targets

Met at `4a0f63c2a2` (post-Pass-2 review): one `WorkRef` with four kinds and one public `WorkAncestry`; `WorkValue` once; disjoint and same-field hub ordering; the hub's copy standing at the first read; the hub-line bind error and `docs/work.md` setup step; a wire page covering three planes. The next review checks:

1. No CLI, hook or Graph path opens a hub connection: `PlanCarrierClient` is called only from `rust/loopflow/src/server/plan_sync.rs`, and `before_first_read`, `before_claim`, `look_first`, `send`, `read`, `poll_owned`, `after_command`, `Why`, `WAIT` and the `locks/plan-hub/` file lock are gone.
2. With the hub stopped, `lf memory list`, `lf wave list`, `lf task create`, a claim and `lf wave create` return without waiting on it; the unsent fields drain from the server when the hub returns, with no command run.
3. `lf task sync` and trackerless `lf wave sync` ask the local server's `plan.sync`; `lf memory sync` does not exist; with no server running and a hub named, they fail with the server-not-running message.
4. `plan_carriers.sent_seq` is marked leaving and never written; `SCHEMA.md` shows it and the `carrier='git'` rows as leaving.
5. `docs/dev/wire.md` gives run receipts a field table and names the writer's clock for claims.

## Deferred findings

- **Retry after a dropped reply can re-apply an older value** (concept review, finding 1 counterexample). Hub commits a page, the reply is lost, another Machine edits the same field, the retry puts the first value back on top. Every Machine still converges on hub order. Needs a dropped reply plus a same-field edit inside one retry window; one person with two Machines is unlikely to meet it. Fix would be per-sender idempotency on the hub (the dropped `hub_applied_changes`).
- **Hub matching clones by `origin` URL** (question 3 b): removes the hand bind; needs a remote-spelling rule and a wire field. Separate Task if the bind step proves painful.
- **Held hub connection with push**: live instead of 15 s polling. Later choice.
- **Unsent count before the first read is the whole plan** (post-Pass-2 note A): `lf repo tracker` can read thousands unsent for one exchange, then send nothing. Cosmetic; lasts one exchange.
- **Two version checks** (note B): `SshPlanCarrier::open` refuses a hub with server revision < 12 beside `protocol_version`. Deletable when `MIN_REVISION` passes 12; a hosted hub never needs it.
- **`scope_defaults.rs:52-61` walks Wave parents itself** (note C): folds into `WorkAncestry` with LOO-1199's one parent relation. `DefaultScope` stays, being narrower in a true way.
- **Four parent field names on the wire** (note E): `wave_parent`, `project_wave`, `task_project`, `task_parent`; LOO-1199 makes them one with a protocol bump. LOO-1199 should land before LOO-1188.
- **The hub must hold a clone of every repository it carries** (note F): plan rows are keyed by checkout path, so a hosted hub can't work this way. Storage collapse, outside this Task.
- **Unnaming then renaming a hub** reopens the first-read window: unsent fields are recorded only while a hub has been read (`plan_carriers.rs:176-181`).

## Done when

On a laptop and a second Machine named as hub, a Wave, a Task, and a memory note made on one appear on the other through the hub alone, with the Git-ref exchange deleted and never running; two edits to the same note made on both Machines end in the hub's order on both (independent of wall clocks); stopping the hub leaves local work and launches unaffected, with unsent records draining automatically once the hub returns; a plan protocol version mismatch fails with an error naming which side to upgrade; `MemoryOwner` is gone in favor of `WorkId` / `WorkRef` and one public `WorkAncestry` walker; and `docs/dev/wire.md` specifies all three wire planes.
