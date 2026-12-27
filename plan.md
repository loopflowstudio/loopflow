# One persistent watch for every Swift live read

Task 568be6. One coherent PR, built in four end-to-end passes.

## Outcome & demo

Every Swift live subscription—Desktop and Mobile—runs on one persistent watch
policy (`ServerWatch`, 100 ms → 4 s backoff, 15 s baseline deadline, `mark(0)`
on reconnect) and constructs outage frames in one typed place
(`SubscriptionFrame.init(_: ServerSubscriptionUpdate)`). Hand-encoded outage
JSON, `LineSubscription`, `ServerWatchRetry`, and `onReconnect` are gone.
Adding a required key to `SubscriptionFrame` fails to compile in
`init(unavailable:)` and nowhere else.

**User-visible change:**
- **Desktop:** no visible layout or flow change. Settings and Memory now report
  the two-build mismatch sentence (`ServerLink.unreadable`) instead of a raw
  `DecodingError` when a reading cannot be decoded, and decode off `@MainActor`.
- **Mobile Chat and Files:** a dropped control link no longer terminates the
  watch with a manual Retry error. Transcript shows `"Reconnecting for a live
  transcript."` (suppressed under the deck's single `MobileConnectionLine` while
  disconnected), keeps last-good rows, and recovers automatically; a stalled
  connection with no baseline recycles after 15 s instead of failing after 60 s.
  A failed first connect behaves identically. Server refusals (`not_found`,
  wrong Machine, closed client) still end the watch; server-sent
  `frame.unavailable` still shows its verbatim reason with Retry; `suspend()`
  still cancels every watch so a backgrounded phone does not retry.

**Headless acceptance check (demo):**
Run the focused Swift and iOS suites covering the transport and Mobile
transcript reconnect path:
```bash
swift test --package-path swift --filter 'ServerClientTests|RegistryQueryTests|SessionTranscriptStoreTests|SessionContinuityControllerTests|SessionTranscriptStreamTests'
```
plus the grep proving zero production remnants:
```bash
grep -rnE 'LineSubscription|ServerWatchRetry|afterBaseline|onReconnect|"unavailable":' swift --include='*.swift'
```
(returns only wire fixtures in tests). On a real Machine + phone, stopping and
restarting `lf server` while a Mobile Chat is open keeps the transcript rows and
recovers live without tapping Retry; Desktop transcript, Settings, and Memory
keep working across the same restart.

## Noun inventory

Earlier PR #2269 (`6687ac88e`) moved Desktop onto `.persistent()` and patched
`ServerLink.lines` with a hand-encoded JSON outage frame plus an
`if case .afterBaseline` gate on `onReconnect`, leaving two policies and two
outage encodings for one concept: "a live read that reports outages in order and
self-recovers across lost links." Judging every noun from scratch against that
single workflow:

| Noun | Disposition | Reason / replacement |
|---|---|---|
| `ServerWatch<Output>` | **survives** | Canonical handle for a live subscription (`updates`, `checkpoint`, `cancel`). Gains `frames(_:)` when `Output == ServerSubscriptionUpdate`. |
| `ServerSubscriptionUpdate` | **survives** | Canonical raw stream element: `.reading(RawJSON, ifUnreadable: String)` and `.unavailable(String)`. The sentence rides each reading because it belongs to the link that sent it, and a queued reading can outlive that link. Also the only place a client outage stays distinct from a server-sent `frame.unavailable`, which Mobile Chat words differently. Needed because Mobile Task list persists raw wire bytes and Mobile Chat coalesces off-actor, and `RegistryQuery`'s closure seam cannot be generic. |
| `SubscriptionFrame<Body>` | **survives** | Wire DTO shared with Rust (`answers`, `unavailable`, `body`, `read_at`). `answers` becomes `UInt64?`, matching Rust's `Option<u64>` (`read_stream.rs`) and `ServerWatch.checkpoint`; no wire change. Gains `init(_ update: ServerSubscriptionUpdate) throws`, the sole place an update becomes a typed frame. |
| `ServerLink.subscribe` | **survives** | Canonical persistent subscription entry point (`baselineDeadline: Duration = .seconds(15)` replaces `retry:`). Adds raw overload without `map:` for `{ $0 }` callers. The generic `map:` form survives for `watchReadings` alone: decoding on the link reader paces receipt to decode speed, which pull decoding does not (see Deferred findings 1). |
| `ServerLink.watchReadings` | **survives** | Typed transport-side decode wrapper (`subscribe(...) { try SubscriptionFrame($0) }`), used by `LiveWorkTransport`, `ScopedSettingsModel`, and Mobile `observe*`. |
| `ServerClient.subscribe` | **collapsed** | Reshaped from `-> LineSubscription` to `-> ServerWatch<ServerSubscriptionUpdate>` so `ServerLinks` stays private inside `ServerClient`; used by `RegistryQueryLocal`, `BuiltLf`, and raw-watch tests. |
| `ServerLink.lines` | **deleted** | Hand-encoded outage JSON + `unreadable`/`reconnected` mutexes; replaced by `ServerLink.subscribe` + `frames(_:)`. |
| `LineSubscription` | **deleted** | Redundant wrapper over `ServerWatch<Data>` with `async` `cancel` (already wrapping sync `watch.cancel`), `unreadable`, and `onReconnect`. Rename `LineSubscription.swift` → `SubscriptionFrame.swift`. |
| `ServerWatchRetry` (`.afterBaseline`, `.persistent`) | **deleted** | Only one retry policy exists now; `baselineDeadline` passes directly to `ServerLink.subscribe` / `watchReadings`. |
| `LineSubscription.onReconnect` | **deleted** | Persistent watches already deliver `.unavailable` in order and send `mark(0)` on reconnect. |
| `ServerSubscription.failed(..., disconnected:)` | **deleted** | `disconnected` parameter was only checked by `.afterBaseline`. |
| `SessionLiveTailController` reconnect state (`reconnect(id:checkpoint:)`, `checkpointSequence`, `pendingCheckpoint`) | **deleted** | Outage frame clears live tail; post-reconnect baseline restores it. Outer reopen loop narrows to `ServerError.code == .unavailable`. |
| `SessionTranscriptStream` reconnect state (`connecting(_:)`, `requiredCheckpoint`, `deadline`, `TailUpdate.confirmed`, continuity stop/start on reconnect) | **deleted** | `ServerSubscription` guarantees FIFO `[old readings] → .unavailable → [post-reconnect baseline]` and sends `mark(0)` on reconnect; `SessionContinuityController` is now persistent via `RegistryQuery.served`. |
| `RemoteMobileClient.observe(_:connecting:)` `connecting:` parameter | **deleted** | Only caller was `SessionTranscriptStream.connecting(_:)`. `observe(_:)` returns raw persistent `ServerWatch<ServerSubscriptionUpdate>` and backs `observeTasks()` too. |
| `DecodingError.place` | **survives** | Used by `ReadOutput.decode` for one-shot read diagnostics. |

Migration-only pieces: none (no SQLite schema or wire protocol change).

## Source of truth & affected surfaces

- **Canonical live-read engine:** `ServerSubscription` in
  `swift/Loopflow/Services/ServerLink.swift`.
  - Yields `.reading(frame, ifUnreadable: link.unreadable)` on each server reading
    and `.unavailable(reason)` (deduplicated per outage) on retryable failure
    (`ServerLink.lostLink(error)`, `ServerWatchUnavailable`, or
    `CancellationError` from a shared opening).
  - Arms `baselineDeadline` (default 15 s) on every connect attempt; expiry
    recycles the stalled link and reconnects.
  - On every reconnect (`attempt > 1`), sends `pending ?? 0` via `mark` so an
    unchanged subscription confirms freshness after `.unavailable`.
  - Terminates the stream on non-retryable errors: server refusals
    (`ServerError`, including `not_found`, `invalid`, `unavailable`,
    `incompatible`), intentional `link.close()` (`ServerLink.closed`), buffer
    overflow (`"Server subscription fell behind…"`), or build-mismatch decode
    failure (`RegistryQueryError(unreadable)`).
- **Canonical frame constructor:** `SubscriptionFrame.init(_ update: ServerSubscriptionUpdate) throws`
  in `swift/Loopflow/Services/SubscriptionFrame.swift`:
  - `.reading(raw, ifUnreadable)` decodes `Self.self`; catches `DecodingError` and
    throws `RegistryQueryError(unreadable)` (matching existing
    `ServerClientTests.persistentWatchFinishesOnTerminalFailure(reason: "bad DTO")`).
  - `.unavailable(reason)` calls `self.init(unavailable: reason)`.
- **Pull-decoding adapter (`ServerWatch.frames`):**
  - Probed under `swift -swift-version 6`: capturing `var iterator` directly in
    `AsyncThrowingStream(unfolding:)` fails Swift 6 strict concurrency, an
    `actor` calling mutating `async` `iterator.next()` fails isolation checks,
    and `AsyncThrowingStream(unfolding:)` has no `onCancel:` parameter.
  - Verified zero-warning Swift 6.2 implementation: a `private final class
    RawUpdateIterator: @unchecked Sendable` (safe because `AsyncThrowingStream`
    contract is single-consumer sequential `next()`) with
    `@concurrent func next<Value: Decodable & Sendable>(_ type: Value.Type) async throws -> SubscriptionFrame<Value>?`,
    wrapped in `AsyncThrowingStream(unfolding:)`. Consumer task cancellation
    propagates into `iterator.next()` and triggers the raw stream's
    `onTermination(.cancelled)`; any thrown error calls `cancel()` on the raw
    watch before rethrowing so the server subscription closes immediately.

**Every affected surface:**
- `RegistryQuery` (`swift/Loopflow/Services/RegistryQuery.swift`):
  - `subscribeRead: (@Sendable (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>)?`
  - One private `watch<Value: Decodable & Sendable>(_ read: ServedRead) throws -> ServerWatch<SubscriptionFrame<Value>>`
    calling `observeRead(read).frames(Value.self)`.
  - Typed public watchers: `subscribeSessionTranscript`,
    `subscribeSessionContinuity`, `subscribeSessionLiveTail`, `subscribeSteer`,
    `watchMemory`.
  - Real seams: `RegistryQuery.served` (`ServerLink.subscribe(read, connect: link)`),
    `RegistryQueryLocal` (`ServerClient.subscribe(read)`), `BuiltLf`
    (`ServerClient.subscribe($0, location: location)`).
- **Desktop `SessionTranscriptStore`** (`swift/LoopflowMac/SessionTranscriptStore.swift`):
  iterates typed `ServerWatch<SubscriptionFrame<SessionTranscriptPage>>`; drops
  `decodeFrame` and `stream.unreadable()`; computes `page.liveTailAnchor` where
  the frame is applied (one bounded turn SHA-256, already called on `@MainActor`
  on the one-shot fallback and `cursor_expired` paths); sync `stream.cancel()`.
- **Shared `SessionContinuityController` & `SteerDeliverySubscriptions`**:
  iterate typed `ServerWatch<SubscriptionFrame<...>>`; sync `stream.cancel()`.
  On Mobile, both automatically become persistent via `RegistryQuery.served`;
  older servers refusing `session.continuity` with `ServerError(.invalid)` still
  terminate immediately without retry.
- **Shared `SessionLiveTailController`**:
  iterates typed `ServerWatch<SubscriptionFrame<SessionLiveTail>>`; drops
  `onReconnect`, `reconnect(id:checkpoint:)`, `checkpointSequence`,
  `pendingCheckpoint`; narrows catch retry predicate to
  `(error as? ServerError)?.code == .unavailable`; sync `stream.cancel()`.
- **Desktop `WorkMemoryView`**:
  uses typed `watchMemory` watch; `checkpoint` becomes `UInt64`; drops manual
  `JSONDecoder`; sync `opened?.cancel()`.
- **Desktop `ScopedSettingsModel`**:
  moves from `ServerClient.subscribe` to
  `ServerClient.watchReadings(scope, as: ConfigurationScope.self, location: location)`;
  `checkpoint` and `confirmations` keys become `UInt64`, compared to `frame.answers`
  directly; drops manual `JSONDecoder`; outer reopen loop stays
  for `configCatalog` failures and server refusals; sync `opened?.cancel()`.
- **Mobile `RemoteMobileClient`**:
  `observe(_ read: ServedRead) -> ServerWatch<ServerSubscriptionUpdate>` (drops
  `connecting:`); `observeTasks()` calls `observe(read)`; `observeSessions`,
  `observeMachines`, `observeWorkTree` drop `retry: .persistent()`.
- **Mobile `RemoteTaskObservation`**:
  drops `frame.answers.map(UInt64.init)` (traps on a negative value);
  decodes live updates via `SubscriptionFrame(update)` (while `restore(_:)`
  still decodes cached wire bytes from disk with `RawJSON(wire).decode`).
- **Mobile `SessionTranscriptStream`**:
  consumes `client.observe(.sessionTranscript(...))` directly in `Task.detached`
  feeding `bufferingNewest(1)` of `TailUpdate`. Deletes `connecting(_:)`,
  `requiredCheckpoint`, `deadline`, `TailUpdate.confirmed`, and the
  `continuity.stop()/start()` reconnect hack. `TailUpdate.init(_ update:)`
  turns client `.unavailable(_)` into `"Reconnecting for a live transcript."`
  (preserving last-good rows) and decodes `.reading` via
  `try SubscriptionFrame<SessionTranscriptPage>(update)` so server-sent
  `frame.unavailable` keeps its verbatim sentence (preserving Retry on server
  outages like `"Machine offline"` / `"Store unavailable"`) and build mismatch
  reports `link.unreadable`.
- **Mobile `TaskFilesTree`**:
  `watchFiles` consumes
  `client.observe(.workspaceFilesWatch(workspace, machine: machine)).frames(TaskFilesRevision.self)`,
  moving decode off `@MainActor` and surfacing client outages via the existing
  `frame.unavailable` branch (matching `follow()`'s `observeMachines`).

## Boundaries & security

- **Latency & responsiveness:** Decoding never runs on `@MainActor`.
  `ServerWatch.frames` decodes off-actor via `@concurrent` pull with zero extra
  buffer layer (preserving `ServerSubscription`'s 8-frame `"fell behind"` cutoff
  and backpressure). Mobile transcript retains `Task.detached` +
  `bufferingNewest(1)` coalescing.
- **Recovery & battery bounds:** Persistent backoff is 100 ms → 4 s; silent
  connections recycle at 15 s (`baselineDeadline`). Backgrounding / switching
  away calls `SessionTranscriptStream.suspend()`, which cancels all watches so a
  backgrounded phone never retries.
- **Security & privacy:** Zero wire protocol changes, zero Rust changes, zero
  changes to Tailscale auth, credentials, socket peer UID checks, or outbound
  data. `lf security-review` is not needed.

## What goes

Deleted in this change:
- `ServerLink.lines` (hand-encoded outage JSON, `unreadable`/`reconnected` mutexes).
- `LineSubscription` struct; `swift/Loopflow/Services/LineSubscription.swift`
  renamed to `swift/Loopflow/Services/SubscriptionFrame.swift`.
- `ServerWatchRetry` enum, `.afterBaseline` branches in `ServerSubscription`,
  and `disconnected` parameter in `ServerSubscription.failed`.
- `SessionLiveTailController.reconnect(id:checkpoint:)`, `checkpointSequence`,
  `pendingCheckpoint`.
- `SessionTranscriptStream.connecting(_:)`, `requiredCheckpoint`, `deadline`,
  `TailUpdate.confirmed`.
- `RemoteMobileClient.observe(_:connecting:)`'s `connecting:` parameter.
- `SessionTranscriptStore.decodeFrame(_:)`.
- Obsolete test fakes using `LineSubscription(...)` across `RegistryQueryTests`,
  `SessionTranscriptStoreTests` (~17 sites), `SessionContinuityControllerTests`,
  `WorkCompanionTests`, `OffscreenSnapshotHarnessTests`, and
  `DesktopLatencyMeasurement` (replaced by `ServerWatch<ServerSubscriptionUpdate>`
  with a small test helper wrapping fixture bytes into `.reading(..., ifUnreadable:)`),
  plus `ServerClientTests` assertions that re-decoded hand-encoded outage JSON
  (moved to `watchReadings` or raw `ServerClient.subscribe` asserting
  `.unavailable(reason)` / `frame.unavailable`).
- `PendingChangesTests` `.reading(...)` site updated for `ifUnreadable:`.

**Explicit exclusions (not in this change):**
- Moving `watchReadings`' decode off the link actor onto `frames`: would unify
  decode placement, but pull-decoding raises exposure to the 8-frame `"fell
  behind"` cutoff on `work.ls`; measure with `DesktopLatencyMeasurement` first.
- Changing `RemoteTaskObservation` to surface client `.unavailable` as a reading
  instead of waiting for both parts to return.

## Deferred findings

From the plan-stage concept review. None blocks building; `ship-review` decides each.

1. **Two ways to turn a raw watch into a typed one.** `watchReadings` decodes on
   the link reader inside `subscribe(map:)`; `frames` decodes on the consumer's
   pull. Once measured with `DesktopLatencyMeasurement` on a burst of `work.ls`
   readings, one should absorb the other: `watchReadings` as
   `subscribe(...).frames(...)` makes `ServerSubscription` non-generic and
   deletes `map:`. Separate outcome, about a day with the measurement.
2. **Recovery still has several owners above the engine.** The engine retries
   lost links only. A server refusal coded `unavailable` (`service.rs`
   `unavailable()`: "depends on something unavailable") ends the watch, and each
   consumer answers differently: `SessionLiveTailController` reopens 250 ms → 8 s,
   `ScopedSettingsModel` reopens 1 s → 30 s on any error, Desktop and Mobile
   transcript and `WorkMemoryView` wait for Retry. If the engine retried that
   code, the two outer loops could go. Separate outcome; needs the list of reads
   that refuse `unavailable` permanently first.
3. **Three verbs for one act.** `subscribe*` (`RegistryQuery`, `ServerClient`,
   `ServerLink`), `watch*` (`watchMemory`, `watchReadings`), `observe*`
   (`RemoteMobileClient`). Note only; a rename pass is cheap after this lands
   because every call site already changes type here.
4. **Mobile Retry on a server-sent outage restarts a watch that would recover
   by itself** once the server pushes the next reading. Kept (questions.md 5);
   note only.

## Passes

1. **Core frame & persistent watch + Mobile transcript (riskiest first).**
   - Add `ifUnreadable: String` to `ServerSubscriptionUpdate.reading`, change `SubscriptionFrame.answers` to `UInt64?`, add
     `SubscriptionFrame.init(_ update:)`, add `ServerWatch.frames(_:)`, drop
     `ServerWatchRetry` (all `ServerLink.subscribe`/`watchReadings` persistent
     with `baselineDeadline:`), add raw `ServerLink.subscribe(_:buffer:baselineDeadline:connect:)`,
     and update `RemoteMobileClient.observe` + `RemoteTaskObservation` +
     `SessionTranscriptStream` + `TaskFilesTree`.
   - Proves the only real behaviour change (Mobile collapsing onto persistent
     watches) against `SessionTranscriptStreamTests`, `PendingChangesTests`,
     `MobileRemoteTaskWorkspaceTests`, and `LoopflowiOSTests/SessionChatTests`
     (including new test: Mobile transcript fed reading → `.unavailable` →
     reading transitions live → `"Reconnecting…"` keeping rows → live without
     calling Retry).
2. **`RegistryQuery` seam, shared controllers, and Desktop consumers.**
   - Change `RegistryQuery.subscribeRead` to `ServerWatch<ServerSubscriptionUpdate>`
     with typed `watch<Value>` helper; update `RegistryQuery.served`,
     `ServerClient.subscribe` (reshaped to raw `ServerWatch`),
     `RegistryQueryLocal`, `BuiltLf`.
   - Migrate `SessionTranscriptStore`, `SessionContinuityController`,
     `SessionLiveTailController` (deleting reconnect/checkpoint bookkeeping),
     `SteerDeliverySubscriptions`, `WorkMemoryView`, and `ScopedSettingsModel`
     (onto `ServerClient.watchReadings`).
   - Update test fakes (`RegistryQueryTests`, `SessionTranscriptStoreTests`,
     `SessionContinuityControllerTests`, `WorkCompanionTests`,
     `OffscreenSnapshotHarnessTests`, `DesktopLatencyMeasurement`,
     `ServerClientTests`).
3. **Delete dead APIs & add targeted proofs.**
   - Delete `ServerLink.lines`, `LineSubscription` (rename file to
     `SubscriptionFrame.swift`), `ServerWatchRetry`, and any leftover helpers.
   - Add focused tests: (a) raw watch `.unavailable` → `.reading` yields
     `frame.unavailable` then body via `frames`; (b) undecodable reading ends
     `frames` with the carried `unreadable` sentence and cancels the raw watch;
     (c) `SessionLiveTailController` clears on an outage frame and returns on
     the next reading.
   - Verify grep for `LineSubscription|ServerWatchRetry|afterBaseline|onReconnect|"unavailable":`
     returns only test wire fixtures.
4. **Full suite & visual verification.**
   - Run all suites listed by `uv run python scripts/test.py --list` (`swift`,
     `ios`, `loopflow`, `architecture`), verify compile-time safety of
     `SubscriptionFrame`, and capture/inspect screenshots per Visual Intent
     below.

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. Existing
  `WindowHeader`, `PaneHeader`, `MobileConnectionLine`, and transcript banners
  are untouched.
- **Hierarchy.** Unchanged. On Mobile, while disconnected (`link != .connected`),
  the deck-level `MobileConnectionLine` remains the single connection status
  line and the transcript's retained rows stay dominant; on server-reported
  unavailability (`link == .connected`), the existing transcript stale banner
  carries the verbatim sentence with Retry.
- **Surfaces and themes.** Zero new primitives or custom styling; reuses
  existing `SessionChatView` banners, `MobileConnectionLine`, and
  `InlineCallout` (`WorkMemoryView`).
- **Visual verification.** Run
  `uv run python scripts/loopflow-dev.py screenshots` to confirm shared chat
  and Desktop captures are unchanged, plus Simulator capture of the Mobile
  transcript in its reconnecting state across `Loopflow Dark`,
  `Loopflow Light`, and `Terracotta`, inspecting every affected PNG directly
  before publishing.

## User-facing docs & open design question

Edited in place before implementation:
- `docs/server.md` (`Keep working through a connection loss`)
- `docs/surfaces.md` (`Loopflow Mobile` → `Read while disconnected`)

**Open design question surfaced while writing docs:**
- **15 s `baselineDeadline` vs. documented 30 s `Waking Machine…` / held message.**
  `docs/surfaces.md` (Desktop "Opening a Session on another Machine" and Mobile
  "Work on another Machine") documents that **Waking Machine…** holds one
  queued message for 30 seconds before showing **Machine is still waking** with
  **Try again** while keeping the message held. Moving Mobile's
  `SessionTranscriptStream` from its 60-second `readDeadline` onto
  `ServerWatch`'s 15-second `baselineDeadline` (matching Desktop's
  `SessionTranscriptStore`) means a remote Machine taking >15 s to deliver its
  first transcript reading trips `baselineDeadline`, delivers
  `.unavailable(ServerLink.unanswered)`, recycles the shared `ServerLink`, and
  triggers `model.stopWaitingForMachine()`—dismissing the held message and
  leaving **Waking Machine…** at 15 s before the 30-second **Machine is still
  waking** state can ever appear. Decide during implementation whether
  `session.transcript` should pass a longer `baselineDeadline` (e.g. >30 s),
  whether client-side `.unavailable` during first connect should keep
  `awaitingFirstLive` and the held message intact, or whether the 30-second
  waking promise should be shortened.
