# Kickoff decisions & passed-over options

## Protocol revision: 78 over a minimum of 77 (concept-review, replaces "stay at 77")
- **Chosen:** `REVISION = 78`, `MIN_REVISION = 77`. `work.attend` becomes `Runs::OnMachineOrWork` + `PeerContext::Resident` on the receiver. A pinned forward sends `PeerScope::Sender` (`Selection::origin_only()`, empty `Secrets`) whenever a `RepositoryId` is available (`RepositoryId::parse(work_id)` for `repo_*`, else local `tasks.repository_id`) and `PeerScope::Resident` otherwise, without reading the peer's revision.
- **Why the kickoff choice fell:** staying at 77 cannot pass CI. `scripts/check_repo_rules.py::_check_protocol_revision_bump` treats `x-runs` as wire shape, and the catalog change moves `work.attend` from `on_work` to `on_machine_or_work` in `tests/fixtures/dto/server_schema.json`. "Zero Swift changes" fell with it: `ServerProtocol.revision` moves to 78.
- **Passed over:** `MIN_REVISION = 78` with no `Sender` branch at all (the usual recipe; 29 of the last 30 bumps). Smaller, but forces every Machine to update together, and the Task brief asks for mixed-version peers. Listed under `## Deferred findings` in `plan.md`.
- **Passed over:** threading `Welcome.revision` through `PeerPool::save` and the CLI `Connection` to pick the scope per peer. The repository already decides it.
- **Precedent:** #2526 shipped revision 74 over a minimum of 73 with no release note.
- **Reversibility:** reversible. Raising `MIN_REVISION` to 78 later trips the assertion beside `attend_peer_repository` and deletes it; no wire or storage migration.

## `run_resident` does not check `machine` (concept-review)
- **Chosen:** no `require_local_machine` in `Write::run_resident`.
- **Why:** the gateway sends every resident forward `unpinned()`, so no sender produces a resident `work.attend` carrying `machine`; the SSH connection already verified `Welcome.machine.id`.

## Unknown `work_id` behavior in `SqliteStore::set_work_attended`
- **Chosen:** Return `StoreError::NotFound` when `work` does not exist in `tasks` (checked after any already-bound `work_attend_receipts` lookup).
- **Passed over:** Leaving `set_work_attended` unchecked (which hits SQLite FK violation -> `OutcomeUnknown` for `attended: true` and silently writes a receipt for `attended: false`).
- **Why:** Definite `NotFound` refusal matches `require_peer_task`'s previous behavior for unknown Work and prevents Desktop from treating a nonexistent Work attend as `OutcomeUnknown` (`.unconfirmed`).

## Repository lookup
The full Task projection reads workspace, tracker and identifier data. Reused the exact peer membership lookup as `work_repository_id` on both sides and verified its query plan.

## Swift CI repair
Keep PNG contract checks on Desktop Settings and mobile Chat. The opt-in screenshot command still renders every catalog surface.
