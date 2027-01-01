# Plan: Route pinned `work.attend` to peer-held repository rows

## Outcome & demo

Desktop (and any client sending pinned `work.attend { work_id, attended, machine }`) can attend and unattend repository rows (`repo_*`), `personal_root`, Org Areas, and peer-only Work held on an always-on peer Machine—without breaking peers still running protocol revision 77 (`PeerContext::Sender`). The change ships as protocol revision 78 with `MIN_REVISION` left at 77.

**Demo (headless acceptance check):**
Run the two-Machine server integration test in `rust/loopflow/tests/step4_single_writer_e2e.rs` (plus unit tests in `rust/loopflow/src/lf/commands/write.rs` and `rust/loopflow-storage/src/sqlite/work_local.rs`):

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test step4_single_writer_e2e pinned_attend_reaches_peer_repository_rows -- --nocapture < /dev/null
```

The test attends a `repo_*` row (unregistered on the gateway) and `personal_root` on a peer Machine, verifies `machines.state` reports both attended on that peer, unattends both from the gateway with `machine: Some(peer_id)` and an `idempotency_key`, verifies both clear on the peer and return the peer's `planning` revision, verifies a lost-reply retry after an intervening edit preserves the newer attendance value on both Machines. No old binary runs in the test: a `write.rs` unit test stands in for a rev-77 peer by checking that `require_peer_task(&repo_id, &repo_id)` accepts the `Sender` the gateway builds.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `work.attend` (`Write::WorkAttend`) | survives | Sets Machine-local `work_local.open_at` + `work_attend_receipts` and returns `WorkAttendance`. Reshaped in `catalog.rs` from `Runs::OnWork` (`PeerContext::Sender`) to `Runs::OnMachineOrWork` (`PeerContext::Resident`). |
| `Runs::OnWork` on `work.attend` | collapsed | Collapses into existing `Runs::OnMachineOrWork` (matching `steer.retract`, `session.rename`, `session.bind`, `session.turn_fork`): explicit `machine` routes directly to that Machine; `machine: None` follows `remote_task(work)` or runs locally. |
| `PeerContext::Sender` on `work.attend` | deleted | Replaced by `.resident()` on the catalog row. `service.rs::admit` still admits `PeerScope::Sender` for any `Effect::Write`, so older rev-77 gateways remain compatible. |
| `Write::run_resident` | survives | Executes `PeerScope::Resident` writes on the receiving peer. Gains `context: &mut WriteContext<'_>` (fixing a gap where `context.key` was dropped, which would skip `work_attend_receipts`). No `machine` check: every resident forward is sent `unpinned()`, and the SSH connection already verified `Welcome.machine.id`. |
| `Write::run_here` (`WorkAttend` arm) | survives | Handles `PeerScope::Sender` writes from rev-77 and staged gateways. Drops `require_peer_task` for `Self::WorkAttend` so `PeerScope::Sender` and `PeerScope::Resident` have identical semantics on upgraded peers (still checks `require_local_machine` and `tasks` existence). |
| `work_route::route_to` | survives | Unchanged. Remains strictly for routable Tasks (`is_routable_task`) so `run.admit`, `work.auto`, `run.pause`, and `run.continue` continue refusing `repo_*` and `personal_root` with `NotFound`. |
| Protocol `REVISION` | 77 → 78, `MIN_REVISION` stays 77 | `x-runs` is wire shape to `scripts/check_repo_rules.py` (`_check_protocol_revision_bump`), so the schema fixture cannot change at revision 77. Same recipe as #2526 (74 over 73): additive to old peers, no release note. |
| `attend_peer_repository` | survives until `MIN_REVISION` is 78 | The only revision-77 accommodation. A `const` assertion beside it fails the build when `MIN_REVISION` reaches 78, so the bump that retires revision 77 deletes it. |
| `SqliteStore::set_work_attended` | survives | Adds `SELECT 1 FROM tasks WHERE id=?1` -> `StoreError::NotFound` (after checking an already-bound `idempotency_key`) so attending or unattending an unknown `WorkId` returns `NotFound` instead of SQLite FK violation (`OutcomeUnknown`) or silent no-op. |

**Migration-only piece (for mixed-version rev-77 peers):**
- `attend_peer_repository(work: &WorkId) -> Result<Option<RepositoryId>>` in `rust/loopflow/src/lf/commands/write.rs`: when forwarding a pinned `Write::WorkAttend` to a peer, resolves `RepositoryId::parse(work.as_str())` first (works for `repo_*` even when unregistered on the gateway), else reads `store.task(work)?.map(|t| t.repository_id)`.
  - When `Some(repository)`: forwards as `PeerRequest` (`PeerScope::Sender` with `Selection::origin_only()` and empty `Secrets`), keeping `machine: Some(peer.id)`. Rev-77 peers accept this because `store_revision_repository_plans_insert` creates `tasks(id = repo_id, repository_id = repo_id)` for every registered repository, so `require_peer_task(&repo_id, &repo_id)` returns `true`.
  - When `None` (`personal_root`, Org Areas, or Work absent from the gateway's store): forwards as plain `Request` (`PeerScope::Resident`, `&self.unpinned()`). Upgraded peers accept and execute it via `run_resident`; rev-77 peers cleanly refuse with `Invalid` ("another Machine's request must carry its sender") without side effects (rev-77 peers cannot satisfy `tasks.repository_id = ?2` for `repository_id IS NULL` rows anyway).
  - The function never reads the peer's revision: the repository decides the scope, so `PeerPool::save` and the CLI `Connection` stay as they are.
  - Expiry is checked by the compiler: `const _: () = assert!(MIN_REVISION < 78, "every peer runs work.attend as a resident: delete attend_peer_repository");` sits beside it. At `MIN_REVISION = 78` the pinned arm falls through to the existing `PeerContext::Resident` forward and `Self::WorkAttend` leaves `run_here`'s match.

## Source of truth & affected surfaces

- **Canonical record:** `work_local.open_at` + `work_attend_receipts` on the target Machine's SQLite store, mutated atomically by `SqliteStore::set_work_attended` via `ops::work::set_attended`.
- **Canonical wire contract:** `work.attend` (`{ work_id, attended, machine }`) -> `WorkAttendance { machine_id, execution }` + `revisions: { planning }`. `REVISION` becomes `78` and `MIN_REVISION` stays `77`; `tests/fixtures/dto/server_schema.json` changes `x-runs` from `"on_work"` to `"on_machine_or_work"` and `x-revision` to 78. Request and answer bodies are unchanged.
- **Consumers:**
  - **Desktop (`swift/LoopflowMac/Work/WorkStore.swift`, `LiveWorkTransport.swift`):** no behavior change; only `ServerProtocol.revision` moves to 78 (`minRevision` stays 77), which is not a UI change. Unattend and Undo already send `work.attend` with `machine: holder` and a fresh `idempotency_key`; first Attend sends `machine: nil`.
  - **Mobile (`swift/LoopflowiOS/WorkPanelsView.swift`):** always sends `machine: nil`, so it gains nothing here: Unattend on a repository row held only by a peer still runs on the paired Mac and leaves the peer attended. See `## Deferred findings`.
  - **CLI (`lf attend` / `lf unattend`):** sends `Write::WorkAttend { work_id, attended, machine: None }.run()`, routing remote Tasks via `route_to(work, None)` and running local/repo/personal rows locally.
  - **Docs & schema fixture:** `tests/fixtures/dto/server_schema.json`, `rust/loopflow/src/server/README.md`, `docs/server.md`.
- **Absent & error states:**
  - Unknown `machine` (not added locally or via hub rental): `Unavailable` before dispatch.
  - Offline/unreachable peer: `Unavailable` on connect failure; `OutcomeUnknown` on dropped reply after send (`PeerPool::save` still retries once automatically when `idempotency_key` is set).
  - Unknown `work_id` on target Machine: `NotFound` (definite refusal; does not write `work_attend_receipts`).
  - `personal_root` / Org Area / gateway-unknown Work pinned to an unupgraded rev-77 peer: `Invalid` (definite refusal; Desktop restores prior state cleanly).
  - `idempotency_key` conflict (different `(work_id, attended)`): `Invalid`.

## Boundaries & security

- **Latency & scale:** `attend_peer_repository` is O(1) string parse for `repo_*` and one indexed PK lookup (`tasks.id`) otherwise; `Selection::origin_only()` reads only the local Machine ID (zero filesystem/config I/O). `work.attend` remains on `PeerPipe::Pooled` (reuses idle SSH pipe).
- **Recovery / lost reply:** `run_resident` forwards `context` (`context.key`) so `work_attend_receipts` is written in the same `Immediate` SQLite transaction as `work_local`. On a lost reply followed by an intervening edit on the peer, replaying the first key finds the bound receipt and leaves the newer attendance standing on both Machines.
- **Security & privacy:** No changes to Modal/Daytona credential forwarding, telemetry/outbound data, mobile/Tailscale server auth, or install/release publishing. `PeerContext::Resident` over SSH requires `MACHINE_CLIENT` + verified `Welcome.machine.id` (same trust boundary as `steer.retract`, `session.rename`, `session.bind`, `workspace.commit`, `repositories.set`). `Selection::origin_only()` carries empty `Secrets` and no local paths or config values. No `lf security-review` required.

## What goes

- Removed `Runs::OnWork` and `PeerContext::Sender` requirement on `work.attend` in `rust/loopflow/src/server/catalog.rs`.
- Removed `Self::WorkAttend` from the `require_peer_task` gate in `Write::run_here` (`rust/loopflow/src/lf/commands/write.rs`).
- Removed `&mut WriteContext::default()` in `Write::run_resident` (`rust/loopflow/src/lf/commands/write.rs`), replacing it with the caller's `context`.
- **Exclusions:** No Swift behavior or UI changes; no `MIN_REVISION` bump; no release note; no changes to `work_route::route_to` or `is_routable_task` (other `Runs::OnWork` operations keep Task-only routing); no SQLite migration.

## Passes

Passes 1–2 shipped in the Workspace at `8ae5e912c` with docs in `a7367e294`. The two-Machine demo, indexed lookup, storage, routing, peer and schema checks passed. Revision 77 was simulated through the sender and repository check. Swift parsed, with platform suites deferred to CI.

## Deferred findings`.
  - **CLI (`lf attend` / `lf unattend`):** sends `Write::WorkAttend { work_id, attended, machine: None }.run()`, routing remote Tasks via `route_to(work, None)` and running local/repo/personal rows locally.
  - **Docs & schema fixture:** `tests/fixtures/dto/server_schema.json`, `rust/loopflow/src/server/README.md`, `docs/server.md`.
- **Absent & error states:**
  - Unknown `machine` (not added locally or via hub rental): `Unavailable` before dispatch.
  - Offline/unreachable peer: `Unavailable` on connect failure; `OutcomeUnknown` on dropped reply after send (`PeerPool::save` still retries once automatically when `idempotency_key` is set).
  - Unknown `work_id` on target Machine: `NotFound` (definite refusal; does not write `work_attend_receipts`).
  - `personal_root` / Org Area / gateway-unknown Work pinned to an unupgraded rev-77 peer: `Invalid` (definite refusal; Desktop restores prior state cleanly).
  - `idempotency_key` conflict (different `(work_id, attended)`): `Invalid`.

## Boundaries & security

- **Latency & scale:** `attend_peer_repository` is O(1) string parse for `repo_*` and one indexed PK lookup (`tasks.id`) otherwise; `Selection::origin_only()` reads only the local Machine ID (zero filesystem/config I/O). `work.attend` remains on `PeerPipe::Pooled` (reuses idle SSH pipe).
- **Recovery / lost reply:** `run_resident` forwards `context` (`context.key`) so `work_attend_receipts` is written in the same `Immediate` SQLite transaction as `work_local`. On a lost reply followed by an intervening edit on the peer, replaying the first key finds the bound receipt and leaves the newer attendance standing on both Machines.
- **Security & privacy:** No changes to Modal/Daytona credential forwarding, telemetry/outbound data, mobile/Tailscale server auth, or install/release publishing. `PeerContext::Resident` over SSH requires `MACHINE_CLIENT` + verified `Welcome.machine.id` (same trust boundary as `steer.retract`, `session.rename`, `session.bind`, `workspace.commit`, `repositories.set`). `Selection::origin_only()` carries empty `Secrets` and no local paths or config values. No `lf security-review` required.

## What goes

- Removed `Runs::OnWork` and `PeerContext::Sender` requirement on `work.attend` in `rust/loopflow/src/server/catalog.rs`.
- Removed `Self::WorkAttend` from the `require_peer_task` gate in `Write::run_here` (`rust/loopflow/src/lf/commands/write.rs`).
- Removed `&mut WriteContext::default()` in `Write::run_resident` (`rust/loopflow/src/lf/commands/write.rs`), replacing it with the caller's `context`.
- **Exclusions:** No Swift behavior or UI changes; no `MIN_REVISION` bump; no release note; no changes to `work_route::route_to` or `is_routable_task` (other `Runs::OnWork` operations keep Task-only routing); no SQLite migration.

## Passes

### Pass 1 — Core routing, resident receiver, and storage existence check
Prove the full mixed-version and resident routing mechanism end to end:
1. `rust/loopflow/src/server/catalog.rs`: change `write("work.attend").runs(OnWork)` to `write("work.attend").runs(OnMachineOrWork).resident()`.
2. `rust/loopflow/src/server/service.rs`: pass `context` to `change.run_resident(steering, context)`.
3. `rust/loopflow/src/lf/commands/write.rs`:
   - Update `Write::run_resident(self, steering, context)` to forward `context` to `self.execute`.
   - Remove `Self::WorkAttend` from `require_peer_task` in `Write::run_here`.
   - In `Write::run_with` under `(Runs::OnMachine | Runs::OnMachineOrWork | Runs::OnSteerTarget, Some(id))`, add the staged `Self::WorkAttend` branch using `attend_peer_repository(work_id)`: `Some(repository)` -> `PeerScope::Sender` with `Selection::origin_only()` and `Secrets::default()`, `None` -> `PeerScope::Resident` with `&self.unpinned()`. Put the `MIN_REVISION < 78` assertion beside `attend_peer_repository`.
4. `rust/loopflow-storage/src/sqlite/work_local.rs`: check `SELECT 1 FROM tasks WHERE id=?1` after checking an existing `idempotency_key` receipt, returning `StoreError::NotFound` if absent.
5. Add focused tests:
   - `work_local.rs`: unknown `WorkId` returns `StoreError::NotFound` for both `attended: true` and `false`; already-committed `idempotency_key` still replays cleanly.
   - `write.rs`: unit tests covering pinned `WorkAttend` for (a) `repo_*` absent from gateway store -> sends `PeerScope::Sender` with `repository == repo_*` and empty secrets (and verify `require_peer_task` on a peer store accepts it, simulating rev-77), (b) `task_*` known locally -> sends `PeerScope::Sender`, (c) `personal_root`, Org Area, and gateway-unknown Work -> sends `PeerScope::Resident` with unpinned `machine: None`, (d) local Machine pin -> executes locally without calling `save`, (e) unpinned `WorkAttend` -> still routes remote Tasks via `route_to(work, None)` and runs `repo_*` / `personal_root` locally, (f) `run_resident` preserves `idempotency_key` in `work_attend_receipts`.
   - `step4_single_writer_e2e.rs`: live two-Machine server test attending a peer-only `repo_*` row and `personal_root` on the peer, unattending both from the gateway with `machine: Some(peer_id)` and `idempotency_key`, confirming `machines.state` clears and returns peer `planning` revision, and testing lost-reply retry after an intervening edit keeps the newer value.

### Pass 2 — Revision 78, schema fixture, docs, and verification
1. Bump `REVISION` to 78 in `rust/loopflow-execution/src/machine/wire.rs` and `revision` in `swift/Loopflow/Services/ServerProtocol.swift` (with `swift/LoopflowTests/ServerProtocolTests.swift`), leaving both minimums at 77; update `hello.json`, `readiness.json`, `status.json` and `welcome.json` under `rust/loopflow-execution/tests/fixtures/dto/server/`, following #2526. Regenerate `tests/fixtures/dto/server_schema.json` via `lf server describe --json` so `work.attend` reflects `"x-runs": "on_machine_or_work"`, then run `uv run python scripts/check_repo_rules.py`.
2. Update `rust/loopflow/src/server/README.md` and `docs/server.md` to reflect `work.attend`'s `on_machine_or_work` + resident peer routing and revision-77 compatibility for repository rows. Both say `work.attend` writes "on the owning Machine"; a repository row has no owner, so say the named `machine`, else the Machine that runs the Work, else here.
3. Run focused Cargo test suites (`loopflow-storage` `work_local`, `loopflow` `server::catalog`, `server::schema`, `server::peers`, `lf::commands::write`, `step4_single_writer_e2e`), `cargo fmt`, and check `uv run python scripts/test.py --list`.

## Docs

Edited in place before implementation:
- `docs/server.md`
- `rust/loopflow/src/server/README.md`

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Challenge to the revision-77 constraint — separate decision, an estimated 60 lines smaller.** 29 of the last 30 protocol bumps set `MIN_REVISION = REVISION` and shipped an "update clients and servers together" note. Setting both to 78 here deletes `attend_peer_repository`, its `Sender` branch, the `run_here` `WorkAttend` arm and unit tests (a) and (b), leaving one path: `PeerScope::Resident`. The cost is one more forced co-upgrade of every Machine and a `release/unreleased/` note. Kept at 77 because the Task brief asks for mixed-version peers; once a later bump sets `MIN_REVISION` to 78 the assertion forces the same deletion.
- **Mobile Unattend does not reach a peer-held repository row — separate outcome (Swift, `mobile` flow).** `swift/LoopflowiOS/WorkPanelsView.swift` sends `.workAttend(..., machine: nil)`. For a Task that follows the Work to its runner; for a `repo_*` row it runs on the paired Mac, so a row attended only on the always-on Machine stays attended. Fixing it means carrying the holders into the Mobile row and pinning as Desktop does.
- **Note.** After `MIN_REVISION` reaches 78, no gateway sends `work.attend` as `PeerScope::Sender`; `service.rs::admit` still admits it. Harmless, and the same is true of `steer.retract` and the `session.*` resident writes today.
