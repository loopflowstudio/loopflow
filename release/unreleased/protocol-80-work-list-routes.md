# Update clients and servers together for protocol 80

Update the CLI, Loopflow Desktop, Loopflow Mobile and all connected Machine
servers together. The handshake requires revision 80 on both sides.
No SQLite migration or manual cleanup is required.

`WorkList` (returned by `work.ls` and `lf work ls --all --json`) now includes a
required `routes` map from listed `WorkId` to the answering Machine's default
route `MachineId`. A Work whose route cannot be resolved is omitted rather than
failing `work.ls`, and config changes that alter `routes` re-emit on live
`work.ls` subscriptions even when `revisions.planning` is unchanged.

Loopflow Desktop uses `WorkList.routes` to gate, describe, and pin **Attend**
on unheld Work — including `machine.tasks` preferences and Work claimed by a
teammate. Stale Desktop snapshot caches on disk without `routes` are discarded
automatically on launch.
