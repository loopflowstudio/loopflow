# Kickoff decisions for c6f90a

- Count one saved instruction per logical send at the receiving Machine. Scoped delivery still gives each eligible Session its own read. Separate keys for identical text mean two sends. No content matching, global cross-gateway election or inference from old transcripts.
- Use the existing creation receipt store privately. A steer receipt survives the 24-hour answer sweep, retraction and the reader ending. A longer answer TTL still leaves the commit gap. A deterministic source alone loses both Task comment identity and the first delivery answer. The seven-day Attend table stores a Boolean and cannot return that answer.
- Save the initial identity and planning fence in the write transaction. Freeze the first publishable receipt before responding. A crash before any complete answer leaves enough to report the saved ID conservatively, without running delivery or sync again. A forwarding reservation alone proves no save.
- Keep the Work and Session chat composers' existing presentation. Test retention through uncertainty, a newer draft and explicit retry where supported. Mobile b998f9 owns phone state and remounts. No new Desktop outbox, retry control or device persistence in this code Flow.

## Concept review on 943e4a5edc

- Use the single SQLite slot to decide between a local save and a dispatch. A competing connection can resolve a candidate, but must adopt the recorded winner before any effect. No extra lock file per steer.
- Assume both stores are upgraded for same-key recovery. Welcome verifies Machine identity without attesting to durable steer handling. Prefer returning uncertainty to a hidden second send when support is unknown. Explicit same-key retry remains available. No protocol change or irreversible decision needed.
- Treat a drop as the reachable Work draft change during send. The field is disabled while busy. Check same-prefix edits at model level only. Keep ambiguous decode failures separate from definitive refusals.

## Shipping docs

- Treat the Mobile section of `docs/surfaces.md` as part of b998f9. Change only the Desktop sections here. The one-day warning also appears under Mobile and needs reconciliation when both changes ship.

## Direct recovery

- The receipt and its delivery types now live alongside the stored steer. The execution module re-exports them unchanged. This lets SQLite persist a typed conservative answer without copying a wire shape or serializing the incoming message.
- New answer cache fingerprints include the scoped digest and the outer operation hash. A legacy row with no durable record can still answer its operation after access checks. It cannot prove the original sender or support post-expiry recovery.
- On an unreadable key lookup stop with uncertainty. A different write kind can be reusing an admitted steer key, so the durable lookup applies to every keyed write. SQLite EXPLAIN on the two shipped migrations used the request_id primary keys for both reads and completion and the answered_at index for the sweep.

## Forwarding

- A Machine pin naming the gateway keeps the save there, matching preview. A remote owner can still learn the comment through normal planning sync. The move test checks no gateway steer before exchange and no additional copy afterward, since exchange itself can replicate direction.
- A competing writer seeing a pending dispatch reports uncertainty until the caller explicitly retries. A completed or locally committed winner can be adopted immediately. First refusals use the scoped answer cache. Recovery failures cannot disprove an earlier save.
- Routing opens a read-only registry. The first fixture run showed zero keyed frames because that connection cannot reserve. Use the writable answer store for the reservation. The network wait holds no SQLite transaction.

## Desktop

- A Work link failure can hide the first save. After that loss, treat a refusal on automatic reconnect as unconfirmed, matching Chat's explicit resend. A refusal on the first attempt still leaves the text editable. Limit this rule to steers. The local socket test reproduced the prior `unavailable` result in `.lf/scratch/socket-red.log`.
- A drop appends to the submitted draft. An edit or clear starts a new revision even if the text is identical. The original composer erased an identical replacement and stripped a matching first paragraph from another. See `.lf/scratch/desktop-red.log`. No new controls or persistence.

## Built review at 1e95893912

Treat performance measurement as a response choice for the same scoped steer. Swift ServerLink.swift:178–204 selects it from the current interaction while keeping the request ID. The server already makes that choice after expiry. Apply the same rule while cached. No new durable identity or protocol decision. The isolated probe changes only the wrapper between retries, and uses a fresh key for the reverse order.

## Measured replay

Keep the first successful cached response when serving the other shape from a saved steer. This preserves the original SQL counts on an exact measured repeat and avoids a cache write on each switch. Continue to replace stale refusals after a confirmed save. A dispatch alone still cannot establish success.

## Compress

Keep the private receipt format and the outer operation hash stable. Exercise loss after completion with a SQLite trigger on the isolated command_answers table. This lets the normal save finish before the cache write fails. The earlier interruption still stops immediately after the instruction commits. Keep the existing unkeyed storage callers on their current signatures.

## QA

Use loopback SSH between disposable Homes. The isolated Desktop app opens a Work link. Without a live Session, the UI send control stays disabled. Exercise the mounted Work composer’s submit action on the live transport as a supplemental check. Keep Comments presentation with Desktop. AGENTS.md requires a Desktop Flow for Swift UI changes. This code Flow covers retries and draft retention.

## Ship review

Group both Comments findings in one Desktop follow-up because they share the same body rendering path. Keep browser recovery separate. Neither card has been answered. Leave the Mobile paragraph to b998f9 at integration because that branch is editing the same paragraph and Q5a excludes Mobile. Suggested replacement for the two server claims in docs/surfaces.md under Unconfirmed steers follows.

> Resend through the original paired Machine. If both Machines supported [steer recovery](server.md#retry-a-steer-after-a-lost-reply) at the first send and still have their receipts, a Work move or answer cache expiry does not create a second instruction. Otherwise, check the Session before resending.
