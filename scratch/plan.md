# LOO-1137: Return server connection slots when greetings stall or clients disconnect

Incident record: `scratch/incident-server-connections.md` (prevention proposal 2).
Concept review: `scratch/concept-review.html` (2026-12-01, second review, at
`998eb8768`). This plan follows its findings and recommended answers.

## State at HEAD

| Part | State |
|---|---|
| Peer subscription placement in reader setup (`subscriptions.rs`, `service.rs`) | Built in `998eb8768`, three focused tests passed |
| Greeting that never reads Work; welcomed-only client list | **Not built.** `welcome()` is the released code; the incident can still happen on this branch |
| Phone access gated on held identity | Not built |
| Phone releases a link whose welcome it rejects | Not built |
| `rust/loopflow/src/server/README.md` | Describes the unbuilt greeting as fact; becomes true with Pass 1 |

The branch must not publish until Pass 1 is in (review finding 5).

## User-visible outcome

When Work stalls (a blocked `observe::Cache`, a slow store read):

- `hello` is answered with `welcome` at once from the held Machine reading.
  Slots return through the session loop's existing EOF path.
- Hooks, CLI, Desktop, review pages and peers connect; a request that needs
  Work waits on the client's own clock, one that needs none still answers.
- `lf server status` lists only welcomed connections.
- Phone access opens only once the server holds its identity. A paired phone
  reconnecting through `lf install` (cold start) sees its ordinary
  cannot-reach state for a moment, then connects on its own retry. If the
  server starts into a stall, `lf server mobile status` says not ready and why.
- A phone that rejects a welcome (no identity, different Machine) closes that
  link and greets again on the next request, instead of holding a slot until
  force-quit.
- A peer whose `subscribe` placement stalls no longer stops its session from
  reading the socket (built).
- After recovery nothing needs restarting.

## Decisions (headless; marked for ship-review)

All reversible: no wire or revision change.

1. **Stalled Work lets non-phone connections in** (first review Q1 a).
   Passed over: refusing hellos after 2s with `unavailable`; it refuses clients
   that need no Work and never reaches hooks. Load shedding belongs to LOO-1138.
   Cost kept: welcomed requests queue behind the 12-thread blocking pool
   (`server/mod.rs:45`) during a long stall.
2. **Phone access is closed until the Machine knows its identity** (second
   review Q1 a). Passed over: (b) let the phone in and tell it to retry, which
   leaves `mobile status` saying ready while every phone is turned away and puts
   a carrier rule in the shared `welcome()`; (c) phone-only fix, which leaves
   phones on today's app stuck after every restart. Also passed over: reading
   identity before listening anywhere (a stall at start leaves the Unix socket
   unbound and `require_server` replaces a running server); the phone asking
   after connect (irreversible for shipped phones).
3. **The phone fix ships in this PR** (second review Q2 a). Passed over: its
   own Task, which leaves the phone holding a slot on a Machine it rejects.
4. **Identity refreshes per hello, not once** (review finding 6). Passed over:
   read until first success then stop; smaller, but the label stays stale after
   a rename until restart. Revisit if the per-hello read shows in the pool.

## Design

### 1. Held identity (`service.rs`, `Clients` at :138)

- `Clients` gains `machine: watch::Sender<Option<Value>>` and `hello: Arc<Notify>`.
- `run()` spawns one `keep_identity(clients)` task: loop {
  `spawn_blocking(isolate(Read::MachineSelf.read))`; `Ok` → `send_replace(Some)`;
  `Err` → warn once, keep the last value; `hello.notified().await` }. One task,
  one read at a time; `notify_one` coalesces a burst. The held value never
  returns to `None` once set.
- `welcome()`: take the slot, `notify_one()`, copy the held value into
  `Welcome.machine`, send, then create `Listed` (client id generated before the
  send) and log "Server connection welcomed". No Work read, no deadline, no
  early-frame handling.
- Delete: per-hello `spawn_blocking(Read::MachineSelf)` in `welcome()`, and
  `Listed::new` + welcomed log before the send.
- Tests drive `keep_identity` through a `#[cfg(test)]` read hook.

### 2. Phone access waits for identity (`remote.rs` `manage()`, :45)

- `manage()` takes a `watch::Receiver<Option<Value>>` from `Clients`.
- Every bind of the saved configuration (startup at :72 and the retry path)
  first `wait_for(Option::is_some)`. Until then `Status { ready: false, error:
  Some("This Machine has not read its identity yet") }`.
- Explicit `Configure` (mobile enable) with no identity held is refused at once
  with that sentence (no wait: waiting would hang the command for a stall).
- Once open, phone access stays open through later stalls (held value never
  clears).

### 3. Phone releases a rejected link (`swift/LoopflowMobile/RemoteMobileClient.swift:231`)

In `connection()`, wrap the identity check: on throw, `opening = nil`,
`await link.close()`, rethrow. Next request greets again. Add a test beside
the existing mobile client tests (`swift/LoopflowTests/` or
`LoopflowiOSTests/`) where a first welcome has `machine: null` and a second
carries the saved id: the second request succeeds.

### 4. `Placement` loses `FollowTask` (review finding 4, `subscriptions.rs:32`, `service.rs:1335`)

`Key` carries `peer: Option<RepositoryId>`; the producer computes
`peer.is_none() && query.follows_task()` where it uses it (`subscriptions.rs:145`).
The `Placement` enum and the three-arm match in `session()` go.

**Must survive:** `MAX_CONNECTIONS = 64`; zero-permit `status`; ticket
`Attach` / `/v1/ticket` bypass; `Welcome { machine: null }` when the registry
has never been readable (`tests/served_reads.rs:282`); mobile id verification;
synchronous `Member` drop on `Cancel` before ID reuse; acknowledgement gated on
`latest.ready`; `watch_custom_home` permit-based idle detection; wire
`REVISION = 11` / `MIN_REVISION = 10`.

## Passes

### Pass 1 (next): greeting, phone gate, phone release, `Placement` cleanup

Delivers the outage fix end to end. Teaches whether fixtures depend on a
welcome reading the registry in the same hello.

Tests:
- `service.rs` unit (Unix) with identity read blocked: 72 clients hello and
  drop → each welcomed, `slots` back to 64, `status` lists none, one read ran;
  release → a later welcome carries the identity; failed `Welcome` send leaves
  no row and returns the slot.
- `remote.rs` unit: saved enabled config with no identity held → `status.ready`
  false with the sentence; identity arrives → binds. Explicit configure with
  none held → refused with the sentence. This is the server half of the
  cold-start phone acceptance.
- `tests/transport_tests.rs:3130` expects a just-registered Machine in the next
  welcome: poll `connect().welcome()` until it matches (bounded).
- Existing peer placement tests still pass after the `Placement` change.
- Swift: the rejected-link test above (CI runs it if this Machine can't).
- README: reconcile `server/README.md` with the built greeting, the phone gate
  and its status sentence; check `swift/LoopflowiOS/README.md` if it describes
  reconnect behavior.

### Pass 2 (if needed): review fixes from concept-review of Pass 1.

## Demo

```bash
cargo test -p loopflow --lib server::service::tests::
cargo test -p loopflow --lib server::remote::tests::
```

What a person sees: with Work stalled, `lf server status` answers and lists
live connections only; Desktop stays connected; after `lf install` a paired
phone reconnects by itself.

Shallow checkout: `rust/loopflow-storage/build.rs` needs
`LOOPFLOW_MIGRATION_ORDER` covering the base's migrations, or unshallow.

## Concurrent work

PR #2064 (open) edits `service.rs` around `LocalAuthority`, `Start::Request`
and `continuing()`, not `welcome()`, `Clients` or `Listed`. Keep its steering
hunks if it lands first.

## Exclusions

- macOS FSEvents deadlock (incident proposal 1): LOO-1136.
- Work readiness probe, install replacement on stall, `require_server`
  reporting, load shedding during a stall: LOO-1138.
- Store reuse: LOO-843.
- Raising `MAX_CONNECTIONS` or idle-age eviction: rejected in the brief.

## Deferred findings

- A home with no store never gets identity, so phone access never opens; the
  refusal now shows on the Machine (`mobile status`) instead of the phone.
  Clears after `lf init` via the per-hello refresh. No separate work.
- Peers during a cold stall are welcomed with `machine: null`; checked safe
  (`peers.rs`, `machine/client.rs` verify by probe).

## Done when

1. With the identity read blocked, >64 clients hello and drop on Unix and are
   all welcomed; every slot returns, status lists none, one read runs.
2. Releasing the read lets a later welcome carry identity; a never-readable
   registry still welcomes with `machine: null`.
3. A failed `Welcome` send leaves no row and no held slot.
4. Phone access is not ready, with the sentence, until identity is held; then
   binds without intervention. Explicit enable with none held is refused.
5. A phone that rejects a welcome greets again on its next request.
6. Ticket `Attach` still bypasses admission; peer placement tests pass.
7. Focused tests pass, `cargo fmt` clean, READMEs match.
