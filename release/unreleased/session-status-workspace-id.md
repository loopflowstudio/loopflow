# `SessionStatus.workspace_id` requires protocol revision 59

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Older clients receive `incompatible` at handshake. No SQLite
migration is required.

Custom clients must accept `workspace_id` on every `SessionStatus`, including
those in `lf machine state --json`. In `session.show`, move the field from
`workspace_id` to `status.workspace_id`. The key is required and holds the ID
of the closest enclosing live Workspace or `null`.

Sessions opened through a symlink before the upgrade may report `null` until
restarted or relocated. Managed checkouts under `~/.lf/workspaces/` are unaffected.

Desktop now lists the Workspace’s conversations immediately and watches only
those open in its panes.
