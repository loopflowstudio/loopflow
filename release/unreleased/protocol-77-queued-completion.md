# Update clients and servers together for protocol 77

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 77 requires an exact match
(`x-revision: 77`, `x-min-revision: 77`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `WorkExecution` adds a required nullable `completion` field
  (`{ status, word, sentence } | null`) carrying standing queued completion
  state (`waiting` or `failed`) without changing `status`, `failed`, or
  `status_word`. At Run end, `WorkExecution.sentence` reports
  `completion.sentence` instead of `Reached the end of <flow>.`.
- `TaskSnapshot` (`lf task status --json`) and `TaskRuntimeSnapshot`
  (`lf roadmap --json`) replace `completion_pending` (`string | null`) with
  `completion` (`QueuedCompletion | null`), and queued completion sentences
  for named Work use the Work’s path name rather than its tracker identifier.
- Loopflow Desktop shows queued completion inline on sidebar rows, the
  **All Work** table **State** column, parent **Brief** children lists, and
  the **Brief** **Workflow** section after the six-second Notice expires.
