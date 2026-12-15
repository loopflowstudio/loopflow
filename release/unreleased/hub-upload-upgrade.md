### Finish uploads before upgrading the hub

If your laptop misses the hub's reply to a title change, retrying on the
original builds preserves a newer title on the hub. An outstanding upload
blocks the sender's upgrade from plan protocol v1 or v2 and leaves the store
intact. The error identifies the repository, hub and upload sequence.

Pause edits before upgrading either side. The hub cannot check other Machines
for missed replies. On compatible old builds, check each shared repository on
every spoke. Verify the original repository ID with `lf repo` and remote hub ID
with `lf repo tracker --json` (`hub.machine_id`). A local hub can report
`nothing unsent` without an exchange.

Run `lf task sync` on v0.16.1 or `lf work sync` on plan protocol v2 without
an issue ID. Resolve errors and `not taken` refusals.
Repeat until the command reports `nothing unsent` and `lf repo tracker` shows
no pending plan edits or errors. For rentals, let the original hub finish
the exchange and verify the rental has no unsent edits. Then upgrade together.

If either side already upgraded with an upload outstanding, the upload is
unreadable, or you cannot verify the pairing or finish syncing, stop and
preserve both stores and backups for coordinated recovery. Never clear the
queue, switch hubs or open an upgraded store with an older build.
