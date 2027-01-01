# Update clients and servers together for protocol 78

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 78 requires an exact match
(`x-revision: 78`, `x-min-revision: 78`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `WorkExecution` adds a required nullable `completion` field
  (`{ status, word, sentence } | null`) carrying standing queued completion
  state (`waiting` or `failed`) without changing `status`, `failed`, or
  `status_word`. At Run end, `WorkExecution.sentence` reports
  `completion.sentence` instead of `Reached the end of <flow>.`.
- `TaskSnapshot` and `TaskRuntimeSnapshot` replace `completion_pending`
  (`string | null`) with `completion` (`QueuedCompletion | null`). Read
  `runtime.completion` in `lf work status <ID> --json`. Queued completion
  sentences for named Work use the Work’s path name.
- Loopflow Desktop shows queued completion inline on sidebar rows, the
  **All Work** table **State** column, parent **Brief** children lists, and
  the **Brief** **Workflow** section after the six-second Notice expires.
