# Update clients and servers together for protocol 75

Update Loopflow Desktop, Loopflow Mobile (iPhone), the CLI, and all connected
Machine servers together. Protocol revision 75 requires an exact match
(`x-revision: 75`, `x-min-revision: 75`). Any revision-74 or older client or
peer receives `incompatible` at handshake. No SQLite migration or manual
cleanup is required.

- `session.turn_patch` returns `SessionTurnPatch` (`{ patch, binary, truncated }`)
  instead of `WorkspaceDiffSnapshot`. The response omits `base_commit`,
  `head_commit`, and `path`, which callers already hold from the request.
- `workspace.diff` continues to return `WorkspaceDiffSnapshot`.
