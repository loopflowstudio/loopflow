# LOO-1137 open choices (headless realign, 2026-12-01)

All reversible; recommended options taken, listed in the plan's Decisions for ship-review.

- First review Q1 (stalled Work): non-phone clients let in. LOO-1138 owns shedding.
- Second review Q1 (phone at cold start): phone access closed until identity is held (a).
- Second review Q2: phone link-release fix in this PR (a), not its own Task.
- Review finding 6 / third review finding 4: identity refreshed per hello rather than read once; revisit if it shows in the blocking pool.
- Third review Q1: explicit `lf server mobile` waits for identity like saved access (a) instead of the built immediate refusal (b).
- Third review Q2: Identity type and failure-text status land in this PR (a), not a follow-up Task.
