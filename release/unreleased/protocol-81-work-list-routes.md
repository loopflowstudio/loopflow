# Update clients and servers together for protocol 81

Update the CLI, Loopflow Desktop, Loopflow Mobile and all connected Machine
servers together. The handshake requires revision 81 on both sides.
No SQLite migration or manual cleanup is required.

`WorkList` (returned by `work.ls` and `lf work ls --all --json`) now includes a
required `routes` map from listed `WorkId` to the answering Machine's default
route `MachineId`. Work with an unresolved route stays in `works` without a
`routes` entry. Live `work.ls` subscriptions emit a new list when config
changes a route, even when `revisions.planning` is unchanged.

Loopflow Desktop uses `WorkList.routes` to gate, describe, and pin **Attend**
on unheld Work — including `machine.tasks` preferences and Work claimed by a
teammate. Stale Desktop snapshot caches on disk without `routes` are discarded
automatically on launch.
