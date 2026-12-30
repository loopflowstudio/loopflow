# Update clients and servers together for protocol 62

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 62 requires an exact match
(`x-revision: 62`, `x-min-revision: 62`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- Send a full `WorkId` (a UUID with an optional `repo_`, `proj_`, or `task_`
  prefix) in `work_id` on `tracker.sync` (`target.kind: "claim"`) and
  `rental.place`. Tracker identifiers such as `LOO-1` and other non-ID strings
  return `invalid` at decode before touching storage.
- Schema consumers should reference `$defs.WorkId` for all Work IDs in
  `lf server describe --json`. Existing JSON keys stay the same. A Session
  workspace without an owner carries an explicit `"task_id": null`.
