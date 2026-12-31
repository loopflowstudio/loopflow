# Update clients and servers together for protocol 69

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 69 requires an exact match
(`x-revision: 69`, `x-min-revision: 69`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `session.turn_changes` lists changed source files (`SessionTurnFile[]` with
  required-nullable `old_path` and `lines`) for a retained
  `(before_oid, after_oid)` turn pair without requiring a live Workspace.
- `session.turn_patch` adds a required-nullable `path` field (`null` for the
  whole-turn patch, or a relative file path for one file’s patch).
- Desktop **Open in Changes** reads turns through `session.turn_changes` and
  `session.turn_patch`, so it works after checkout removal and when several
  live Workspaces exist. Turn comparisons saved by an older Desktop reopen
  as Workspace changes. To pin the turn again, choose **Open in Changes**
  on its Chat card.
- `workspace.changes` and `workspace.diff` with `head` set (including
  `lf work diff --head`) compare commits literally again, including tracked
  `.lf/` paths.
