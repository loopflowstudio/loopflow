# LOO-1187: One Work identity on the wire and one plan carrier, through your own hub Machine

Lock the boundary later multi-Machine and hosted-hub work builds on: one wire identity (`WorkRef`) for any piece of Work, one versioned hub carrier interface (`plan.apply` / `plan.changes`) owned exclusively by the Machine server, and a wire-types reference covering the three planes (plan records, run receipts, live execution).

Base: LOO-1145 (#2069) has merged into this branch. Ship review kept the tagged Work identity, chose replay receipts and automatic pairing, and folded LOO-1214 and LOO-1215 into this Task.

## User-visible outcome

- **Two Machines with a hub (`lf machine hub <machine>`):** Waves, Projects, Tasks, comments, and memory notes created or edited on either Machine appear on the other through the hub alone. No `refs/loopflow/plan/*` Git refs are pushed or fetched.
- **Hub-ordered edits:** When the same memory note (or any plan field) is edited on both Machines, both converge to the hub's arrival order—never wall-clock comparison or client-side merging. Disjoint fields edited offline on the same record (e.g., title on laptop, description on hub) both survive.
- **Offline resilience:** Stopping the hub leaves local CLI commands, agent launches, and Graph runs unaffected with zero hub wait or failure. Unsent changes stay durably recorded in SQLite, show in `lf repo tracker`, and drain automatically from the Machine server once the hub returns.
- **Naming a hub on a Machine that already holds the plan:** the Machine reads first; for a record both hold, the hub's copy stands; the Machine sends records the hub lacks and a last published PR for Tasks where the hub has none. Then it sends only what it changes.
- **Explicit protocol mismatch:** If a spoke and hub speak different plan protocol versions, the exchange fails with an error naming which side to upgrade (`upgrade the hub` or `upgrade this Machine`).
- **One Work identity:** `lf memory list --json` and `lf memory show --json` emit `WorkRef` (`{"kind": "repository"|"wave"|"project"|"task", "id": "..."}`) instead of `MemoryOwner` (`{"owner_kind": ..., "owner_id": ...}`).
- **Every Machine has a hub:** The local Machine is its own hub by default. `lf machine hub mini` selects mini, and `lf machine hub --clear` returns to the local hub. Both cases show a hub line, with unsent work, errors, and refusals where relevant. Tracker and memory JSON carry the hub directly.
- **Repository pairing:** `lf machine hub mini` starts sharing repositories with an origin. When mini has no checkout for a repository ID, the laptop server prepares it over SSH. Mini clones if needed and binds the checkout without replacing an existing identity. A failed clone appears on the hub line. Repositories without a remote still bind by hand until LOO-1199.
- **Hub-owned rentals:** A rental requested on the laptop is created through mini. Mini owns the route, provider credentials, per-rental costs and deadline recovery. A rental exchanges the repository plan like any other spoke. Mini exchanges the plan and collects Session history while the laptop sleeps, then finishes both before give-back. The laptop reaches the rental's live Session over SSH ProxyJump through mini.
- **Held connections:** An awake spoke dials its hub. The hub dials each live rental. A rental has no route or address for the hub, and the exchange needs no public listener. A held connection carries a changed nudge. Its recipient runs the same cursor exchange as it does at connect and reconnect. Slow polling catches a missed nudge.
- **Hub-owned tracker exchange:** The hub reads and writes Linear and Asana under one rate budget. Tracker-bound edits from spokes enter the hub's queue in plan order. The hub sends tracker events back as plan records and reports tracker errors once on its hub line. Local, spoke, rental, and tracker edits use the same ordering rule.

## Demo and acceptance check

Start two Machine servers. The laptop holds a repository with an origin. Mini starts without a checkout. Run `lf machine hub mini` on the laptop:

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

Rental acceptance adds a third Machine. Request a rental from the laptop without provider credentials, with mini selected as hub. Confirm mini holds the route, provider credentials, cost cap and deadline guardian. Have an agent on the rental file a Task in its Wave and see it on the laptop within seconds. File a Task outside its Wave and see it on the laptop too. Run `lf resume --task <id>` on the laptop and reach the live Session by SSH ProxyJump. Stop the laptop, write again, and read the edit and copied Session history on mini. Drop a held connection, write on the disconnected side, and check that reconnection delivers the edit once. Give back the rental and check that mini has its final plan edits and history.

Tracker acceptance uses mini as hub for a Linear repository. Edit a Task from the laptop and verify Linear gets one request, from mini. Edit it in Linear and observe the change on the laptop through mini. Stop mini, edit from the laptop, restart mini, and verify the queued edit arrives. Exercise the same routing with the Asana fixture and verify tracker errors are reported only on the hub line.

## Source of truth

- **Local work:** Each Machine's local SQLite store (`waves`, `projects`, `tasks`, `task_comments`, `work_memories`). Storage keeps its existing tables in this Task.
- **Shared plan order:** The hub's monotonic `plan_changes.seq` per repository. The hub is the single sequencer; spokes never compare timestamps or merge records from peers.
- **Unsent local fields (spoke):** New `plan_unsent(repo, owner_table, owner_id, field)` table, the set of fields changed locally and not yet taken by the hub. No value column: the page is built from the row as it stands; the hub's seq orders it. Written only on local saves (`WriteOrigin::Local`), never on hub imports. A field is cleared when the hub answers only if the row still holds the value sent; edited again mid-flight, it stays.
- **Upload replay:** The spoke saves one in-flight page with an increasing sender sequence per repository. The hub saves the latest sequence and its refusals per repository and sender, atomically with the page. Duplicate pages cannot change the plan.
- **Wire types:** `loopflow-model` (`rust/loopflow-model/src/durable.rs` and `rust/loopflow-model/src/plan.rs`), with zero dependency on `loopflow-storage` and no SQLite table names on the wire. `WorkValue` (with `ProjectStatus`, `Disposition`, `CommentContent`) moves into `loopflow-model` and is the one field type: local writes, tracker events and the wire all use it. The wire record is today's `StampedRecord` without stamps: `{kind, id, fields: [WorkValue]}`.
- **Ancestry:** One public walker, `loopflow_storage::work::ancestry::WorkAncestry`, operating on `WorkRef` (`Task -> parent Task -> Project -> Wave -> parent Wave -> Repository`, resolving retired Waves to their nearest surviving ancestor and repository locators to the checkout's selected `RepositoryId`).

## Choices made for review

1. **Delete Git plan refs (`plan_git.rs`, `plan_refs`, `plan_stamps`).** *Passed over:* keeping them where no hub is named. *Why:* keeping them keeps peer-to-peer LWW stamp merging beside hub ordering, contradicting "the hub orders writes; Machines never merge each other's records"; the brief recommends deleting. **Surface at ship-review:** this removes merged, unreleased behavior (#1983 brought both Git plan refs and the hub on Nov 20; v0.16.0, Nov 15, has neither, checked with `git merge-base --is-ancestor`): two people sharing a plan through the Git remote alone, with no tracker or hub, stop seeing each other's Waves and Tasks until they share an SSH hub or the hosted hub (LOO-1188) exists. Not cheaply undone once the code is gone.
2. **`WorkRef` gains `Repository(RepositoryId)` and keeps `Project`.** Memory ownership, work status and ancestry share one enum; Swift's `WorkReference` gains one case. *Passed over:* the earlier plan's `repository|wave|task` kinds, which dropped Project while ancestry walks through one.
3. **Tagged `WorkRef` is the Work identity.** A bare identifier waits for LOO-1199.
4. **One field type and one unsent set.** The spoke freezes a page across retries. The hub stores one high-water mark and the latest refusals per repository and sender.
5. **First exchange after naming a hub: hub's copy stands** (review finding 3, question 4 a). The joining Machine reads first, keeps the hub's copy of every record both hold, and sends only records the hub lacks; from then on only what it changes. *Passed over:* one last merge by old stamps, which keeps the deleted code alive for one use; or the joining Machine's copy on top, which puts stale fields over newer ones.
6. **The Machine server pairs repositories with the hub.** Ship review reversed the hand-bind choice for repositories with an origin. Retain the hand bind for repositories without a remote and keep existing checkout identities.
7. **Explicit `protocol_version: u32` (`PLAN_PROTOCOL_VERSION = 1`) on `plan.apply` and `plan.changes`**, exact match, error names the side to upgrade. Independent of `lf server connect`'s handshake so a hosted hub speaks the same interface. Server `REVISION` bumps (11 -> 12) separately, for the memory DTO change Desktop decodes.
8. **Sync verbs ask the server** (review finding 5; post-Pass-2 question 2 a). `lf task sync` and, on a repository without Linear or Asana, `lf wave sync` both call the local server's `plan.sync`; neither exchanges in its own process. `lf memory sync` (#2069, unreleased) is deleted. `lf wave status --sync` does not route to the hub. *Passed over:* dropping the hub from `lf wave sync`, which leaves a verb that does nothing on a trackerless repository.
11. **Moving from Git refs to a hub is two release-note steps, no code** (post-Pass-2 finding 2, question 3 a). No released lf has a hub cursor or plan refs; the migration already resets any hub row to a first read. Release notes: let both Machines exchange on the old build, install, then run `lf machine hub <machine>` right away. Edits to shared records made between installing and naming the hub take the hub's copy at the first read; new records are sent. *Passed over:* recording edits before a hub is named, new code serving one move and the rare unname-then-rename case.
12. **A Wave at the same path is the same Wave, under the hub's id** (Q40 a, headless; **surface at ship-review**). The joining Machine retires its row in favour of the hub's and moves its Tasks and notes. *Passed over:* the rename hint (two Waves where the person had one). Hard to undo by hand on a store; no wire change.
13. **Tracker rule: once sent, Linear's reading is the value; one line for a day when a send is retired** (concept review `137b2f714b` Q1/Q2, taken headless; **surface at ship-review**). Unsent edits always go out (Q2 a, matches ship review's "the later edit stands"). The notice line ship review chose stays, reworded to need no answer. *Passed over:* the review's recommendation Q1 a (show nothing), because it reverses ship review's recorded "one notice line"; on the laptop's store nearly every such line would be about identical text, so a person may prefer a. Reversible: drop the line.
9. **Run receipts are defined in `docs/dev/wire.md` only** (review finding 6). `RunReceipt` / `RunReceiptId` Rust types wait for LOO-1198, which writes and reads them.
10. **Minimal Swift DTO decoder updates only** (Desktop UX stays in LOO-1206): `WorkMemory.swift`, `WorkStatus.swift`, `RepositoryPlan.swift`, `ServerProtocol.swift`, the `WorkReference.Kind` switch arms, and removing `plan.git` lines, so `ServerProtocolTests` and `DTOFixtureTests` stay green.

## Affected surfaces and consumers

- **`loopflow-model`** (`rust/loopflow-model/src/durable.rs`, new `plan.rs`): `WorkRef::Repository(RepositoryId)`, removal of `MemoryOwner`, `WorkValue` with `ProjectStatus` / `Disposition` / `CommentContent` moved from `loopflow-storage`, `PLAN_PROTOCOL_VERSION`, `PlanApplyRequest` / `PlanApplyResponse`, `PlanChangesRequest` / `PlanChangesResponse`, `PlanRecord` (`{kind, id, fields: [WorkValue]}`), `PlanRecordKind`, `NotTakenRecord`.
- **`loopflow-storage`** (`work/ancestry.rs`, `work/edit.rs`, `sqlite/planning_write.rs`, `sqlite/plan_carriers.rs`, `sqlite/work_memories.rs`, `sqlite/task_ownership.rs`, `sqlite/task_comments.rs`, `sqlite/repositories.rs`, `sqlite/revisions.rs`, `query_plans.rs`, `SCHEMA.md`, new migration): public `WorkAncestry` on `WorkRef`, `plan_unsent` table, hub-ordered apply/import, first-exchange rule, `-- leaving:` marks for `plan_stamps` and `plan_refs`.
- **`loopflow-execution`** (`ops/plan_hub.rs`, `ops/plan_carriers.rs`, `ops/planning_sync.rs`, `ops/memory.rs`, `ops/task.rs`, `ops/task_ownership.rs`, `ops/wave_lifecycle.rs`, `ops/tracker_events.rs`, `ops/session_move.rs`, `machine/wire.rs`, `machine/task.rs`, `prompt/mod.rs`): `PlanCarrierClient` trait + `PlanConnection`, `ServerOperation::PlanSync`, removal of all direct hub/carrier network calls from CLI/hook/Graph paths, deletion of `ops/plan_git.rs`.
- **`loopflow` CLI & server** (`server/plan_sync.rs`, `server/service.rs`, `server/maintenance.rs`, `server/subscriptions.rs`, `server/schema.rs`, `lf/commands/memory.rs`, `lf/commands/tracker.rs`, `lf/commands/machine.rs`, `lf/commands/waves.rs`, `lf/commands/write.rs`): server-owned plan-sync worker watching `StoreChanges` + periodic pull + `plan.sync` dispatch; CLI `lf task sync` calling the local server's `plan.sync` (`lf memory sync` removed); `lf machine hub` waking the local server best-effort.
- **DTO fixtures & Swift decoders:** `tests/fixtures/dto/server_schema.json`, `rust/loopflow-execution/tests/fixtures/dto/server/memory_reading.json`, `tests/fixtures/dto/subscribe_frames.json`, `swift/Loopflow/Models/{WorkMemory,WorkStatus,RepositoryPlan}.swift`, `swift/Loopflow/Services/ServerProtocol.swift`, minimal compile updates in `WorkModel.swift` / `RepositoryPlanView.swift` / `WorkMemoryView.swift`, and `swift/LoopflowTests/{ServerProtocolTests,DTOFixtureTests}.swift`.
- **Docs:** User docs drafted in place (`docs/work.md`, `docs/agent-api.md`, `docs/ops.md`, `docs/glossary.md`, `docs/security.md`, `docs/config.md`, `README.md`, `docs/index.md`); developer docs remain for Pass 1 (`docs/dev/wire.md`) and Pass 4 (`docs/dev/planning.md`, `docs/dev/reference.md`, `rust/loopflow/src/server/README.md`).

## Absent and error states

| Condition | Behavior |
|---|---|
| Machine is its own hub | It orders its local writes and serves its hub line. A repository sync needs no SSH to itself. Its Machine server still exchanges with any live rentals. |
| Hub unreachable or stopped | Local writes, reads, launches, and Graph steps never talk to the hub and succeed immediately. Server sync loop records `error` and `failing_since` on `plan_carriers`, backs off (2s -> 60s), and sends every field in `plan_unsent` automatically when the hub returns. |
| Hub newly named on a Machine already holding the plan | First exchange reads the hub's changes first. The spoke sends missing records and any PR publication the hub lacks. |
| Hub lacks checkout for `repository` | The spoke prepares the checkout through the Machine connection, then retries the exchange. Clone failures and identity conflicts show on the hub line and only that repository backs off. Without an origin, the hub line gives the manual bind step. |
| Plan protocol version mismatch | Hub rejects with `ErrorCode::Incompatible` (and client validates response version too): `hub speaks plan protocol vH, client speaks vC; upgrade the hub` (if `C > H`) or `upgrade this Machine` (if `C < H`). No partial writes. |
| Local server stopped during `lf task sync` with a remote hub | Command fails with `only the Machine server syncs with a hub: Loopflow server unavailable; check lf server status …: Connection refused`. Ordinary local writes and reads work while the server is stopped. |
| Dropped `plan.apply` reply after hub commit | The spoke retries the staged page at its original sender sequence. The hub returns the saved refusals and leaves intervening edits in place. |
| Unregistered repo / missing store on `lf memory list` | Returns empty list (`selected: null`, `entries: []`) without creating a store or provisioning a `RepositoryId`; explicit `--wave`/`--task` errors with `No Work is registered in this checkout`. |
| Unknown `WorkValue` field or malformed record | Rejected as `InvalidData` (no silent field dropping across incompatible versions; exact protocol version governs schema). Record targeting another repository is rejected by `owner_belongs_elsewhere`. |

## Operational boundary

- **Local write & launch latency:** 0 ms hub I/O on CLI writes, reads, hooks, and agent launches.
- **Sync wake latency:** The server's `StoreChanges` watcher wakes on local planning commits. The held spoke-to-hub and hub-to-rental connections deliver changed nudges. Reads use the saved cursors after a nudge, a connect or reconnect, or a slow fallback poll. Bound checkouts can receive their first Work while empty.
- **Backoff:** Exponential per-hub (on transport failure) and per-repository (on repository-level error): 2 s -> 4 s -> 8 s -> 16 s -> 32 s -> 60 s cap; cleared immediately on explicit `plan.sync` or successful exchange.
- **Message budget:** `BUDGET = MAX_MESSAGE / 2` (512 KiB) per `plan.apply` / `plan.changes` page, staying inside control-connection limits without upload tickets.
- **Scale:** Designed for 10,000+ recorded Tasks and hundreds of concurrent agents sharing one SQLite WAL lock. `plan_unsent` has at most 1 row per `(record, field)`, keyed by `(repo, owner_table, owner_id, field)`. All new queries are verified in `query_plans.rs` (`EXPLAIN QUERY PLAN`).
- **Concurrency:** Single server plan-sync worker serializes exchanges per repository (no multi-process file-lock contention from CLI/hooks).

## Security and privacy

- **Data boundary:** The plan plane carries Work metadata, memory, comments, ownership markers, and tracker links. Plan uploads identify the repository and sending Machine and carry the sender sequence. Session history travels only through the existing rental copy path to the renting hub. Live rental Session bytes go through SSH ProxyJump. Credentials, checkout paths and launch profiles stay out of the plan plane.
- **Process boundary:** Only the Machine server opens SSH for plan exchange. Live rental attachment uses a separate SSH connection to the owning endpoint.
- **Repository isolation:** `plan.apply` and `plan.changes` resolve `repository` via `repository_plans` and reject any record whose existing owner belongs to a different repository (`owner_belongs_elsewhere`).
- **Transport auth:** Uses existing SSH route authentication and `EXPECTED_MACHINE_ID_ENV` verification (`lf machine add`). No new listening ports, credentials, or hosted endpoints.
- **Review gate:** Run `lf security-review` on the branch diff before delivery to verify secret/transcript non-leakage, cross-repo isolation, and untrusted input validation in `plan.apply`.

## Exclusions

- Collapsing SQLite `waves`, `projects`, and `tasks` tables into one `work` table.
- Representing tracker links as standalone records.
- Hosted hub service, accounts, sign-in, or per-Work access control.
- Desktop UI/UX changes (LOO-1206), beyond minimal Swift DTO decoder updates required by shared fixtures.
- `RunReceipt` Rust types and rows (defined on the wire page here; LOO-1198 writes and reads them).
- Claims (`task_ownership::next_order_in`) keep ordering by the writer's clock; `docs/dev/wire.md` names them as the one exception to hub order.

## What goes

**Removed files and modules:**
- `rust/loopflow-execution/src/ops/plan_git.rs` (entire Git-ref plan carrier and its tests).

**Removed types, functions, and paths:**
- `loopflow_model::durable::MemoryOwner` (replaced by `WorkRef`).
- `loopflow_storage::work::edit::{StampedRecord, StampedValue}` (replaced by `loopflow_model::plan::PlanRecord`; `WorkValue` moves to `loopflow-model`).
- `lf memory sync` (#2069, unreleased).
- `loopflow_storage::sqlite::plan_carriers::{Carrier::Git, plan_ref_tips, record_plan_ref, plan_read}`.
- `loopflow_storage::sqlite::planning_write::{stamped, stamp, stamps, next_at, CLOCK_MS}` (LWW timestamp merge path; `task_ownership::next_order_in` uses wall-clock ms + `latest` directly).
- `loopflow_execution::ops::plan_carriers::{before_first_read, before_claim, look_first, after_command, poll_owned, send, read}` (replaced by server-owned `server/plan_sync.rs` + `ServerOperation::PlanSync`).
- `rust/loopflow/src/server/maintenance.rs` Git plan polling (`plan_git::exchange_unowned`).
- `GitCarrier` and `PlanCarriers.git` in `rust/loopflow/src/lf/commands/tracker.rs` and `swift/Loopflow/Models/RepositoryPlan.swift`.

- `CarrierScope`, tracker-owned record refusals and the scope-change reset.
- Tracker sign-in and Wave tracker connection during rental preparation.
- The separate PR link queue call and its stale status line.

**Tables and columns marked leaving (additive migration, dropped after staging window):**
- `plan_stamps` (`-- leaving: plan_stamps LOO-1187`).
- `plan_refs` (`-- leaving: plan_refs LOO-1187`).
- `plan_carriers.scope` and `plan_carriers.sent_seq`.

**Left outside the repository (name in release notes):**
- `refs/loopflow/plan/*` on each remote and `refs/loopflow/plan-seen/*` in each clone stay behind; release notes say how to delete them.
- A Machine that keeps itself as hub holds its plan locally. Cross-Machine sharing needs both Machines to use the same hub.

**Behavior and data that must survive:**
- Existing `waves`, `projects`, `tasks`, `task_comments`, `work_memories`, and `repository_plans` rows across upgrade.
- Linear and Asana tracker sync (`tracker_actions`, `tracker_events`). The hub takes over the provider calls and extends plan exchange to tracker-bound changes and tracker events in Pass 10.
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

### Pass 3 complete (`7a235d76fa`): The Machine server owns hub exchange, wakes on saves, polls bound repositories, and retries; explicit sync uses the local socket.

The two-Machine outage and lost-reply check passed, as did the hub steer, independent claims, and move to an unbound hub checkout. The pending-field probe used its primary key and averaged 0.14 ms across 100 repositories and 10,000 pending fields. The hub protocol, CLI parser, schema, and documented-command checks passed.

### Pass 4 complete (`739312c4ad`): Outage acceptance, Wave import validation, and wire and upgrade docs.

Two isolated Machine servers proved local Graph completion during a hub
outage, automatic delivery after restart and a lost reply, convergence of the
same note in both edit orders, and zero Git plan refs. Store checks used
skewed memory timestamps. Claims, steer delivery, and Task moves still worked.
The [security review](security-review.md) found and fixed missing Wave name
and cycle validation on imports. At 10,000 rows the ancestry check used the
Wave primary key and averaged 0.014 ms. Focused Rust, website, and architecture
checks passed. The full Rust, Desktop, and iOS matrices stay with CI.

The rollout from Git refs is in `release/unreleased/DECISIONS.md`.

### Pass 5 complete (`4c79104625`). Tracker and memory carry one nullable `hub` field.

### Pass 6 complete (`bf52173d22`): A fresh hub clones and binds on first exchange. The CLI Wave demo, clone failure, identity conflict, no-origin recovery, Task move, outage, and lost-reply checks passed.

### Pass 7 complete (`e392b2b75d`). The CLI demo covered local sync with no server, exchange with mini and clearing back to the local hub. Tracker and memory carry the same hub ID and status line. All 68 selected Rust checks and five Swift checks passed. Full matrices stay with CI.

### Pass 8a complete (`7a2d1bbe38`). A three-Machine fixture with a stand-in provider proved hub-owned by-hand creation, cap and deadline delivery, and a receipt without the SSH route. Rental recovery, Rust protocol and 28 Swift protocol checks passed.

### Hub template commands complete (`30cc863535`). The laptop adds, lists, changes and removes templates on the selected hub over SSH. The three-Machine rent fixture, local listing and four documented-command checks passed.

### Pass 8b complete (`64a5ef085b`). The hub exchanges the whole trackerless repository, replays frozen uploads and drains plan and history before give-back.

The three-Machine fixture used a prepared rental checkout. It verified Task
delivery inside and outside the Wave, including a cross-Wave follow-up, then
stopped the laptop server and verified delivery to mini and a final copy of
the plan and Session before deletion. The replay and paged first-read checks
passed. With 10,000 rentals and ten live, the live-rental lookup scanned the
partial index in 7.1 µs per read. The rental binding lookup used both indexes
in 2.1 µs per read. Full suites stay with CI.

### Pass 8c complete (`86f7bd9a6a`). `rental.place` and `rental.end` run on the hub; `lf machine login <provider> <rental>` goes to the hub over SSH. The three-Machine fixture rents with a real `lf task run --rent` from the laptop (hub clones its checkout onto the rental and starts the Task once), gives back a hub-held rental from the laptop, and keeps cross-Wave delivery, the laptop outage and the final drain.

### Pass 8d complete (`9e8cf1751a`). The three-Machine fixture checked Graph selection, the requested starting step, Session preparation and follow-on Task dispatch through mini, lease-token redaction in the login probe, and final drain. Real OpenSSH reached a loopback rental through the jump and refused a changed host key. Schema, dispatch, direct-resume, and documented-command checks passed.

### Pass 9 complete (`63e07dd24b`). Held `plan.watch` requests woke ordinary cursor exchanges across both SSH links within the eight-second fixture window. Reconnect drained offline edits and lost-reply replay kept the hub's later edit. All 21 focused Rust and 28 Swift protocol checks passed. At 10,000 change rows SQLite read the last row in about 1.5 µs. Full suites and Clippy stay with CI.

### Pass 10a complete (`694ae05ef7`). The Task's current published PR is a protocol 1 field (Q32) and travels through the existing full-plan exchange. The two-Machine CLI test saw it open, then merged after reconnecting. The PR backfill retained all three phases and skipped historical and unpublished PRs. Rust schema, DTO, replay and index checks and the Swift roadmap decoder passed. At 10,000 Tasks, the 100-Task link read took 134 µs and the prior-publication lookup took 2 µs, both using primary keys.

### Before the tracker cutover

- The last published PR survives first exchange and a new draft (`ab66c04bb3`, Q37). Rental keys resolve on the Machine that owns the rental (`c0ae0f46e5`, `8b08af783a`, Q39).
- Same-path Wave adoption (`872088b1ac`, Q40 a, for ship review). A replica reopened mid-read kept its running Graph attached to its Task and resolved it under the hub's Wave. The previously conflicting tracker Project link, Tasks, child Wave, and notes converged. The two-Machine CLI passed with independently registered Wave IDs. Moving and queuing 100 of 10,000 Tasks took about 10 ms using indexed lookups.

### Pass 10b complete (`1ac1ae669a`). The hub carries the whole plan and sends tracker actions.

Task identity shipped in the preceding pass (`38f8cb9077`). Tracker receipts,
peer routing and Session links use the same ID. The overlapping Linear read
and spoke upload still end with one Task and no refusal. The new checks cover
an offline creation on Linear and Asana, live and settled PRs, receipt replay,
and a later Linear edit reaching the spoke. The independent Wave, outage and
three-Machine rental fixtures passed. A private Machine queued an uploaded
Task and its PR link for Asana with the tracker pass. At 10,000 synthetic
Tasks the authority and rank point reads took about 2 µs each and the indexed
100-Task Project order took 47 µs. Live tracker delivery and broad CI remain
to be checked.

**Manual cutover.** Run `scripts/rekey_linear_tasks.py` on both stopped stores.
The earlier snapshot run rewrote 533
laptop Tasks, including 2,152 comment references and 5,871 history references.
A private Machine's cursor reset and its backup retained the old cursor.
The live pair still needs the cutover. [Release instructions](../release/unreleased/DECISIONS.md)

Demo: mini has registered `flow` itself (no committed id) and starts without
its Linear Tasks. The laptop holds `flow` under another id with three unpublished
Tasks, two notes and published PR lines. Mini's first Linear read can meet the
laptop's upload halfway through. `lf machine hub mini`: the laptop's Tasks and
notes appear under mini's `flow`, `lf repo tracker` reads `Hub mini.` with
nothing refused, PR lines appear on mini and Linear receives no link for
settled PRs. Then a spoke edit reaches Linear from mini, a Linear edit reaches
the laptop, and a PR opened during a mini outage links once. Asana uses the
same path. The existing fixtures all share Wave ids (a fresh hub clone has no
stored Waves), so this needs a hub that registered the Wave itself.

### Pass 10c complete (`9491bd36c8`). Tracker status, answers, and exact Task sync reach the hub by repository ID.

The two-Machine CLI fixture showed the laptop's temporary Task identifier in
its unsent list, displayed mini's missing Linear sign-in, and answered mini's
lost lines from the laptop. Task sync returned the same Task as `LOO-42`.
The outage and replay demo, four command documentation checks, and 16
served-write, schema, and local tracker checks passed. Live Linear and Asana
delivery and the stopped-store laptop/mini cutover remain for ship review.

### Replay verification

The two-Machine test dropped the reply after the hub committed the laptop's
memory edit, saved a second edit on the hub, and observed the second edit on
both Machines after retry. Storage checks also covered an older sequence and
a replay with refused records. Both sequence lookups used their primary keys
and averaged about 2 µs with 10,000 rows in each table.

## Review targets

Set by the concept review at `137b2f714b` (read at `73abeb2001`, no tests run). The next pass must make these true:

1. **One tracker rule on every Machine.** An edit not yet sent is always sent; sent and Linear shows it, confirmed; sent and Linear still shows the baseline, sent again; sent and Linear shows anything else, Linear's value stands and the action is retired with a reason. Same result typed on mini, on a self-hub, on the laptop as spoke and on a rental. Checks: both arrival orders at mini; a matching read confirming a send while a newer edit is queued, which then goes out; a re-rendered description (Linear's markdown echo) neither asking nor dropping the next edit; a tracker write between mini's read and its send ending with the sent value. Run for both hub placements, Linear and Asana.
2. **No question left.** `hub_ordered`, the separate spoke enqueue road (`enqueue_spoke`, `send_spoke_order_in`), `ActionPhase::Conflicted`, `LostAnswer`, `retire_changed_again`, `lf repo tracker answer`, `lf task sync --keep-theirs/--use-mine`, Desktop Keep / Use mine and their protocol cases are gone (`conflict_json` marked `-- leaving:`). The migration retires open lost lines with a reason (56 on the laptop). Exact Task sync by shared ID stays.
3. **A retired send shows one line for a day, with nothing to answer** (keeps ship review's "one notice line"; see choice 13).
4. **A Daytona lease never appears as a route.** The hub stores a credential-free alias as `Machine.route` and keeps the token in private connection configuration; `a_rental_requested_on_the_laptop_is_created_and_recorded_on_the_hub` checks the stand-in lease is absent from `lf machine list` (text and JSON) and from connection failures.
5. **`plan.apply`, `plan.changes` and `plan.tracker` refuse the mobile carrier** like `plan.watch` and `plan.replica`, checked in the existing mobile carrier tests.

Earlier targets (one Linear issue is one Task; the plan carries what a tracker is told; the hub carries the whole plan; tracker commands act on the hub) stay met.

### Pass 10e complete (`7b4ddea884`). The CLI and Desktop subscription read mini's saved tracker queue during an outage, explain config mismatches, and leave tracker answers and exact Task sync on SSH.

Q46 was chosen headless and goes to ship review. Both two-Machine fixtures
passed, including the offline CLI read within three seconds and the
subscription's saved queue with mini stopped. Schema, server startup,
trigger coverage, carrier storage, query plan and command documentation
checks passed. The tracker reading lookup used the primary key and averaged
2.25 µs in an in-memory SQLite store with 10,000 carrier rows. The moved
cutover script passed a temporary store and history rewrite with verified
backups and zero changes on the second run. `docs/work.md` places lost lines
on the hub or self-hub. Live tracker delivery, the live pair's cutover and
the full suites remain for CI and ship review.

### Live cutover

- **Hand cutover on the real pair**: 533 laptop Tasks still carry an id that
  differs from the issue's; both Machines run 0.16.0, neither has a hub set,
  mini last written 25 November.

### Pass 11a complete (`d38a4a2ef`). Machine-wide hub status, clear-hub queue, tracker age, memory and config output, and immediate tracker visibility for uploaded Tasks (f2–f5, f7).

### Pass 11b (next): one tracker rule, no lost lines, and the two security fixes

Built so far in 11: hub outage line, clear-hub queue, tracker age, memory/config output, immediate tracker visibility (11a), and a two-Machine test that naming a hub leaves Task runs, Graph steps and chats on the laptop (`3f680434be`, documented in `docs/work.md`). Not built: the same-field rule.

**What the store taught.** The laptop (0.16.0, its own hub) has 56 open lost lines, oldest 18 November. 54 of 55 description lines hold Linear's markdown re-rendering of the text lf sent, not a coworker edit. The hub-ordered branch at `tracker_actions::reconcile_in` (`tracker_actions.rs:877-908`) retires a queued spoke action on any newer differing reading without checking whether it was sent, so the echo of a first quick edit can drop the second (read, not reproduced). Generalising that branch, as Pass 11b first planned, would spread both faults.

**Shape.** Two orderers: the hub orders the plan between Machines; Linear orders what Linear holds; toward Linear the hub delivers. Start from `planning/rules.rs::field`: `adopt` becomes a retire with a reason; then delete the `hub_ordered` branch in `reconcile_in` and `planning_order.rs`, then the answer path out to the CLI, server protocol, Swift and docs (about 160 mentions). Keep lost-reply handling (look, resend, confirm on match), send order per Task, rate-limit holds, deletion restored in the tracker, and the adopted-state Task event. Desktop tracker DTO loses one phase; plan protocol unchanged. Then the Daytona alias (security finding 1) and the mobile-carrier refusal (finding 2).

**Dropped on purpose** (cannot be kept without conditional writes, which neither Linear's GraphQL update nor Asana's task PUT offers): "Linear never receives a value older than one it shows" and a notice naming every replaced value. Counterexample kept for ship review: mini offline an hour, a coworker renames the issue, the queued older title replaces it; Linear's history keeps theirs.

**Live cutover after land (Q3, revised):** after merge the Task conversation rekeys both stopped stores with `scripts/rekey_linear_tasks.py`, runs `lf machine hub mini` on the laptop, checks live Linear delivery from mini, then deletes the script (Q2).

Verification so far: local launches, hub reconnect and replay, hub-owned rentals, four documented-command checks. The shallow checkout uses the merged migration order from Pass 6. Full suites stay with CI.

## Deferred findings

- **Wave adoption serves a case this pair lacks** (review note A): all five
  Wave ids, including `flow`, already agree on laptop and mini. Choice 12 stays
  for ship review as the answer for two Machines that each make a Wave of one
  name before exchanging.
- **A Project's id is worked out two ways** (note B): `ProjectId::for_wave` and
  the Linear Project's UUID; adoption does not match a hub Project under another
  id for that Wave. Mini has no Projects; belongs with LOO-1199.
- **Mini's store was last written 25 November** (note D): the first real
  exchange with this laptop is still ahead.
- **Two differently named Waves connected to one Linear Project on two
  Machines** (concept review question 2; Q41 a, taken headless): the hub's
  link field stands like any other, applied so the old link is cleared before
  the new one is set. Needs two disagreeing `lf wave plan connect` commands;
  speculative for one person. Would take: ordering the link clear before the
  set in the import, and a storage test.
- **A path matches one hub Wave and the Linear Project another**: follows from
  the case above; note, no fix.
- **`flow` has no committed `id:` in this repository**: committing one makes
  it agree on the next pull regardless; outside this Task.
- **`sender_machine` is self-reported** (note N): right over your own SSH login; LOO-1188's hosted hub must take it from the signed-in connection.
- **Hub tables key a repository two ways**: `plan_carriers`, `plan_unsent`, `plan_changes` by checkout path; `plan_outgoing`, `plan_received` by repository id. The older three move with LOO-1199's storage collapse (note F).
- **`plan.sync` with a null directory means "reread the hub setting"** (note H). Dropping it deletes `plan_hub::wake`, the reload flag and a nullable field, at up to 15 s before the first exchange after `lf machine hub`. Local socket only.
- **Launching on the hub needs the laptop's server** (note K, `lf/commands/ssh.rs:517`); it fails with the server-not-running message. Says how to fix it.
- **Unsent count before the first read is the whole plan** (post-Pass-2 note A): `lf repo tracker` can read thousands unsent for one exchange, then send nothing. Cosmetic; lasts one exchange.
- **`scope_defaults.rs:52-61` walks Wave parents itself** (note C): folds into `WorkAncestry` with LOO-1199's one parent relation. `DefaultScope` stays, being narrower in a true way.
- **Four parent field names on the wire** (note E): `wave_parent`, `project_wave`, `task_project`, `task_parent`; LOO-1199 makes them one with a protocol bump. LOO-1199 should land before LOO-1188.
- **The hub must hold a clone of every repository it carries** (note F): plan rows are keyed by checkout path, so a hosted hub can't work this way. Storage collapse, outside this Task.
- **`lf task run --rent` returns at two moments** (review note A): once the Task starts with a remote hub, after the Graph with a local one (choice 26). Would take one line in the command's output.
- **Two roads to the hub for rental commands** (note B): SSH `lf` for templates and sign-in, server operations for rent/place/end/route. Tracker commands take the SSH road.
- **`plan.replica` is the exchange turned around** (note C): `docs/dev/wire.md` could say only `plan.apply`, `plan.changes` and `plan.watch` are the carrier interface a hosted hub speaks.
- **`task_prs` history does not travel** (review counterexample): stacked PRs, CI readings and merge bookkeeping stay on the Machine that ran the Task; the PR field is the current PR's line only.
- **Two PR shapes on a Task snapshot** (review note A): `pr` (this Machine's PR
  work, null where the Task did not run, `PrPhase`) beside
  `reference.pull_request` (the shared line, `PublishedPrPhase`). Honest
  difference; LOO-1206 should read the shared line in Desktop.
- **Both Machines published a different PR for one Task before ever
  exchanging**: the hub's stands at first read. Speculative; no fix.
- **Edits queued for Linear on the laptop at the moment mini takes over** take
  the hub's copy at the first read (review note D). Needs Linear unreachable at
  that minute.
- **Unnaming then renaming a hub** reopens the first-read window: unsent fields are recorded only while a hub has been read (`plan_carriers.rs:176-181`).

- **Which tracker a repository uses lives in mini's working tree** (note A):
  the mismatch notice asks for a `git pull` on mini. Moves to a plan field with
  LOO-1199's protocol bump.
- **`plan.tracker` runs and writes the carrier row after every exchange**
  (note D): one request and one small write per repository per poll.
- **"Send now" has two names** (note B): bare `lf task sync`, and `lf wave
  sync` on a trackerless repository; the bare form is new on this branch, so
  the name is free until release. Q9/Q12 for ship review.

- **"My hub" is two records** (review note A): `plan_hub::carries_tracker`
  reads the config key and the `plan_carriers` row because a rental has no
  config. Writing the hub into a rental's config at placement would leave one
  source; speculative gain.
- **Naming a hub retires open lost lines with queued edits** (note B,
  `tracker_actions.rs:365-377`). Needs a lost line open at cutover; vanishes
  under Q45 a.
- **An Asana item keeps the id of a locally made Task** (note C,
  `linear_events.rs:662-665`). Safe while only the hub reads Asana; no Asana
  rows in either store.
- **`hub.is_local()` on 25 non-test lines** (note E).
- **"Carrier" is a code word with one value** (note C): `plan_carriers.carrier` is `hub` on every live row; folds into LOO-1199's storage collapse.

## Done when

On a laptop and a second Machine named as hub, a Wave, a Task, and a memory note made on one appear on the other through the hub alone, with the Git-ref exchange deleted and never running; two edits to the same note made on both Machines end in the hub's order on both (independent of wall clocks); stopping the hub leaves local work and launches unaffected, with unsent records draining automatically once the hub returns; a plan protocol version mismatch fails with an error naming which side to upgrade; after a lost reply and an intervening edit, replay leaves the newer edit on both Machines; `MemoryOwner` is gone in favor of the tagged `WorkRef` and one public `WorkAncestry` walker; and `docs/dev/wire.md` specifies all three wire planes. When a hub starts without the repository, naming it and creating a Wave on the laptop brings the Wave to the hub without a setup command there.

Every Machine resolves a hub, including a fresh Machine. With mini as hub, mini creates a rental requested from the laptop and holds its provider credentials, cost cap and deadline guardian. An agent on the rental files a Task in its Wave, which appears on the laptop within seconds. A Task filed on the rental outside its Wave appears on the laptop. The laptop can resume the rental's Task Session through SSH ProxyJump. Mini keeps taking rental edits and collecting Session history while the laptop sleeps, and waits for the rental's unsent plan records and final history copy before give-back. Killing a held connection loses no writes.

With mini as hub and Linear connected, a Task edit on the laptop reaches Linear only from mini. An edit in Linear reaches the laptop through mini. Stopping mini queues the laptop's tracker edits until it returns. Asana uses the same hub-owned path and tracker errors appear on the hub line. Both hub placements use the same rule for competing edits with the tracker.
