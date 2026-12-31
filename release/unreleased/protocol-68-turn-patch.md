# Update clients and servers together for protocol 68

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 68 requires an exact match
(`x-revision: 68`, `x-min-revision: 68`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

Chat can expand and fork a turn after checkout removal while the Machine
retains its snapshots. `session.turn_patch` reads both OIDs from one
`session.turn_diffs` entry. `session.turn_fork` uses its `after_oid`.
