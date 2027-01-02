# Update clients and servers together for protocol 72

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 72 requires an exact match
(`x-revision: 72`, `x-min-revision: 72`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `lf work complete` now exits 0 when it queues a leaf with an open or
  publishing PR. Scripts that need the Task to end can use `lf work wait <ID>`.
- `work.complete` adds a required `pending` field to `TaskCompleted`. It holds
  the wait sentence while queued (matching `WorkExecution.completion.sentence`)
  and `null` once completed. If GitHub is unreachable or the PR closed without
  merging, the Machine returns `conflict` and queues nothing.
- Desktop and Mobile pair the Work's label with `pending` in a Notice (Desktop
  uses the short name or title; Mobile uses the short name, tracker identifier,
  or title). Desktop keeps the leaf open and selected. Mobile keeps **Undo** to
  cancel the request.
