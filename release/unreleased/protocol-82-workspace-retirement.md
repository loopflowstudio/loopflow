# Update clients and servers together for protocol 82

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol 82 requires an exact match (`x-revision: 82`,
`x-min-revision: 82`). Older clients receive `incompatible` at handshake.

This release includes an additive SQLite migration that adds a typed `cause`
column to `task_retirements` and backfills existing rows. No manual migration
steps are required.

`Workspace` (in `machine.state`, `workspace.ls`, and `work.show`) adds a
required-nullable `retirement` field (`{ cause, needs_person, sentence } | null`)
explaining why an ended Work's live checkout is still on disk.

- `lf abandon` / `lf work abandon` prints a single sentence naming the blocker
  and recovery command when a checkout cannot be removed (for example,
  `lf work abandon <short-id> --force`), rather than separate stderr and
  generic stdout lines.
- `lf work show`, `lf machine state`, and `lf worktree ls` print the same
  sentence on retained Workspaces.
- Loopflow Desktop shows `retirement.sentence` in the Workspace **Brief**
  (hiding Sync, Publish, and Move while retiring), adds **Show** to single-Work
  abandon Notices to open the retained Workspace, and lists live checkouts with
  `needs_person: true` in the top-bar Machine health popover.
