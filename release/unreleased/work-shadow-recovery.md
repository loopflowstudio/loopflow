On a Machine that read a unified-Work hub before upgrading, placeholder Work
rows can block the schema upgrade. Run `lf install`. It previews the repair on
a copy, backs up `~/.lf/loopflow.db`, and removes verified placeholders while
preserving Tasks, parent links, and unsent edits. If it cannot verify a row,
it reports each conflicting Work ID and reason. The installed `lf` can still
open the original store while you reconcile the rows.

After upgrading, run `lf machine hub sync` in each affected repository, or
let background sync run.
Only those repositories replay the hub's plan from the start. Unsent local
edits take precedence and upload after the final page commits cleanly. If the
hub is unreachable or the Machine cannot import a record, uploads stay queued
across restarts. `lf repo tracker` shows the pending count and any
`not taken` reason.
