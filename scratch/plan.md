# LOO-1137 Return server connection slots when greetings stall or clients disconnect

The [incident record](incident-server-connections.md) traces the 64 occupied
slots to greetings waiting for Work. The [concept review](concept-review.html)
records the Pass 1 findings that led to Pass 2.

## Built

- `998eb8768e` moves peer subscription placement into shared reader setup so cancellation and EOF can return their slots during a stalled placement. Peer readers are now keyed by peer repository and the unplaced read; one extra reader when a peer and a local client watch the same Task (review finding 5, left).
- Pass 1, `4061f40785`, answers hellos from a held Machine identity, lists a client only after its welcome is sent (the row owns the slot), gates saved phone access on identity and closes phone links whose welcome lacks the paired Machine.
- Pass 2, `c01e9395e`, gives the reading to `Identity` and sends saved and explicit phone setup through one wait. `--off` cancels pending setup, and status gives the read error while identity is missing.

## Decisions for ship-review

- Unix, SSH and review clients greet during a Work stall. The existing 12-thread pool still serves requests that need Work. LOO-1138 owns load shedding and saying a stall out loud; a stall now reads as connected clients whose requests do not return.
- Saved phone access opens after the first successful identity read. A phone is never welcomed without identity.
- **Explicit enable waits (review Q1 a, taken headless).** Passed over: the built immediate refusal (b) — clearer at that instant, but two behaviours for one missing fact and a rerun by hand. Cost of a: during a long stall the command times out after 60 s and phone access turns on later with nobody watching, as slow Tailscale already allows.
- **Identity type and status text land in this PR (review Q2 a, taken headless).** Passed over: ship Pass 1 as built and file the tidy-up.
- Identity refreshes on admitted hellos so a Machine rename shows up later; bursts coalesce into one background read (review finding 4, left as decided).
- The phone link fix ships with the server fix; concurrent phone requests share welcome validation and cleanup.

## Verification (Pass 1)

- 72 Unix clients each received a welcome while the first identity read was blocked. All 64 slots returned, status was empty, and a later welcome carried the identity after release. A socket that could not take its welcome stayed out of the client list.
- Focused Rust checks passed for saved phone access, explicit enable refusal, retry and disable, the real server phone setup and restart fixtures, unreadable stores, peer placement, Task watches, resume checkpoints, ticket bypass and documented commands. `cargo fmt --check` passed.
- `MobileControlConnectionTests` passed with both a missing and a different Machine identity. The rejected carrier closed and the next request succeeded.

## Verification (Pass 2)

- 13 focused Rust checks passed. The 72-client and failed-welcome regressions returned their slots. A waiting enable opened after the read was released, and `--off` superseded a waiting enable. The real server fixtures passed without polling greetings before setup, including restart, port repair and owner change.
- With an unreadable store, phone status reported the SQLite error while local configuration reads and edits completed. Browser WebSocket admission, documented commands and formatting passed.
- Deferred to review: the installed demo. Stall Work, confirm `lf server status` answers and Desktop stays connected, then verify that a paired physical iPhone reconnects after `lf install`.

## Deferred findings

- Stall visibility and load shedding: LOO-1138 (review finding 6), starting from the "connected, nothing answers" picture this branch creates.
- macOS FSEvents deadlock: LOO-1136. Store reuse: LOO-843.

Start review from [the reading order](tour.yaml).
