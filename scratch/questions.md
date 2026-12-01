# LOO-1137 open choices (headless realign, 2026-12-01)

All reversible; recommended options taken, listed in the plan's Decisions for ship-review.

- First review Q1 (stalled Work): non-phone clients let in. LOO-1138 owns shedding.
- Second review Q1 (phone at cold start): phone access closed until identity is held (a). Alternatives b (let in, told retry) and c (phone-only).
- Second review Q2: phone link-release fix in this PR (a), not its own Task.
- Review finding 6: identity refreshed per hello rather than read once; revisit if it shows in the blocking pool.
- Pass 1 scopes the pending identity status to saved, enabled phone access. An explicit enable checks identity even if no approval is saved.
- Pass 1 verifies identity inside the phone's shared connection-opening task. Concurrent callers share that verification and its cleanup.
