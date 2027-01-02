# Update clients and servers together for protocol 82

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol 82 requires an exact match (`x-revision: 82`,
`x-min-revision: 82`). Older clients receive `incompatible` at handshake.

SQLite automatically backfills the new `task_retirements.cause` column.
Every `Workspace` now requires `retirement`. Its value is `null` or an object
with `cause`, `needs_person`, and `sentence` explaining why the checkout remains.

For a retained checkout, `lf abandon` and `lf work abandon` now include the
cause in the stdout warning. Scripts that read stderr should use
`lf machine state --json` and check `retirement.cause`. Loopflow Desktop
shows the same message in **Brief** and lists live checkouts that need action
in Machine health.
