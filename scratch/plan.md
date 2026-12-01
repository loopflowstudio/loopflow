# LOO-1137: Return server connection slots when greetings stall or clients disconnect

## User-visible outcome

When Work stalls (such as a blocked `observe::Cache` or slow store read), clients opening control connections to `lf server` no longer wedge the 64-slot pool after disconnecting or timing out:

- Disconnecting during `hello` (hooks hitting their 2s deadline, CLI Ctrl-C, Desktop or Mobile cancelling a reconnect) returns the connection slot immediately and leaves no ghost row in `lf server status`.
- A client that stays connected during a stalled `hello` receives a typed `unavailable` error after 2 seconds and the connection closes, returning the slot.
- Concurrent `hello` arrivals across local Unix sockets (including SSH relays), Tailscale WebSockets, and loopback review WebSockets share at most one in-flight `Read::MachineSelf` blocking lookup instead of spawning up to 64 blocked threads.
- Once Work recovers, Desktop, CLI, hooks, Mobile, and browser review pages reconnect and get `welcome` and `server.diagnostics` without restarting the server.
- A peer Machine whose `subscribe` placement (`Origin::Machine`) stalls no longer blocks the session receive loop: disconnect (EOF) returns the connection slot immediately, `cancel` aborts placement and frees the request ID, and other requests on the same connection keep running.

## Demo & acceptance check

With an isolated blocked Machine identity lookup injected into `Clients` on both the Unix carrier (`service::connection`) and WebSocket carriers (`remote::connection` and `loopback`):

1. Connect and disconnect more than `MAX_CONNECTIONS` (e.g. 72) clients during the blocked lookup -> `slots.available_permits()` returns to `MAX_CONNECTIONS` promptly on EOF, `status(&clients)` stays empty (0 rows), and the blocking lookup closure ran exactly once across all attempts.
2. Connect a silent client during the blocked lookup -> within the 2s lookup bound it receives `ServerMessage::Error { id: None, code: ErrorCode::Unavailable, .. }`, the connection closes, and `slots.available_permits()` returns to `MAX_CONNECTIONS`.
3. Release the blocked lookup -> a fresh client receives `ServerMessage::Welcome` (with real Machine identity when `Read::MachineSelf` succeeds, or `machine: null` when it completes with a registry error), `server.diagnostics` succeeds, and a subsequent `hello` runs a new lookup rather than reusing the prior result.
4. While a peer `Subscribe` (`Origin::Machine`) is blocked in placement, disconnect the peer -> the server task exits immediately, drops `Listed`, returns its `slots` permit, and leaks no subscription demand when placement later finishes.

Headless verification command:

```bash
cargo test -p loopflow --lib server::service::tests::
cargo test -p loopflow --lib server::remote::tests::
cargo test -p loopflow --lib server::loopback::tests::
```

Note for shallow checkouts (`git rev-parse --is-shallow-repository` is `true` here): `rust/loopflow-storage/build.rs` needs first-parent migration history or `LOOPFLOW_MIGRATION_ORDER` covering HEAD's base migrations (the checked-in `rust/loopflow-storage/migration-order.txt` only lists 29 slugs and predates the 19 newer slugs on `origin/main`). Unshallow or supply a complete order file before running `cargo test` locally.

## Source of truth

- **Connection capacity:** the single `Arc<Semaphore>` (`MAX_CONNECTIONS = 64`) in `rust/loopflow/src/server/service.rs:264`, shared by `local`, `remote`, and `loopback`. A slot is held by a raw `OwnedSemaphorePermit` during bounded `welcome()` and transferred into `Listed` only after `Welcome` is sent.
- **Welcomed client table:** `Clients.listed` (`rust/loopflow/src/server/service.rs:137-208`). Entries represent welcomed connections only, from successful `send(Welcome)` until `Listed::drop`.
- **In-flight Machine identity lookup:** a single-flight `IdentityLookup` on `Clients`, holding at most one active `spawn_blocking` `Read::MachineSelf` execution across all carriers, cleared before waking waiters (and on unwind).
- **In-flight subscriptions:** `Inflight.checkpoints` in `service::session` (`rust/loopflow/src/server/service.rs:808-811`), backed by `SubscriptionRegistration` (`Placing | Live(Member) | Cancelled`) whose `Drop` synchronously releases `Member` on `Cancel`, terminal delivery, or connection close.

## Affected surfaces and consumers

All wire types and protocol revisions stay unchanged (`REVISION = 11`, `MIN_REVISION = 10`, `rust/loopflow-execution/src/machine/wire.rs`). No schema regeneration (`server_schema.json`) or Swift protocol decode change is required.

| Surface / consumer | File | Behavior with this change |
| --- | --- | --- |
| Local Unix socket & SSH relay (`lf server connect`) | `rust/loopflow/src/server/service.rs`, `connect.rs` | Uses updated `service::welcome` and passes carried early frames into `service::session`. |
| Tailscale mobile WebSocket (`/v1/machine`, `/v1/ticket`) | `rust/loopflow/src/server/remote.rs` | Shares `Clients.identity`, handles `Greeting::Session` with early frames, preserves `/v1/ticket` bypass. |
| Loopback review page WebSocket (`/<token>/machine`) | `rust/loopflow/src/server/loopback.rs` | Shares `Clients.identity`, handles `Greeting::Session` with early frames. |
| Rust CLI & hooks (`Connection`, `hook_request`) | `rust/loopflow-execution/src/machine/client.rs` | `accepted()` already decodes `Error { id: None, code: Unavailable }` into `engine::Error`; hooks (2s `HOOK_DEADLINE`) release server slots immediately on close. |
| Node plugin / hook client (`machineServer`) | `rust/loopflow-execution/src/harness/server_connection.js` | Already handles `message.type === "error"` as a recording gap (`unavailable: ...`) and closes. |
| Desktop & Mobile (`ServerLink.open`, `RemoteMobileClient`) | `swift/Loopflow/Services/ServerLink.swift`, `swift/LoopflowMobile/RemoteMobileClient.swift` | `ServerLink.open` decodes `Error(Unavailable)` into `ServerError` (backoff and retry; never mistakes a timeout for `machine: null`). Mobile identity verification (`welcome.machine["id"]`) stays intact. |
| Browser review page | `rust/loopflow-definitions/src/builtins/page/runtime.js` | Already displays null-id handshake error banners and handles close cleanly. |
| Custom-home idle watcher | `rust/loopflow/src/server/service.rs:399-497` | Checks `slots.available_permits() < MAX_CONNECTIONS` and `client_activity`; returned permits on failed/abandoned greetings let custom-home servers idle out normally. |
| Server protocol documentation | `rust/loopflow/src/server/README.md` | Document the 2s identity lookup bound, `unavailable` refusal on stall, and welcomed-only `clients` list. |

**Concurrent PR note:** Open PR #2064 (`Wake idle chats and Antigravity conversations when a steer arrives`) modifies `rust/loopflow/src/server/service.rs` around `LocalAuthority`, `Start::Request` (`SessionStart` and `terminals` forwarding to `request()`), and `continuing()`. It does not modify `welcome()`, `Clients`, `Listed`, `Greeting`, or `Start::Subscribe`. Keep changes isolated to those regions and preserve #2064's steering hunks if it merges before this branch lands.

## Design

### 1. Single-flight in-flight Machine identity lookup (`Clients`)

Add `identity: IdentityLookup` to `Clients` (`rust/loopflow/src/server/service.rs:137`) so local Unix, remote Tailscale WebSocket, and loopback WebSocket connections share one coordinator automatically and every test using `Clients` stays isolated without global statics:

- State: `Arc<Mutex<Option<watch::Receiver<Option<IdentityResult>>>>>` where `type IdentityResult = Result<serde_json::Value, String>`, plus `deadline: Duration` (`WELCOME_IDENTITY = Duration::from_secs(2)`) and the read closure (defaulting to `|| loopflow_execution::journal::request::isolate(|| Read::MachineSelf.read())`, overridable under `#[cfg(test)]`).
- On lookup request:
  1. Lock `inflight`. If `Some(rx)` is present, clone `rx` and release the lock.
  2. If `None`, create `let (tx, rx) = watch::channel(None)`, store `Some(rx.clone())`, release the lock, and spawn one detached `tokio::task::spawn_blocking` task.
  3. Inside the blocking task, hold a `Drop` guard (`ClearInflight`) that resets `*lock(&inflight) = None` on panic/unwind. In the normal completion path, clear `*lock(&inflight) = None` *before* calling `let _ = tx.send(Some(result))` and disarm the guard.
- Consequences:
  - Dropping a waiter's future (on EOF, fatal early frame, or 2s timeout) only drops its cloned `rx`. The registered `Some(rx0)` keeps `inflight` occupied until `spawn_blocking` actually returns, so even if all 64+ waiters disconnect or time out, at most **one** blocking lookup runs.
  - Because `inflight` is cleared before waking waiters, completed results are never cached across sequential welcomes; a new `hello` after completion always observes current identity/config.
  - If the blocking task panics, `ClearInflight` clears `inflight` and dropping `tx` wakes waiters with `RecvError` -> connection closes and returns its permit; future greetings are not wedged.

### 2. Bounded `welcome()` with carrier disconnect & early-frame handling

Refactor `welcome()` (`rust/loopflow/src/server/service.rs:656-776`) across all carriers (`C: Carrier`):

1. Parse first line (`Hello`, `Attach`, `Status`, invalid) and negotiate revision before taking any permit (unchanged).
2. Acquire raw `permit = slots.clone().try_acquire_owned()` (else send `Busy` and return `Ok(Greeting::Ended)`). Do **not** construct `Listed` or log `"Server connection welcomed"` yet.
3. Generate `client_id = uuid::Uuid::new_v4().to_string()` up front.
4. Start `let lookup = clients.machine_identity();` and `let deadline = tokio::time::sleep(clients.identity_deadline());`, pinning both *outside* the wait loop so early frames cannot reset the deadline or restart the watch wait.
5. Loop with `tokio::select! { biased; ... }` (lookup first, deadline second, `carrier.next()` third):
   - **`lookup` completes:**
     - `Ok(Ok(value))` -> `machine = Some(value)`, break to send `Welcome`.
     - `Ok(Err(error))` -> log `tracing::warn!(client = %client_id, %error, "Machine identity unavailable during server welcome")`, `machine = None`, break to send `Welcome` (preserves nullable identity for completed registry errors).
     - `Err(panic_err)` -> return `Err(panic_err)` (raw `permit` drops).
   - **`deadline` elapses (2s):**
     - `send(carrier, &ServerMessage::error(None, Error::new(ErrorCode::Unavailable, "Server could not read Machine identity in time; retry shortly"))).await?;`
     - Return `Ok(Greeting::Ended)` (raw `permit` drops; `send` is bounded by `SEND` = 5s).
   - **`carrier.next()` resolves:**
     - `None` (Unix EOF or WebSocket `Close`) -> return `Ok(Greeting::Ended)` immediately (raw `permit` drops, no spurious warn log).
     - `Some(Err(error))` (transport / codec / WebSocket binary error) -> return `Err(error.into())` immediately (raw `permit` drops).
     - `Some(Ok(line))` -> decode via one shared `decode_session_frame(&line)` helper (shared with `session()`):
       - `DecodedFrame::Fatal(err)` (`line.len() > MAX_MESSAGE`, unparseable non-`refused_operation` JSON, or duplicate `Hello`/`Status`/`Attach`) -> `send(carrier, &ServerMessage::error(None, err)).await?; return Ok(Greeting::Ended);` (immediate protocol termination, raw `permit` drops).
       - `DecodedFrame::Message(_)` or `DecodedFrame::RefusedOperation { .. }`: enforce pre-welcome buffer cap (`early.len() < QUEUE && early_bytes + line.len() <= MAX_MESSAGE`; if exceeded, send `Error(None, Invalid, "too many messages before welcome")` and return `Ok(Greeting::Ended)`). Otherwise push into `early: VecDeque<DecodedFrame>` and continue polling (so subsequent EOF or deadline still fires promptly).
6. Send `ServerMessage::Welcome` via `send(carrier, ...).await?;` (bounded by `SEND` = 5s). If `send` fails, raw `permit` drops and `clients.listed` is untouched.
7. Only after `send(Welcome)` succeeds: create `(outbox, queue) = Outbox::new()`, insert `Listed::new(clients, client_id, hello.client, permit, outbox, Arc::new(Semaphore::new(MAX_OPEN)))`, log `tracing::debug!(%instance, client = %listed.id, revision, "Server connection welcomed")`, and return `Ok(Greeting::Session(listed, queue, early))`.

In `session()`, drain `early.pop_front()` in FIFO order before reading new frames from `lines.next()`, sharing `decode_session_frame` so `welcome()` and `session()` enforce identical framing and error rules.

### 3. Tracked peer subscription placement (`Start::Subscribe`)

In `rust/loopflow/src/server/service.rs:1335-1371`, `Origin::Machine(_)` currently awaits `tokio::task::spawn_blocking(move || origin.place(query)).await` inline inside `session()`, stalling EOF and cancellation for the whole connection.

Introduce a small `SubscriptionRegistration` wrapper around `Arc<Mutex<SubscriptionSlot>>` where `enum SubscriptionSlot { Placing, Live(Member), Cancelled }`:

- `SubscriptionRegistration::drop` atomically swaps the slot to `Cancelled` and drops any `Member` *outside* the mutex. This preserves the invariant from `subscriptions.rs:82` (`Cancel` synchronously releases `Demand` before ID reuse).
- `Inflight.checkpoints` changes from `Option<Member>` to `Option<SubscriptionRegistration>`.
  - `frame.response && entry.checkpoints.is_none()` at `service.rs:921` remains `false` for both local and placing peer subscriptions, so the subscription's initial null `Response` never evicts the entry from `inflight`.
  - `ClientMessage::Checkpoint` delegates to `registration.checkpoint(checkpoint)`: returns `Some(_)` when `Live(member)`, or `None` when `Placing`/`Cancelled` (answering `NotFound("no live subscription has this ID")`).
- For `Origin::Local(_)`: unchanged synchronous `subscriptions.join(...)` -> `SubscriptionRegistration::live(member)` + `tasks.spawn(delivery.run(...))`.
- For `Origin::Machine(_)`: create `let registration = SubscriptionRegistration::placing()` and an `AttachHandle` clone; spawn a task in `tasks: JoinSet<()>` holding `_slot` (`MAX_OPEN` permit):
  1. Run `origin.place(query)` in `spawn_blocking` (with a `#[cfg(test)]` hook on `Clients` for deterministic blocked-placement tests). On `Err(refusal)`, deliver `ServerMessage::error(Some(delivery_id), refusal)` via `output` (which marks `complete = true` and removes `delivery_id` from `inflight`) and return.
  2. Call `subscriptions.join(&delivery_id, query.clone(), select.clone(), false)`. On `Err(failure)`, deliver `ServerMessage::error(Some(delivery_id), unavailable(failure))` and return.
  3. Call `attach.attach(member)`. If the subscription was cancelled or the connection dropped while placing, `attach` returns `false` and drops `member` outside the lock immediately; return without starting delivery.
  4. Compute `scope` and run `delivery.run(delivery_id, output, scope, resume).await`.
- Insert `Inflight { task, checkpoints: Some(registration) }` into `inflight` immediately and return to `session()`'s `select!` loop.

## Decisions made for review

1. **Pre-welcome early-frame cap: `QUEUE` (64) frames and `MAX_MESSAGE` (1 MiB) total buffered bytes, returning `Error(None, Invalid)` if exceeded.**
   - *Passed over:* buffering unboundedly (memory DoS risk while lookup stalls) or rejecting *all* pipelined frames before `Welcome` (proposal 2 explicitly calls for carrying valid early decoded frames into `session` while terminating invalid pre-welcome exchanges).
2. **Lookup coordinator lives on `Clients` (per-server instance) rather than a process-global static.**
   - *Passed over:* a `LazyLock` static in `service.rs`. Keeping it on `Clients` shares the single in-flight lookup across all three carriers in production (`local`, `remote`, `loopback`) while keeping every unit test completely isolated and allowing closure injection without `env_lock` serialization.
3. **Local `Origin::Local` subscriptions remain synchronous in `Start::Subscribe`; only `Origin::Machine` placement moves into `tasks.spawn`.**
   - *Passed over:* moving local `subscriptions.join` into `tasks.spawn` as well. Local `subscriptions.join` performs no blocking store/Work I/O and staying synchronous avoids any unnecessary race if a local client pipelines `Checkpoint` right after `Subscribe`.
4. **Timeout `Unavailable` error carries no custom `data` object (just `Error::new(ErrorCode::Unavailable, "Server could not read Machine identity in time; retry shortly")`).**
   - *Passed over:* adding a new structured `data` key. Existing clients (`client.rs`, `ServerLink.swift`, `server_connection.js`, `runtime.js`) already surface `code` + `message` directly without schema or client changes; richer degraded-state telemetry belongs to the separate operator-reporting follow-up.

## Absent and error states

| Condition | Server behavior | Client / observer sees |
| --- | --- | --- |
| Machine registry absent or uninitialized (`Read::MachineSelf` returns `Err`) | Completes quickly; logs warn, sends `Welcome { machine: None, .. }`, inserts `Listed`. | CLI/Desktop connect normally; Mobile rejects null `machine` as uninitialized (unchanged). |
| `Read::MachineSelf` stalls past 2s (`WELCOME_IDENTITY`) | Sends `Error { id: None, code: Unavailable }` (bounded by 5s `SEND`), drops raw permit, closes connection. Never sends `Welcome { machine: None }` and never adds to `clients.listed`. | Typed `unavailable` error; Desktop backs off and retries; Mobile never mistakes timeout for anonymous Machine; `lf server status` shows 0 wedged clients. |
| Client disconnects (EOF / WS `Close`) during blocked `welcome()` | Drops raw permit immediately, returns `Ok(Greeting::Ended)`. Blocking lookup stays registered until it finishes. | Permit returns immediately; no warn log noise; no row in `clients.listed`. |
| Transport error or WS `Binary` frame during blocked `welcome()` | Drops raw permit immediately, returns `Err(...)`. | Connection closes cleanly; permit returned. |
| Invalid early frame (`> MAX_MESSAGE`, bad JSON, duplicate `Hello`/`Status`/`Attach`, or > buffer cap) during blocked `welcome()` | Sends `Error { id: None, code: Invalid }`, drops raw permit, returns `Ok(Greeting::Ended)`. | Immediate protocol refusal; permit returned. |
| `send(Welcome)` fails or exceeds `SEND` (5s) | Raw permit drops; `Listed` is never created and welcome is never logged. | No ghost row in `clients.listed`; permit returned. |
| `Read::MachineSelf` blocking task panics | `ClearInflight` resets `inflight` to `None`; waiters receive `Err` -> connection closes and drops permit. | Connection ends cleanly; next `hello` starts a fresh lookup. |
| Peer `Subscribe` placement fails (`NotFound` / `Unavailable`) | Task delivers `Error { id: Some(id), .. }` via `Outbox`; `session()` delivers and removes `id` from `inflight`. | Same typed per-request error as before; session stays open. |
| Peer disconnects or sends `Cancel` while `Subscribe` placement is blocked | `session()` exits (or removes `id` and aborts task), dropping `SubscriptionRegistration` (`Cancelled`) and `_slot`. If placement later succeeds, `attach()` drops `Member` immediately. | Permit and `MAX_OPEN` slot return immediately; zero leaked subscription demands. |
| `Checkpoint` arrives for a peer subscription still in `Placing` | Answers `Error { id: Some(id), code: NotFound, message: "no live subscription has this ID" }`. | Truthful refusal before subscription is live. |

## Operational boundary

- **Greeting lookup bound:** `WELCOME_IDENTITY = 2s` from accepting `Hello` (matches `HOOK_DEADLINE = 2s`, well under `HANDSHAKE = 10s` for CLI/Desktop/Mobile/SSH peers).
- **Greeting send bound:** existing `SEND = 5s` applies to both `Welcome` and timeout `Unavailable` / `Invalid` replies.
- **Blocking thread bound during stall:** at most **1** `spawn_blocking` thread occupied by `Read::MachineSelf` across all carriers regardless of arrival rate or disconnect churn (previously unbounded up to 64+ wedged blocking threads).
- **Connection pool recovery:** disconnecting > 64 clients during a stall returns permits promptly on EOF; silent clients return permits within `WELCOME_IDENTITY` (+ `SEND` if peer stops reading); pool returns to 64/64 available once clients leave or time out.
- **Pre-welcome memory bound:** at most 64 buffered early frames and 1 MiB buffered bytes per pending connection.

## Security and privacy

- **Untrusted / unwelcomed input:** polling `carrier.next()` before `Welcome` accepts client input on local Unix, Tailscale WebSocket (`remote.rs`), and loopback review WebSocket (`loopback.rs`). Bounding buffered early frames (count + byte budget) and enforcing `MAX_MESSAGE` and fatal JSON/greeting validation immediately prevents pre-welcome memory exhaustion or framing bypass.
- **Admission boundaries unchanged:** Unix same-UID `peer_cred`, Tailscale `WhoIs` / `Origin` / query-string checks (`remote.rs`), loopback `Host` / `Origin` / constant-time token checks (`loopback.rs`), and `local_authority: None` on non-local carriers are untouched.
- **Credentials & outbound data:** untouched. `lf security-review` is not required for this Task.

## Exclusions

- **macOS FSEvents 3-way deadlock** (`observe.rs`, proposal 1 in `scratch/incident-server-connections.md`) — owned by `LOO-1136`.
- **Work readiness probe, `lf install server` replacement on sustained stall, and `require_server` / incident status reporting** (proposals 3 and 4 in `scratch/incident-server-connections.md`) — separate follow-up Task.
- **Store reuse** (`LOO-843`) — independent of connection lifetime.
- **Raising `MAX_CONNECTIONS` or adding idle-age eviction** — delays saturation or evicts healthy quiet Desktop subscriptions; rejected in the Task brief.
- **Wire protocol / schema / Swift client changes** — not needed; existing `Error { id: None, code: Unavailable }` already works across all clients.

## What goes

- Removes unshared per-connection `tokio::task::spawn_blocking(|| Read::MachineSelf.read())` in `welcome()` (`rust/loopflow/src/server/service.rs:744-747`).
- Removes premature `Listed::new(...)` insertion and `"Server connection welcomed"` debug log prior to `send(Welcome)` (`rust/loopflow/src/server/service.rs:733-741`).
- Removes inline blocking `origin.place(query)` await from `session()`'s `Start::Subscribe` arm (`rust/loopflow/src/server/service.rs:1338-1351`).
- Replaces duplicated incoming-line decode logic with one `decode_session_frame` helper shared by `welcome()` and `session()`.

**Must survive:** `MAX_CONNECTIONS = 64`, zero-permit `Status` probe, `Attach { ticket }` admission bypass on Unix and `/v1/ticket`, `Welcome { machine: None }` on completed registry errors, `Welcome { machine: Some(...) }` for mobile identity verification, synchronous `Member` drop on `Cancel` before ID reuse, and `watch_custom_home` permit-based idle detection.

## Passes

### Pass 1: Single-flight bounded `welcome()` across Unix and WebSocket carriers

This pass proves the core concurrency and lifetime mechanism (and would immediately surface any cancel-safety or WebSocket framing issues).

- Implement `IdentityLookup` on `Clients` (single-flight `watch`, `ClearInflight` unwind guard, `WELCOME_IDENTITY = 2s`, `#[cfg(test)]` constructor for deterministic blocked/mutable lookups).
- Implement `decode_session_frame` and refactor `welcome()` to hold raw `OwnedSemaphorePermit`, race `lookup` vs `deadline` vs `carrier.next()`, carry bounded valid early frames into `Greeting::Session`, terminate fatal pre-welcome frames immediately, send bounded `Unavailable` on timeout, and insert `Listed` + log welcome only after `send(Welcome)` succeeds.
- Thread carried early frames into `session()` from `service::connection`, `remote::connection`, and `loopback::run_websocket`.
- Add unit tests in `service.rs` (Unix) and `remote.rs` / `loopback.rs` (WebSocket):
  - Blocked lookup on Unix and WebSocket: disconnect > 64 clients -> prompt permit return on EOF, 0 rows in `status(&clients)`, exactly 1 blocking lookup call.
  - Blocked lookup on Unix and WebSocket: silent client -> `Error { id: None, code: Unavailable }` within deadline and permit returned.
  - Release blocked lookup -> subsequent client receives `Welcome` and runs `server.diagnostics`; a second `hello` after completion runs a fresh lookup (no stale cache); completed registry error still welcomes with `machine: None`; `Welcome` carrying real Machine identity preserves the mobile contract.
  - Early frames during blocked lookup: valid pipelined `Request` executes after `Welcome`; invalid pre-welcome frame (`> MAX_MESSAGE`, bad JSON, duplicate `Hello`) closes immediately with `Error(None, Invalid)` and returns the permit; valid early frame followed by EOF drops the permit immediately.
  - Failed `Welcome` send leaves no `Listed` row and returns the permit.
  - Ticketed `Attach` still bypasses `slots` while lookup is blocked or all 64 slots are held.

### Pass 2: Tracked peer subscription placement & protocol docs

- Introduce `SubscriptionRegistration` (`Placing | Live(Member) | Cancelled`) with synchronous `Member` drop in `Drop`, updating `Inflight.checkpoints` and `ClientMessage::Checkpoint`.
- Move `Origin::Machine` placement + `subscriptions.join` into `tasks.spawn` in `Start::Subscribe`, keeping `Origin::Local` synchronous and preserving `Response` non-completion for subscriptions.
- Add unit tests in `service.rs`:
  - Blocked peer placement + client EOF -> session exits immediately, `Listed` and `slots` permit return while placement is still blocked, releasing placement later leaks no subscription demand.
  - Blocked peer placement + concurrent request + `Cancel { id }` -> concurrent request answers while placement is blocked, `Cancel` frees the ID and leaks no subscription demand, and unblocked peer placement delivers `Response` + `Reading` + `Checkpoint` normally.
- Update `rust/loopflow/src/server/README.md` with the 2s `hello` identity bound, `unavailable` refusal on stall, and welcomed-only `clients` semantics.

## Done when

Derived from the Infrastructure Wave objective (bounded, truthful, actionable failures; recovery without losing work or wedging the server) and LOO-1137:

1. Disconnecting more than 64 clients on Unix or WebSocket while `Read::MachineSelf` is blocked returns every slot promptly on EOF, lists zero unwelcomed clients in `lf server status`, and spawns only one blocking lookup.
2. Silent clients on Unix or WebSocket during a blocked lookup receive `Error { id: None, code: Unavailable }` after the 2s bound, close, and return their slots; releasing the lookup immediately allows fresh `Welcome` (reading current identity, preserving nullable registry errors and mobile identity) and `server.diagnostics`.
3. Valid early frames arriving during `welcome()` are delivered in order to `session()`, invalid pre-welcome frames terminate immediately per protocol, and failed `Welcome` sends leave no row or held permit.
4. Ticketed `Attach` bridges continue to bypass control admission under full or stalled greeting conditions.
5. Disconnecting or cancelling a peer client during blocked `Origin::Machine` subscription placement immediately returns its slot / ID without blocking the session receive loop or leaking subscription demand.
6. All focused `server::service`, `server::remote`, and `server::loopback` tests pass, `cargo fmt` is clean, and `rust/loopflow/src/server/README.md` matches the behavior.
