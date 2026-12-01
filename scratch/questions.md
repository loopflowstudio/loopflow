# LOO-1137 open choices (headless realign, 2026-12-01)

All reversible; recommended options taken, listed in the plan's Decisions for ship-review.

- First review Q1 (stalled Work): non-phone clients let in. LOO-1138 owns shedding.
- Second review Q1 (phone at cold start): phone access closed until identity is held (a).
- Second review Q2: phone link-release fix in this PR (a), not its own Task.
- Fourth review Q1: identity read once per start, retried until it succeeds (a), replacing the per-hello refresh kept by two earlier passes (b).
- Fourth review Q2: `--off` hanging during a Work stall goes with LOO-1138 (a), not this PR (b).
- Third review Q1: explicit `lf server mobile` waits for identity like saved access (a) instead of the built immediate refusal (b).
- Third review Q2: Identity type and failure-text status land in this PR (a), not a follow-up Task.
- Fifth review Q1: LOO-1138 notes posted to its thread (a), not left to rediscovery (b).
- Compression uses one server instance for all three carriers. Each listener keeps its own admission checks.
