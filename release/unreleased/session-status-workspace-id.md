# `SessionStatus.workspace_id` requires protocol revision 59

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 59 (`x-revision: 59`,
`x-min-revision: 59`). Older clients receive `incompatible` at handshake. No
SQLite migration or manual cleanup is required.

Custom clients must decode required-nullable `workspace_id` (`WorkspaceId | null`)
on `SessionStatus` across `machine.state`, `machines.state`,
`lf machine state --json`, `work.show`, `work.attend`, `work.auto`, and
`session.show` (under `status`), and remove top-level `Session.workspace_id`.

`workspace_id` reports the live Workspace whose path equals or is the closest
ancestor of the Session's normalized working directory, or `null` when outside
every live Workspace (a working directory inside an unregistered nested Git
repository beneath a live Workspace maps to the enclosing Workspace). An
already-open Session recorded before this upgrade through a symlinked path
(such as `/var/...` vs `/private/var/...` on macOS) reports `workspace_id: null`
until restarted or relocated; managed checkouts under `~/.lf/workspaces/` are
unaffected.

Desktop Workspace pages use `SessionStatus.workspace_id` from `MachineState` to
show only Sessions in that Workspace from the first frame and watch only the
Sessions open in their panes.
