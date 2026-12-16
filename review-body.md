If the server saved a steer and lost the reply, retrying could add a second instruction. Resending the same keyed `steer.send` through the same gateway now returns the original steer ID, delivery receipt and owner's planning revision. A fresh key still sends a second instruction, even with identical text.

## How recovery works

- SQLite commits the instruction and a private receipt together, including the Task comment and event when applicable. If the writer stops before recording delivery details, the receipt confirms the save and leaves delivery unconfirmed. This reuses `creation_receipts` without a migration or wire format change.
- Before forwarding, the gateway records the destination and carries the key to that Machine. If the reply disappears, an explicit retry returns to the original Machine even after a Work move. Once the gateway records the owner's answer, it can replay it offline. Changing the operation under an admitted key returns `invalid`.
- After a lost peer reply, the gateway reports `outcome_unknown` for a steer and stops. The pool can automatically retry writes whose body provides replay protection and keyed `work.attend`.
- Desktop Work keeps the unconfirmed text separate from newer edits and drops. A refusal on reconnect cannot rule out an earlier save. Session Chat waits for **Resend** and reuses the original request, including its delivery mode.

## Verification

24 focused Rust tests and 10 Desktop tests passed. Coverage includes failure between commit and answer caching, competing SQLite connections, restart, cache expiry, peer disconnects, ownership changes, retraction, access checks and draft preservation. Formatting, Clippy for the Loopflow crate, repository rules and architecture checks passed.

In a loopback SSH check with disposable stores, a relay dropped the owner's reply after the save. With both servers restarted and SSH offline, the gateway still reported uncertainty. Restoring SSH and retrying returned the original ID and planning revision 37. The owner gained one steer, one comment and one Task event in total.

## Limits

Both Machines must have supported recovery at the first send and retained their receipts. Retry through the original gateway. An unkeyed send has no recovery record. The receipt describes the original save. Use `steer.get` for current delivery.

Mobile and browser resend behavior are outside this change. Desktop checks used isolated transports and a mounted composer. No live provider Session was launched. Full suites remain with CI.
