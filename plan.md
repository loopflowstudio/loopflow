# Abandon runs where the Work is held (9819e8)

Indivisible change, one PR: Rust routing + peer test, Desktop gate, docs.
Flow for the build: `desktop` (it touches `swift/LoopflowMac/Work/`; no new
controls or layout).

## Problem

`work.abandon` is `Runs::Here`. Abandon does two things with different reach:

- **The decision** (`abandon_task_now`: canceled, children settled) is a plan
  fact and syncs to every Machine.
- **The consequences** read only the store of the Machine that ran it: the
  "still stopping" refusal (`work_local.stopping_sessions`), the live-descendant
  refusal (`live_abandon_refusal`), closing conversations and shells, closing
  the PR, deleting branch and checkout, and the `retained` sentence.

So abandoning from this Mac a Work that Mini holds cancels it with none of
Mini's refusals, answers `retained: null` ("clean") while Mini's Run, checkout,
branch and PR all stand, and leaves Mini to catch up when the plan syncs and
its hourly `lf machine cleanup` pass finds the finished Task
(`pending_retirements`). Desktop's cached-only guard is a guess at "the holder
is offline"; it doesn't name the holder and does nothing when the holder is
connected.

## Decision: route, don't document

Plan-only cleanup is not a settled state worth surfacing in the sheet: it would
tell someone "canceled, and Mini will notice within the hour" when Mini is one
hop away and can answer truthfully now. Route the write.

## What to build

**Experience.** Abandon goes to the Machine holding the Work, else runs here.
The holder's refusals stop it before anything is written; the holder's cleanup
sentence is the Notice. If the holder can't be reached, Abandon refuses and
writes nothing, here or there. Unheld Work (never started, released, rental
given back) abandons on this Mac exactly as today.

### Rust

1. `server/catalog.rs`: a new address,

   ```rust
   /// The Machine holding the Work's claim, else here.
   OnHolder,
   ```

   and `write("work.abandon").fresh_peer().runs(OnHolder)`. Not `OnHub`:
   `remote_ownership_writer` answers the hub for unclaimed Work on a spoke
   (`Reading::route(.., hub)` → `claimed: false`), and abandoning unstarted
   Work must not need the hub online. Not `OnWork`: that requires a `machine`
   wire field (`runs_matches_the_address_each_kind_takes`), and a caller has no
   business pinning where an abandon lands. **No wire change.**
2. `loopflow-execution/src/machine/task.rs`:

   ```rust
   /// The other Machine holding this Work's claim. A move from here that has
   /// not arrived leaves it here.
   pub fn remote_holder(work: &WorkId) -> Result<Option<TaskExecutionRoute>>
   ```

   = `remote_ownership_writer(work)` kept only when
   `route.source == TaskExecutionSource::Owner`.
3. `lf/commands/write.rs`: `Write::remote()` gains
   `Runs::OnHolder => remote_holder(work)?`; the `run` match's pass-through arm
   and `schema.rs`'s address test gain the variant (`work_id` yes, `machine`
   no). `run_for_peer` already checks `require_peer_task` for `WorkAbandon`.
   Forwarding carries the idempotency key like `work.claim`; `abandon_task_now`
   is repeat-safe.
4. `lf/commands/mutation.rs` (`lf work abandon`): send the same way instead of
   calling `task_abandon` in-process when `remote_holder` names a peer, so CLI
   and Desktop cannot disagree. `--force` and `--reason` are CLI-only today and
   not on the wire; when the holder is remote, forward the whole command over
   SSH (`work_route::forward`: add `TaskCommand::Abandon { issue, .. }` to
   `launch_task`, gated on `remote_holder`) rather than widening the DTO.
5. Nothing changes in `ops/task/lifecycle.rs`. Sync-driven cleanup on a
   Machine that learns of an abandonment stays: it is still how descendants
   held on a third Machine, and teammates' Machines, converge.

### Desktop

`WorkStore.endRoute(.abandon, for:)` drops the cached-reports heuristic:

```swift
let holder = projection.work(id)?.owner?.machineId ?? localMachineId
guard let holder, isLive(holder) else { return .offline(holder) }
return .live
```

`offlineReason` already names that Machine ("Mini is offline."). Delete the
`nil`-machine branch's only producer if nothing else returns `.offline(nil)`
for endings (then `No live Machine reports this Work.` goes too, with its test
and its line in `docs/surfaces.md`). The confirmation sheet is unchanged. The
server stays the authority: a holder that moved or dropped between gate and
write surfaces as the existing refusal Notice.

### Docs

- `docs/surfaces.md` triage bullet: "**Abandon…** runs on the Machine holding
  the Work, or this Mac when none does. It stays disabled while that Machine is
  offline."
- `docs/server.md` operations table: split `work.abandon` out of the "ID-only
  planning mutations" row; say where it runs and that an unreachable holder
  answers `unavailable` with nothing written.
- `docs/work.md` End Work: one sentence on the CLI following the holder.
- `release/unreleased/`: behavior note (no protocol bump).

## Delete — do not maintain

- The cached-only branch in `endRoute` and its fixture-transport tests from
  #2554. Must survive: Complete needs only this Mac; Pause's route.
- Any doc sentence saying Abandon "runs on this Mac".

## Constraints

- Never fall back to a local write when the holder is unreachable — an
  unavailable Machine is not stopped. Mirror
  `served_ownership_routes_to_its_writer_and_never_falls_back_locally`.
- A forwarded request runs where it arrives; the holder never forwards onward.
- `work.complete` stays `Here` (out of scope; #2554 wants it offline-tolerant).

## Verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test machine_commands served_abandon < /dev/null
cargo test -p loopflow --lib server::schema:: < /dev/null
```

New `served_abandon_runs_on_the_holder_and_never_falls_back_locally`
(beside the ownership test, same `task_on_mini` fixture):

1. Task claimed on mini with a checkout; `work.abandon` to the laptop socket →
   mini's Task is canceled and its Workspace retired; the answer is mini's
   `AbandonOutcome`.
2. Mini's `work_local.stopping_sessions` set → refusal text reaches the laptop;
   both stores still open.
3. `ssh` stub exits 255 → `unavailable`; both stores still open.
4. Unclaimed Task on a spoke with the hub unreachable → abandons locally.

Swift: `WorkStoreTests` — holder offline disables with its name; holder live
enables even when this Mac's report is cached; unheld Work follows this Mac.

Demo: two Machines, Run live on mini; Abandon from Desktop on the laptop;
`lf machine state` on mini drops the Work at once (or shows its retirement
sentence), and the Notice on the laptop carries that sentence.

## Slices (riskiest first)

1. `remote_holder` + test case 4 — proves the claimed/unclaimed split is real
   (the one fact this design assumes from reading `route_in`, not from a run).
2. Catalog row, `remote()` arm, schema test, peer test cases 1–3.
3. After a forwarded abandon, check the laptop's `work.ls` shows the Work ended
   without waiting for periodic sync, as `work.claim` does; if it lags,
   Desktop's `pendingEnded` hold already covers the row until revisions catch
   up — confirm rather than build.
4. CLI forward.
5. Desktop gate, tests, docs, release note.

Wave: flow (already placed). Open assumptions are in `questions.md`.
