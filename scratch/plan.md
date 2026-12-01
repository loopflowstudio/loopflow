# LOO-1137: Return server connection slots when greetings stall or clients disconnect

Incident record: `scratch/incident-server-connections.md` (prevention proposal 2).
Concept review: `scratch/concept-review.html` (2026-12-01). This plan follows
its findings; the earlier plan (single-flight `IdentityLookup`, 2s deadline,
carrier race, early-frame queue, `SubscriptionRegistration`) is replaced, not
extended. Nothing is built yet.

## User-visible outcome

When Work stalls (a blocked `observe::Cache`, a slow store read):

- `hello` is answered with `welcome` at once. The greeting no longer reads
  Work, so it cannot wait on it. Slots return through the session loop's
  existing EOF path.
- Hooks, CLI, Desktop, review pages and peers connect; a request that needs
  Work waits on the client's own clock, one that needs none still answers.
- `lf server status` lists only welcomed connections.
- The phone still verifies the Machine it reached by `welcome.machine.id`.
- A peer whose `subscribe` placement stalls no longer stops its session from
  reading the socket: EOF returns the slot, `cancel` frees the ID, other
  requests keep running.
- After recovery nothing needs restarting, because no hello was refused.

## Decisions (headless; marked for ship-review)

Concept review questions, answered with the recommended option. Both are
reversible (no wire or client change).

1. **Stalled Work: let connections in (review Q1 a).** Passed over: refusing
   hellos after 2s with `unavailable` (the old plan). It names Machine
   identity, which nobody asked about, refuses clients that need no Work, and
   never reaches hooks (their 2s budget expires first). Shedding load during
   a stall belongs to LOO-1138's Work probe, which covers every stall.
   Cost kept: during a long stall welcomed requests queue as closures behind
   the 12-thread blocking pool (`server/mod.rs:45`); disconnect aborts the
   answer and a queued read checks its requester when it starts
   (`service.rs:2288-2303`).
2. **Identity stays in the greeting, served from a held copy (review Q2 a).**
   Passed over: the phone asking after connect (needs a phone update; a phone
   on today's app could not reach an updated Machine). Also passed over:
   reading only the row id once at startup (label goes stale until restart).
3. **Peer subscription placement moves into the producer (review finding 6).**
   Passed over: the old plan's `SubscriptionRegistration { Placing | Live |
   Cancelled }` + attach handle, which added a lifecycle no one sees.
   Checking `subscriptions.rs` during `write-docs` showed `Delivery::deliver`
   already gates the `response {result: null}` acknowledgement on
   `latest.ready`, which is set only after setup succeeds (`subscriptions.rs:284,631,697`),
   and `service::unavailable` already preserves `engine::Error` codes via
   `Error::refused` (`service.rs:2086`). Running placement in the producer
   before `latest.ready = true` keeps pre-acknowledgement refusal ordering
   (and `PeerSubscription::open` unchanged); the only behavior difference is
   that a local client and a peer asking for the same read no longer share a
   producer.

## Design

### 1. The server holds its identity (`Clients`)

`rust/loopflow/src/server/service.rs`

- `Clients` gains `machine: Arc<Mutex<Option<Value>>>` and
  `hello: Arc<Notify>`.
- `run()` (`service.rs:229`, `Clients` made at :265) spawns one
  `keep_identity(clients)` task: loop { `spawn_blocking(isolate(Read::MachineSelf.read))`;
  on `Ok(machine)` store it; on `Err` warn once and keep the last value;
  `clients.hello.notified().await` }. One task means one read at a time;
  `notify_one` stores a permit, so a burst of hellos coalesces into one refresh.
- `welcome()` (`service.rs:656`): after taking the slot, `notify_one()`, copy
  the held value into `Welcome.machine`, send, and only then create `Listed`
  and log "Server connection welcomed". The client id is generated before the
  send (`Listed::new` takes it instead of making one at :169). Nothing
  unbounded sits between the slot and the session loop, so `welcome()` never
  reads the carrier: no deadline, no early frames, no new error.
- Tests drive `keep_identity` through a `#[cfg(test)]` read hook, not a
  production parameter.

Semantics change, on purpose: `welcome.machine` is the last successful
reading (null until one lands), refreshed one hello late. A renamed Machine
shows its new label on the next connection; no client reads the label from
the welcome. If the registry fails after a success, the welcome keeps the old
identity.

### 2. Peer subscription placement in the producer

`rust/loopflow/src/server/service.rs:1335-1371`, `subscriptions.rs:100-135, 440-460`

- `Start::Subscribe` no longer awaits `spawn_blocking(origin.place(query))`.
  `subscriptions.join` takes the read as the peer sent it plus the sender's
  repository (part of `Key`), and `Member` is made synchronously as today.
- The producer places before setup sets `latest.ready = true`, inside its
  existing blocking work. Because `Delivery::deliver` withholds the
  `response {result: null}` acknowledgement until `latest.ready` is true and
  `service::unavailable` preserves `engine::Error` codes (`NotFound` from
  `repository_path`), a placement refusal ends the subscription with that
  error and no prior acknowledgement, keeping `peers.rs` (`PeerSubscription::open`)
  unchanged.
- `Cancel` and EOF drop `Member` as today; `Inflight.checkpoints` keeps its
  type.

### What goes

- Per-hello `spawn_blocking(Read::MachineSelf)` in `welcome()` (`service.rs:744-756`).
- `Listed::new` and the welcomed log before the send (`service.rs:733-741`).
- Inline placement await in `Start::Subscribe` (`service.rs:1338-1351`).

**Must survive:** `MAX_CONNECTIONS = 64`; zero-permit `status`; ticket
`Attach` / `/v1/ticket` bypass; `Welcome { machine: null }` when the registry
has never been readable (`tests/served_reads.rs:282`); mobile id
verification; synchronous `Member` drop on `Cancel` before ID reuse
(`subscriptions.rs:82`); `watch_custom_home` permit-based idle detection;
wire `REVISION = 11` / `MIN_REVISION = 10` and every client unchanged.

## Passes

### Pass 1: held identity + welcomed-only list

Delivers the outage fix end to end. Teaches whether any fixture depends on a
welcome reading the registry in the same hello.

- `keep_identity`, `Clients.machine`/`hello`, `welcome()` copy, `Listed` after send.
- Unit tests in `service.rs` (Unix carrier) with the identity read blocked:
  72 clients hello and drop → each gets `welcome`, `slots` returns to 64,
  `status(&clients)` lists none, the read ran once; release it → the next
  hello nudges a refresh and a later welcome carries the new identity;
  failed `Welcome` send leaves no row and returns the slot.
- One WebSocket check (`remote.rs` or `loopback.rs`) that a blocked read does
  not delay `welcome` there; they share `welcome()` so one carrier suffices.
- `tests/transport_tests.rs:3130` registers a Machine and expects it in the
  very next welcome. Under this design that welcome can be one behind: the
  fixture polls `connect().welcome()` until it matches (bounded), since an
  exact identity in the hello right after a registry write is what changes.
- `rust/loopflow/src/server/README.md` (written in `write-docs`): documents
  `welcome` answering immediately from the held Machine reading, welcomed-only
  `status.clients`, and peer subscription placement inside reader setup.

### Pass 2: peer subscription placement

- Design §2, plus a `service.rs` test: peer `Subscribe` with placement
  blocked → a concurrent request answers, `Cancel` frees the ID, EOF ends the
  session and returns the slot, and releasing placement leaks no demand; a
  refused placement arrives as a terminal error with its own code.

## Demo

```bash
cargo test -p loopflow --lib server::service::tests::
cargo test -p loopflow --lib server::remote::tests::   # or loopback, whichever carries the WS check
```

What a person would see: with Work stalled, `lf server status` answers and
lists live connections only; Desktop stays connected and recovers without a
server restart.

Shallow checkout (`git rev-parse --is-shallow-repository` is `true`):
`rust/loopflow-storage/build.rs` needs `LOOPFLOW_MIGRATION_ORDER` covering
the base's migrations, or unshallow, before `cargo test`.

## Concurrent work

PR #2064 (open) edits `service.rs` around `LocalAuthority`, `Start::Request`
and `continuing()`, not `welcome()`, `Clients`, `Listed` or `Start::Subscribe`.
Keep its steering hunks if it lands first.

## Exclusions

- macOS FSEvents deadlock (`observe.rs`, incident proposal 1): LOO-1136.
- Work readiness probe, install replacement on stall, `require_server`
  reporting, and load shedding during a stall (incident proposals 3–4,
  review finding 7): LOO-1138, already filed.
- Store reuse: LOO-843.
- Raising `MAX_CONNECTIONS` or idle-age eviction: rejected in the brief.

## Deferred findings

None beyond LOO-1138.

## Done when

1. With the identity read blocked, >64 clients hello and drop on Unix and are
   all welcomed; every slot returns, status lists none, one read runs.
2. Releasing the read lets a later welcome carry current identity; a never-
   readable registry still welcomes with `machine: null`.
3. A failed `Welcome` send leaves no row and no held slot.
4. Ticket `Attach` still bypasses admission.
5. A blocked peer subscription placement does not stop the session reading:
   EOF, `Cancel` and other requests proceed, no demand leaks.
6. Focused tests pass, `cargo fmt` clean, server README matches.
