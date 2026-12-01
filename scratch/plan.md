# LOO-1137 Return server connection slots when greetings stall or clients disconnect

The [incident record](incident-server-connections.md) traces the 64 occupied
slots to greetings waiting for Work. The [concept review](concept-review.html)
records the Pass 1 findings that led to Pass 2.

## Built

- `998eb8768e` moves peer subscription placement into shared reader setup so cancellation and EOF can return their slots during a stalled placement. Peer readers are now keyed by peer repository and the unplaced read; one extra reader when a peer and a local client watch the same Task (review finding 5, dropped in all reviews).
- Pass 1, `4061f40785`, answers hellos from a held Machine identity, lists a client only after its welcome is sent (the row owns the slot), gates saved phone access on identity and closes phone links whose welcome lacks the paired Machine.
- Pass 2, `c01e9395e`, gives the reading to `Identity` and sends saved and explicit phone setup through one wait. `--off` cancels pending setup, and status gives the read error while identity is missing.

## Decisions for ship-review

- Unix, SSH and review clients greet during a Work stall. The existing 12-thread pool still serves requests that need Work. LOO-1138 owns load shedding and saying a stall out loud; a stall now reads as connected clients whose requests do not return.
- Saved phone access opens after the first successful identity read. A phone is never welcomed without identity.
- **Explicit enable waits (review Q1 a, taken headless).** Passed over: the built immediate refusal (b) — clearer at that instant, but two behaviours for one missing fact and a rerun by hand. Cost of a: during a long stall the command times out after 60 s and phone access turns on later with nobody watching, as slow Tailscale already allows.
- **Identity type and status text land in this PR (review Q2 a, taken headless).** Passed over: ship Pass 1 as built and file the tidy-up.
- **Identity is read until it succeeds, then held for the life of the server (fourth review finding 1 / Q1 a, taken headless).** Passed over: the built per-hello refresh (b). It is the only reason `Identity` needs keep-the-last-good rules, it opens the store on the pool a Work stall fills, and its one benefit, a renamed Machine in a later welcome, lands in `welcome.machine`, whose only reader (`RemoteMobileClient.identity(_:)`) takes `id`. A rename now reaches greetings after the next server start; `lf install` restarts the server. A store swapped under a running server keeps serving the old ID until restart; no product path does that.
- **`--off` hanging during a stall goes with LOO-1138 (fourth review finding 2 / Q2 a, taken headless).** Predates this branch: `manage` awaits `save_disabled` on the shared blocking pool (`rust/loopflow/src/server/remote.rs:97-113`). Passed over: fix it here so the `docs/server.md` sentence about `--off` holds during a stall from day one.
- The phone link fix ships with the server fix; concurrent phone requests share welcome validation and cleanup.

## Pass 3 (next): hold the identity once read

Delivers a server that reads its Machine identity once per start and never again while healthy. Teaches whether anything besides the phone depended on the refresh.

- `rust/loopflow/src/server/service.rs` `Identity`: `current()` asks for a read only while nothing is held; `keep` returns after the first success; a failure replaces the held error and warns once per changed message. Delete `send_if_modified` and `warned`. `known()`, `missing()`, phone setup and status stay as they are. Sketch in `scratch/concept-review.html` finding 1.
- `rust/loopflow/src/server/README.md:328-336`: drop the refresh, coalescing, rename and "failed refresh keeps the previous reading" sentences; say the reading is read once at start, retried by hellos until it succeeds. Use "Machine identity" there and in the phone section (fourth review finding 4); check `docs/server.md` uses the same name.
- Test: a hello after a successful read does not trigger a second read (the 72-client test already asserts one read; extend it or add one that greets after release and counts reads). Keep the failed-first-read-then-hello-retries case covered. Rerun the phone setup and restart fixtures in `rust/loopflow/tests/transport_tests.rs` that depend on identity.

## Verification (Pass 1)

- 72 Unix clients each received a welcome while the first identity read was blocked. All 64 slots returned, status was empty, and a later welcome carried the identity after release. A socket that could not take its welcome stayed out of the client list.
- Focused Rust checks passed for saved phone access, explicit enable refusal, retry and disable, the real server phone setup and restart fixtures, unreadable stores, peer placement, Task watches, resume checkpoints, ticket bypass and documented commands. `cargo fmt --check` passed.
- `MobileControlConnectionTests` passed with both a missing and a different Machine identity. The rejected carrier closed and the next request succeeded.

## Verification (Pass 2)

- 13 focused Rust checks passed. The 72-client and failed-welcome regressions returned their slots. A waiting enable opened after the read was released, and `--off` superseded a waiting enable. The real server fixtures passed without polling greetings before setup, including restart, port repair and owner change.
- With an unreadable store, phone status reported the SQLite error while local configuration reads and edits completed. Browser WebSocket admission, documented commands and formatting passed.
- Deferred to review: the installed demo. Stall Work, confirm `lf server status` answers and Desktop stays connected, then verify that a paired physical iPhone reconnects after `lf install`.

## Deferred findings

- Stall visibility and load shedding: LOO-1138 (review finding 6), starting from the "connected, nothing answers" picture this branch creates. Add to it: the phone access manager awaits file saves on the shared pool, so `lf server mobile --off` and every later `--status` hang during a stall (fourth review finding 2). Takes saves on their own thread, or a manager that keeps answering while a save is in flight.
- A failed first identity read is retried only when a local client connects (fourth review finding 3, dropped): not seen; the cure would be a retry while a phone bind waits.
- macOS FSEvents deadlock: LOO-1136. Store reuse: LOO-843.

Start review from [the reading order](tour.yaml).
