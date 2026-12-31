# Update clients and servers together for protocol 66

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 66 requires an exact match
(`x-revision: 66`, `x-min-revision: 66`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `work.changes` and `work.diff` are replaced by `workspace.changes` and
  `workspace.diff`, keyed by `(workspace_id, machine)` (`Runs::OnMachine`),
  serving any live Workspace (bound or unbound).
- `WorkspaceChangesSnapshot` and `WorkspaceDiffSnapshot` replace
  `TaskChangesSnapshot` and `TaskDiffSnapshot` (along with
  `WorkspaceChangedFile` and `WorkspaceCommit`), dropping `work_id` and
  `identifier`. Scripts reading `lf work diff --json` no longer receive those
  two fields. Every remaining key is required, including explicit `null` values
  for `files[].old_path` and `files[].lines` in `workspace.changes`, and
  `head_commit` and `path` in `workspace.diff`.
- Session records include a required `id` inside each non-null `workspace`.
  The value is `null` when the path has no live Workspace.
