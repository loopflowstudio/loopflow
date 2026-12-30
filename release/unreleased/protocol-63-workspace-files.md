# Update clients and servers together for protocol 63

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 63 requires an exact match
(`x-revision: 63`, `x-min-revision: 63`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `workspace.file.read`, `workspace.file.save`, and `workspace.files.watch`
  now serve any live Workspace (bound or unbound) and keep open watches alive
  across bind and unbind until the Workspace ends.
- `TaskFileSnapshot` removes `task_id` and `issue_identifier`, and requires
  every remaining key to be present, including explicit `null` values for
  `content`, `data`, `revision`, and `read_only_reason`.
- `TaskFilesRevision` removes `task_id` and `machine_label`, keeping
  `machine_id`, `checkout`, `revision`, and `scratch_files`.
