# Kickoff decisions & passed-over options

## Protocol revision stay-at-77 vs bump-to-78 (`MIN_REVISION = 77`)
- **Chosen:** Stay at protocol revision 77 (`MIN_REVISION = 77`), mark `work.attend` as `Runs::OnMachineOrWork` + `PeerContext::Resident` on the receiver, and send `PeerScope::Sender` (`Selection::origin_only()`, empty `Secrets`) whenever a `RepositoryId` is available (`RepositoryId::parse(work_id)` for `repo_*` or local `tasks.repository_id` for Tasks/areas), falling back to `PeerScope::Resident` for `personal_root`, Org Areas, and gateway-unknown Work.
- **Passed over:** Bumping `REVISION` to 78 (`MIN_REVISION = 77`) and threading `Welcome.revision` through `PeerPool::save` and CLI `Connection` to send `PeerScope::Resident` to rev-78 peers and `PeerScope::Sender` to rev-77 peers.
- **Why:** Staying at rev 77 requires zero Swift changes (`ServerProtocol.swift` pins `revision`/`minRevision` against `server_schema.json`), avoids complicating `PeerPool` and `Write::run` with revision-branched scopes, and still solves pinned `repo_*` unattend across mixed-version peers (rev-77 peers already store `tasks(id = repo_id, repository_id = repo_id)`, so `require_peer_task` succeeds). On upgraded peers, dropping `require_peer_task` from `Write::run_here` for `WorkAttend` makes `PeerScope::Sender` and `PeerScope::Resident` behave identically (even if a gateway has a stale `repository_id` before sync).
- **Reversibility:** Fully reversible; removing `attend_peer_repository` once `MIN_REVISION` passes 77 leaves pure `PeerScope::Resident` with no wire or storage migration.

## Unknown `work_id` behavior in `SqliteStore::set_work_attended`
- **Chosen:** Return `StoreError::NotFound` when `work` does not exist in `tasks` (checked after any already-bound `work_attend_receipts` lookup).
- **Passed over:** Leaving `set_work_attended` unchecked (which hits SQLite FK violation -> `OutcomeUnknown` for `attended: true` and silently writes a receipt for `attended: false`).
- **Why:** Definite `NotFound` refusal matches `require_peer_task`'s previous behavior for unknown Work and prevents Desktop from treating a nonexistent Work attend as `OutcomeUnknown` (`.unconfirmed`).
