# Route `work.abandon` to the holding Machine (9819e8)

Indivisible change, one PR on the `desktop` flow: Rust server & CLI routing,
schema metadata regeneration, Desktop gate and sync-aware hold, docs, and
release note. No wire shape change and no protocol revision bump.

## Outcome & demo

Abandon runs on the Machine holding your claim on the Work, or on this Machine
when none does (unclaimed Work, released rentals, Areas, or Work claimed by a
teammate). When a connected peer holds the Work, that peer enforces its own
stopping-session and live-descendant refusals before writing anything, retires
its checkout/branch/PR immediately, and returns its exact `AbandonOutcome`
sentence. When the holding Machine is unreachable, Abandon refuses with
`unavailable` and writes nothing on either Machine. Desktop disables Abandon
only when the target Machine is offline and names that Machine.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test machine_commands served_abandon < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib server::schema:: < /dev/null
```

The `served_abandon_runs_on_the_holder_and_never_falls_back_locally` test runs
the two-Machine fixture (`task_on_mini`) end to end: abandoning via laptop's
server socket and via `lf abandon` / `lf work abandon` cancels the Task and
retires the checkout on mini, surfaces mini's `stopping_sessions` refusal and
`AbandonOutcome.retained` sentence to laptop, refuses with `unavailable`
without writing locally when SSH exits 255, and abandons locally when Work is
unclaimed on a spoke with an unreachable hub or claimed by a teammate.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `Runs::OnHolder` (`server/catalog.rs`) | **survives** (new) | Routes a Work write to the Machine holding your claim, else here. Cannot collapse into `Runs::OnHub` (routes unclaimed spoke Work to the hub via `owning_machine`) or `Runs::OnWork` (requires a `machine` wire field; callers must not pin where abandon lands). |
| `remote_holder` (`loopflow-execution/src/machine/task.rs`) | **survives** (new) | `remote_ownership_writer(work)` filtered to `route.source == TaskExecutionSource::Owner`. The one definition of "another Machine holds your claim, after any in-flight move settled": `remote_holder_in(&SqliteStore, &WorkId)` holds the rule, `remote_holder(work)` opens the registry for the server (`Write::remote`), and the CLI (`work_route::forward`) calls `remote_holder_in` with the store it already has. Neither caller spells `source == Owner` or the move check itself. "Holder" here is the claim's holder (storage `holds(...)`), not Desktop's attendance `holders(of:)`; the `Runs::OnHolder` doc comment says "your claim". |
| `work.abandon` wire DTO & `AbandonOutcome` | **survives** (unchanged) | Existing `{ work_id, children }` → `{ label, retained }` shape needs no new fields; `server_schema.json` updates only `x-runs` (`here` → `on_holder`). |
| Cached-only branch in `WorkStore.endRoute` | **deleted** | Replaced by checking `isLive(target)` where `target` is your holding Machine (`owner == routes[id]`) else `localMachineId`. |
| `"No live Machine reports this Work."` (`WorkStore.offlineReason(nil, for:)`) | **deleted** | Its only multi-Machine cached producer is deleted; `nil` now only means `localMachineId` is not yet known (`"This Mac is offline."`). |
| `WorkStore.pendingEnded` abandon hold | **collapsed** | Every abandon holds as the existing `RevisionFencedWrites.Phase.unconfirmed` until this Mac's `work.ls` drops or ends the row, wherever it ran. Desktop never compares a peer's `planning` counter against this Mac's `work.ls` counter, and never guesses which Machine answered. |
| `confirm(…, on machine:)` (first draft of this plan) | **deleted before built** | Chose between two hold rules from Desktop's guess at where the server routed. The answer carries no Machine, so a wrong guess brought the cross-Machine counter comparison back. One rule needs no guess. |

Migration-only pieces: none (no SQLite migration, no wire protocol bump).

## Source of truth & affected surfaces

**Canonical source of truth:** `task_ownership` log interpreted by
`Reading::claimed_machine` (`rust/loopflow-storage/src/sqlite/task_ownership.rs`)
via `task_execution_route` (`rust/loopflow-execution/src/store/ownership.rs`)
and `move_awaiting_arrival` (`rust/loopflow-execution/src/machine/task.rs`).
`Reading::claimed_machine` returns `Some(machine)` only when `holds(...)` is
true (the claim is yours) and the Machine is known or delegated by the hub.
Therefore:

- **Your claim on a peer (`mini`) or live hub-delegated rental:** `source == Owner` → routes to that peer.
- **Released rental:** `set_rental_state_prepared` hands claims back to the local Machine in the same SQLite transaction → `remote_holder == None` → abandons locally.
- **Unclaimed Work (even on a spoke with `machine.tasks` = hub):** `source == OwningMachine` → `remote_holder == None` → abandons locally without needing the hub.
- **Teammate's claim (registered or unknown Machine):** `holds(...) == false` → `source == OwningMachine` → `remote_holder == None` → abandons locally (plan-only; teammate's Machine converges by sync).
- **In-flight move from here not yet arrived:** `move_awaiting_arrival == true` → `remote_holder == None` → abandons locally; if `Sent` and already arrived on destination → routes to destination.
- **Unreachable holder:** `PeerPipe::Fresh` opens a fresh SSH connection and refuses with `unavailable`; nothing is written locally or remotely.
- **Forwarded request arriving on peer:** `Write::run_here` verifies `require_peer_task(&sender.repository, work)` and executes locally without forwarding onward; CLI checks `EXPECTED_MACHINE_ID_ENV` and refuses rather than hopping again.

**Affected consumers:**

1. **Server (`rust/loopflow/src/server/catalog.rs`, `schema.rs`, `lf/commands/write.rs`, `tests/fixtures/dto/server_schema.json`):**
   - Add `Runs::OnHolder` in `catalog.rs` and set `write("work.abandon").fresh_peer().runs(OnHolder)`.
   - Add `Write::WorkAbandon { work_id, .. }` to `address_of!` in `write.rs` (critical — without this `Write::remote()` sees `None`).
   - Add `Runs::OnHolder` to the pass-through arm in `Write::run_with` and `Runs::OnHolder => remote_holder(work)?` in `Write::remote`.
   - Update `runs_matches_the_address_each_kind_takes` in `schema.rs` (`Runs::OnHub | Runs::OnHolder => (false, Some(true))`) and regenerate `tests/fixtures/dto/server_schema.json` (`x-runs: "on_holder"`).
2. **CLI (`rust/loopflow/src/lf/commands/work_route.rs`, `ssh.rs`):**
   - `lf abandon` rewrites to `lf work abandon` (`TaskCommand::Abandon`), dispatched by `mutation::run` → `work_route::forward`.
   - Add `TaskCommand::Abandon { issue, .. }` to `launch_task` in `work_route.rs`.
   - In `work_route::forward`, forward `TaskCommand::Abandon` only when `remote_holder_in(&store, &route.task_id)?` is `Some` (the same function the server calls; no inlined copy of its rule).
   - Build forwarded argv cleanly from the parsed `TaskCommand::Abandon` (`work abandon <route.task_id>` plus `--children`, `--reason`, `--force`, and `--json` when set) because `resolve_repository_selection` already rewrote `cli`'s selector while raw `args` still holds the user's alias/prefix.
   - Add `TaskCommand::Abandon { .. }` to `resident_operation` in `ssh.rs` (beside `Claim | Unassign`) so forwarding skips launch/credential preparation.
3. **Desktop (`swift/LoopflowMac/Work/WorkStore.swift`, `WorkWindow.swift`):**
   - Add a helper `abandonMachine(for id: WorkId) -> String?`: returns `owner` when `let owner = projection.work(id)?.owner?.machineId, owner == projection.list?.routes[id]`, else `localMachineId`. Using `owner == routes[id]` matches Rust's `Reading::claimed_machine` exactly: unclaimed Work with a remote `machine.tasks` default (`owner == nil`) and teammate-claimed Work (`owner != routes[id]`) both target `localMachineId`, while your claim on a peer (`owner == routes[id]`) targets that peer.
   - `endRoute(.abandon, for: id)` checks `guard let target = abandonMachine(for: id), isLive(target) else { return .offline(target) }`; `endRoute(.complete, for: id)` keeps checking `localMachineId`.
   - `offlineReason(nil, for:)` returns `"This Mac is offline."` (retiring `"No live Machine reports this Work."`).
   - `abandonMachine(for:)` only enables or disables the control and names the Machine in its tooltip. The server decides where Abandon runs; when the two disagree the server's answer or `unavailable` refusal reaches the existing Notice path and no hold is left behind.
   - `WorkStore.confirmAbandoned(_ id: WorkId)`: store `.unconfirmed` (`value: true`) in `pendingEnded` and insert into `completedWork`. `releaseEnded` releases an `.unconfirmed` entry once `projection.work(id) == nil || projection.work(id)?.ended != nil`; `.answered` entries keep the revision fence. `WorkWindow.triage` calls `confirmAbandoned(id)` for `.end(.abandon)` and ignores the answer's `revisions`. `confirm(_:ended:at:)` keeps its signature for Complete and Reopen. A stale reading that still shows the row open cannot release the hold; a reading that drops or ends it can, whichever Machine ran the abandon.
   - Confirmation sheet (`EndWorkSheet.swift`) and Notice handling (`WorkWindow.swift`) are unchanged.
4. **Mobile (`swift/LoopflowiOS/` — no code change):**
   - Mobile sends `.workAbandon` without an offline pre-gate (same as `work.claim` / `work.unassign`) and already surfaces server refusals and `AbandonOutcome.retained` in Notices.
   - Note: Mobile's `PendingChanges.answerMachine` returns `nil` for unpinned forwarded planning writes (`work.claim`, `work.unassign`, and now `work.abandon`); fixing cross-Machine revision fencing across Mobile `PendingChanges` is a shared pre-existing concern left out of this PR.
5. **Docs & release note (edited in `write-docs`):**
   - `docs/surfaces.md`: updated **Abandon…** triage bullet to say it runs on the Machine holding your claim (or this Mac when none does) and stays disabled while that Machine is offline; removed `"No live Machine reports this Work."`.
   - `docs/server.md`: added `work.abandon` to the fresh-connection list; split `work.abandon` out of the ID-only planning mutations row in the operations table and updated the `AbandonOutcome` section, stating it runs on the holding Machine (`on_holder`) and returns `unavailable` with nothing written when that Machine is unreachable.
   - `docs/work.md`: under **End Work**, documented that `lf abandon` / `lf work abandon` follows the Machine holding your claim, refuses while it is unreachable, and named the two ways out (bring the Machine back, or `lf machine rm <machine>` for a personal Machine gone for good), plus which Work abandons locally.
   - `rust/loopflow/src/server/README.md`: added `on_holder` to the `runs` (`x-runs`) catalog table.
   - `release/unreleased/route-work-abandon.md`: documented the behavior change for upgrading (`lf abandon` on an unreachable holder now refuses instead of canceling locally) and the two ways out (no protocol bump).

## Boundaries & security

- **No silent fallback:** an unreachable holder always returns `unavailable` with zero writes on either Machine. Never fall back to a local write.
- **No forwarding loops:** `Write::run_here` executes on arrival without consulting `remote()`; CLI forwarding checks `EXPECTED_MACHINE_ID_ENV` and refuses rather than hopping again.
- **Dead personal Machine:** `lf machine rm <dead>` clears `knows(machine)` so non-hub-delegated claims fall back to local abandon. A hub-delegated claim on a permanently dead Machine still refuses (`machine ... is not added`) — intentionally left without a new escape-hatch flag in this PR (tracked in `.lf/scratch/questions.md`).
- **Descendants on a third Machine:** `--children abandon` settles descendants in the parent's transaction on the parent's holder; a descendant's checkout on a third Machine still converges via sync and periodic cleanup.
- **Latency & sync:** forwarded abandon opens one fresh SSH pipe (`PeerPipe::Fresh`, no stale idle reuse); Desktop holds every abandoned row ended via `pendingEnded` (`.unconfirmed`) until this Mac's `work.ls` drops or ends it.
- **Security review:** `lf security-review` is **not** needed. No auth, secret forwarding (`launching = false`, `Secrets::default()`, `resident_operation = true`), outbound data, or untrusted input surface changes; peer forwarding reuses existing verified `MachineId` SSH pipes and `require_peer_task(&sender.repository, work)`.

## What goes

**Deleted in this change:**
- Cached-only `projection.states[id]` heuristic in `WorkStore.endRoute(_:for:)` (`swift/LoopflowMac/Work/WorkStore.swift`).
- `"No live Machine reports this Work."` return branch in `WorkStore.offlineReason(_:for:)`, its assertion in `swift/LoopflowTests/WorkDesktopNavigationTests.swift`, and its sentence in `docs/surfaces.md`.
- Outdated #2554 test assumptions that Abandon runs on this Mac for remotely held Work (`endingRemoteWorkRequiresThisMacEvenWhenThePeerIsLive` updated to assert `Complete` requires this Mac while `Abandon` follows the holder).
- Any doc sentence stating Abandon runs on this Mac regardless of holder.

**Explicitly excluded:**
- `work.complete` stays `Runs::Here` (#2554 intentionally kept completion offline-tolerant).
- No new `--local` / `--force-local` CLI flag or wire protocol revision bump.
- No changes to `ops/task/lifecycle.rs` (sync-driven cleanup via `pending_retirements` still handles third-Machine descendants and teammates' Machines).
- No changes to `swift/LoopflowiOS/` views or `PendingChanges.swift`.

## Visual Intent

- **Chrome budget:** zero new controls, headers, menus, sheets, or notices. Only the enable/disable state and hover tooltip text of existing **Abandon…** / **Abandon Work…** controls change, and one dead tooltip string (`"No live Machine reports this Work."`) is removed.
- **Hierarchy:** unchanged; `EndWorkSheet` and sidebar triage layout are untouched.
- **Surfaces and themes:** unchanged; reuses existing `LoopflowDesign` controls with no styling edits.
- **Visual verification:** before publishing on the `desktop` flow, run `uv run python scripts/loopflow-dev.py screenshots` for affected Desktop surfaces (`sidebar-triage`, `end-work-abandon`, `work-notice-abandon-retained`) and inspect the rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm zero visual regression.

## Passes

1. **Pass 1 — `remote_holder`, server routing, schema, and peer tests (proves the core split):**
   - Implement `remote_holder_in` and `remote_holder` in `rust/loopflow-execution/src/machine/task.rs`.
   - Add `Runs::OnHolder` in `server/catalog.rs`, set `write("work.abandon").fresh_peer().runs(OnHolder)`, wire `address_of!`, `run_with`, and `remote()` in `lf/commands/write.rs`, update `server/schema.rs`, and regenerate `tests/fixtures/dto/server_schema.json`.
   - Add `served_abandon_runs_on_the_holder_and_never_falls_back_locally` in `rust/loopflow/tests/machine_commands.rs` covering: (a) claimed on mini with checkout → cancels & retires on mini, returns mini's `AbandonOutcome`; (b) mini `stopping_sessions` set → refusal reaches laptop, both stores remain open; (c) SSH stub exits 255 → `unavailable` whose message names mini, both stores remain open; (d) unclaimed Task on spoke with hub unreachable (`machine.tasks` = hub) → abandons locally; (e) teammate-claimed Task → abandons locally.
   - Verify with focused `cargo test -p loopflow --test machine_commands served_abandon` and `cargo test -p loopflow --lib server::schema::`.

2. **Pass 2 — CLI forwarding (`lf abandon` / `lf work abandon`):**
   - Add `TaskCommand::Abandon` to `launch_task` and holder-gated forwarding in `rust/loopflow/src/lf/commands/work_route.rs` (building clean forwarded argv with exact `route.task_id` and flags) and to `resident_operation` in `rust/loopflow/src/lf/commands/ssh.rs`.
   - Extend `served_abandon_runs_on_the_holder_and_never_falls_back_locally` (or add a sibling test in `machine_commands.rs`) to exercise `lf abandon <alias> --force`, `--reason`, `--children`, `--json` (with open stdin, no EOF hang), and SSH failure refusal.
   - Verify with focused `cargo test -p loopflow --test machine_commands served_abandon` and `cargo test -p loopflow --lib lf::commands::work_route::`.

3. **Pass 3 — Desktop gate, sync-aware `pendingEnded` hold, and Swift tests:**
   - Update `WorkStore.swift` (`abandonMachine(for:)`, `endRoute(_:for:)`, `offlineReason(_:for:)`, and `confirmAbandoned(_:)` / `releaseEnded`) and `WorkWindow.swift` (call `store.confirmAbandoned(id)`).
   - Update `WorkDesktopNavigationTests.swift` and `WorkStoreTests.swift`: holder offline disables with its name; holder live enables even when this Mac is cached/offline; unclaimed Work with offline `machine.tasks` follows this Mac; teammate-claimed Work follows this Mac; an abandoned row stays ended in `ended(_:)` through a stale reading that still shows it open, local or remote, until `work.ls` drops or ends the row; a refused abandon leaves no hold; `Complete` still requires only this Mac.
   - Run focused Swift tests (`WorkStoreTests`, `WorkDesktopNavigationTests`).

4. **Pass 4 — Docs, release note, and Desktop screenshot verification:**
   - Update `docs/surfaces.md`, `docs/server.md`, `docs/work.md`, and add `release/unreleased/route-work-abandon.md`.
   - Run `cargo fmt` and Desktop screenshot verification (`uv run python scripts/loopflow-dev.py screenshots`) and inspect rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Deferred findings

For `ship-review`; none blocks this change.

- **Desktop reads "your claim" out of two wire fields.** `abandonMachine(for:)` spells `owner == routes[id]`, a Swift copy of Rust's `claimed`. Known gaps: a move from here awaiting arrival (Rust abandons here, Desktop gates on the destination) and a teammate's claim on a Machine that is also your `machine.tasks` default (Rust abandons here, Desktop gates on that Machine). Both only mis-state the enabled state; the server still decides. Carrying the claim on `work.ls` beside `routes` would give Pause, Attend and Abandon one predicate. Separate outcome: a wire shape change with Rust and Swift fixtures, about half a day.
- **CLI and server disagree on ownership writes during a move.** `work_route::forward` keeps Claim/Unassign here whenever `task_move_in_flight` is set; the server's `Runs::OnHub` uses `move_awaiting_arrival`, which sends them on once a sent move has arrived. Pre-existing, found while reading; a small separate Task.
- **Abandon held open by a reopen elsewhere (note).** If another client reopens the Work between this Mac's abandon and its next `work.ls`, the `.unconfirmed` hold shows the row ended until the window reloads. No real case found.
- **Challenged constraint: no way out when the holder sleeps.** `work.unassign` routes to the same Machine (`Runs::OnHub`), so an asleep holder blocks Abandon until it wakes; only `lf machine rm` releases a dead one, and a hub-delegated claim on a dead rental not even that (questions.md #2). Kept as recorded direction ("no silent fallback").

