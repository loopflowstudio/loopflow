# Update clients and servers together for protocol 68

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 68 requires an exact match
(`x-revision: 68`, `x-min-revision: 68`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- Added one-shot `session.turn_patch` (`{ session_id, work_id, machine, before_oid, after_oid }`,
  `x-subscribable: false`, `x-runs: on_machine_or_work`), returning a
  `WorkspaceDiffSnapshot` (`path: null`) for one retained turn capture pair
  directly from the repository object store without a live Workspace.
  Unretained, foreign, or missing-repository pairs return `not_found` with
  `data.{session_id, before_oid, after_oid}`.
- `session.turn_fork` resolves `after_oid` from retained turn captures directly,
  so forking a turn also works after the source worktree is removed.
