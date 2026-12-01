# LOO-1137 Return server connection slots when greetings stall or clients disconnect

The [incident record](incident-server-connections.md) traces the 64 occupied
slots to greetings waiting for Work. The [concept review](concept-review.html)
adds the paired phone's cold-start case.

## Built

- `998eb8768e` moves peer subscription placement into shared reader setup so cancellation and EOF can return their slots during a stalled placement.
- Pass 1, `4061f40785`, answers hellos from a held Machine identity, reports only welcomed clients, gates saved phone access on identity and closes links the phone rejects. Peer subscriptions now carry the sender repository directly.

## Decisions for ship-review

- Unix, SSH and review clients can greet during a Work stall. The existing 12-thread pool still serves requests that need Work. LOO-1138 owns load shedding and Work readiness.
- Saved phone access opens after the first successful identity read. A paired phone can reach the same saved address on retry. Status reports the pending identity while a saved approval waits, and explicit enable returns that reason immediately.
- Identity refreshes on admitted hellos so a Machine rename shows up later. Bursts coalesce into one background reader and a failed read retains its last answer.
- The phone link fix ships with the server fix. Concurrent phone requests share welcome validation and cleanup.

## Verification

- 72 Unix clients each received a welcome while the first identity read was blocked. All 64 slots returned, status was empty, and a later welcome carried the identity after release. A socket that could not take its welcome stayed out of the client list.
- Focused Rust checks passed for saved phone access, explicit enable refusal, retry and disable, the real server phone setup and restart fixtures, unreadable stores, peer placement, Task watches, resume checkpoints, ticket bypass and documented commands. `cargo fmt --check` passed.
- `MobileControlConnectionTests` passed with both a missing and a different Machine identity. The rejected carrier closed and the next request succeeded.
- The installed demo remains a review check. Stall Work, confirm `lf server status` answers and Desktop stays connected, then verify that a paired physical iPhone reconnects after `lf install`.

Start review from [the reading order](tour.yaml). LOO-1136 owns the macOS FSEvents
deadlock, and LOO-843 owns store reuse.
