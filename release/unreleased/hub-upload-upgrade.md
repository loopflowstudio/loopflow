### Finish uploads before upgrading the hub

Pause edits before upgrading either side. On plan protocol v1 or v2, an
unacknowledged upload blocks the sender's upgrade to protect newer hub edits.
On v2, a spoke must also sync pending Work settings, even after the hub
acknowledges an upload. The old format cannot identify removed keys, so this
includes additions and changes. The error lists the repository, hub and any
unacknowledged sequence. The hub cannot check which senders missed a reply.

If either side already upgraded with edits outstanding, the upload is
unreadable or you cannot verify the pairing or finish syncing, stop.
Preserve both stores and backups together. Never clear the queue, switch
hubs or open an upgraded store with an older build.

On compatible old builds, check every shared repository on each spoke.

1. Verify the original repository ID with `lf repo` and remote hub ID with
   `lf repo tracker --json` (`hub.machine_id`). A local hub can report
   `nothing unsent` without syncing.
2. Run `lf task sync` (v0.16.1) or `lf work sync` (plan protocol v2) without
   an issue ID. Resolve errors and `not taken` refusals. Repeat until you see
   `nothing unsent` and `lf repo tracker` confirms no pending edits or errors.
3. Let the original hub finish syncing any rentals. Verify each rental has
   no unsent edits, then upgrade all Machines together.
