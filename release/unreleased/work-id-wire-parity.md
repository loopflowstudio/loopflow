# Typed WorkId wire parity requires protocol revision 61

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 61 (`x-revision: 61`,
`x-min-revision: 61`). Older clients receive `incompatible` at handshake. No
SQLite migration or manual cleanup is required.

Custom clients must follow the stricter wire contract:

- `harness.catalog` and `creation.get` require a typed `WorkId` (or `null`) in
  `work_id`. Passing a tracker identifier such as `"LOO-1"` returns `invalid`,
  and `lf server receipt --task` rejects non-WorkId selectors.
- `CreationReceipt.task_id`, `WorkLinkTarget.repo_id`,
  `WorkLinkTarget.task_id`, and `TurnFork.work` are typed `WorkId` values in
  the schema (`$defs/WorkId`).
- All nullable keys on `WorkLinkTarget` (`repo_id`, `task`, `task_id`, `wave`,
  `session`, `execution_machine`, `path`, `line`) and on `work.create` answers
  (`CreationAnswer` and `CreationTask`) are required-nullable: send explicit
  `null`, as omitting a key fails decoding.
