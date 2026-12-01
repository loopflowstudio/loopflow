# LOO-1137 Return server connection slots when greetings stall or clients disconnect

The [incident record](incident-server-connections.md) traces the 64 occupied
slots to greetings waiting for Work. The [concept review](concept-review.html)
reads Pass 1 as built: the outage path holds; the held identity has no type
and phone access answers its absence two ways.

## Built

- `998eb8768e` moves peer subscription placement into shared reader setup so cancellation and EOF can return their slots during a stalled placement. Peer readers are now keyed by peer repository and the unplaced read; one extra reader when a peer and a local client watch the same Task (review finding 5, left).
- Pass 1, `4061f40785`, answers hellos from a held Machine identity, lists a client only after its welcome is sent (the row owns the slot), gates saved phone access on identity and closes phone links whose welcome lacks the paired Machine. Explicit enable during the wait is refused with `IDENTITY_PENDING` (`rust/loopflow/src/server/remote.rs:33,94`).

## Pass 2: one Identity, one way to wait for it

Takes the review's recommended answers (Q1 a, Q2 a; headless, marked for ship-review below). No change to the connection path.

1. **Identity type.** Move `Clients.machine`, `Clients.hello`, `keep_identity` and the `#[cfg(test)] read_identity` field out of `Clients` (`rust/loopflow/src/server/service.rs:137-186`) into `Identity { held: watch::Sender<Result<Value, String>>, asked: Arc<Notify> }` with `current()` (welcome copies it and asks for a refresh), `known()` (waits for a good value), `missing()` (why, in the read's words) and `keep(read)`. Tests pass their reader to `keep`. `Clients` derives `Default` again. `remote::manage` takes identity once, not also through `clients`. Fix the stale `welcome()` comment: null means no successful read yet.
2. **Explicit enable waits.** `Control::Configure` no longer refuses; every bind, saved or asked for, goes through one path that awaits `identity.known()`. `--off` supersedes a waiting enable through the existing path; `lf server mobile` already waits up to 60 s. Delete `IDENTITY_PENDING`'s refusal, its test (`remote.rs:618`), and the three `wait_for_welcome_machine` calls ahead of an enable (`rust/loopflow/tests/transport_tests.rs:2879,3027,3094`; keep the helper only if `:3148` still needs it).
3. **Status says why.** `Control::Status` reads `identity.missing()`: "has not read its identity yet" before any answer, the read's error after a failure with no good value. A failure never replaces a held identity.
4. **Docs.** `rust/loopflow/src/server/README.md:794-798` and `docs/server.md:174`: explicit enable waits like saved access; status names the wait or the failure.

Tests to keep/add: enable during a blocked read binds after release with no rerun; `--off` during the wait leaves it off; status carries the failure text with an unreadable store; the 72-client welcome check and the phone fixtures still pass.

This pass teaches whether the waiting enable is clean through the real server fixtures (`server_mobile_changes_preserve_local_connections_and_saved_disable` and the restart fixtures) without polling.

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
- Deferred to review: the installed demo. Stall Work, confirm `lf server status` answers and Desktop stays connected, then verify that a paired physical iPhone reconnects after `lf install`.

## Deferred findings

- Stall visibility and load shedding: LOO-1138 (review finding 6), starting from the "connected, nothing answers" picture this branch creates.
- macOS FSEvents deadlock: LOO-1136. Store reuse: LOO-843.

Start review from [the reading order](tour.yaml).
