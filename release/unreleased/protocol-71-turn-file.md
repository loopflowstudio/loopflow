# Update clients and servers together for protocol 71

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 71 requires an exact match
(`x-revision: 71`, `x-min-revision: 71`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `session.turn_file` reads one file (`WorkspaceFileSnapshot`) from either
  `side` (`"before"` or `"after"`) of a Session’s retained
  `(before_oid, after_oid)` turn pair without requiring a live Workspace.
- Desktop **Whole file** on a pinned Chat turn in **Changes** now reads through
  `session.turn_file`, so it stays available after checkout removal and when
  several Workspaces are live.
