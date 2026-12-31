# Update clients and servers together for protocol 71

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 71 requires an exact match
(`x-revision: 71`, `x-min-revision: 71`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `lf work complete` now exits 0 when it queues a leaf with an open or
  publishing PR. Scripts that need the Task to end can use `lf work wait <ID>`.
- `work.complete` adds a required `pending` field to `TaskCompleted`. It holds
  the waiting sentence while queued and `null` once completed. If GitHub is
  unreachable or the PR closed without merging, the Machine returns `conflict`
  and queues nothing.
- Desktop and Mobile show the waiting sentence in a Notice. Desktop keeps
  the leaf open and selected. Mobile keeps **Undo** to cancel the request.
