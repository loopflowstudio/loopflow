# Update clients and servers together for protocol 71

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 71 requires an exact match
(`x-revision: 71`, `x-min-revision: 71`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `lf work complete` on a leaf Task with an open or publishing PR now queues
  completion, leaves the Task open, and exits 0 with the waiting sentence; use
  `lf work wait <ID>` to wait until the Task is done or abandoned.
- `work.complete` (`TaskCompleted`) adds required-nullable `pending` (`string`
  while queued, `null` once completed). Closed-without-merging PRs and
  unreachable GitHub reads return `conflict` and queue nothing.
- Desktop and Mobile show the waiting sentence in a Notice instead of an error;
  Desktop keeps the leaf open and selected, and Mobile preserves **Undo** to
  cancel the queued request.
