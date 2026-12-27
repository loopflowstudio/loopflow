# One persistent watch for every Swift live read

Task 568be6. Indivisible change, one PR, built in the slices at the end.

## Problem

Swift has two watch policies and two frame encodings for one idea.

- `ServerLink.lines` yields `Data` lines. For an outage it hand-encodes
  `{"answers":null,"unavailable":…,"body":null,"read_at":null}` so consumers can decode it
  as a `SubscriptionFrame`. A new required `SubscriptionFrame` key breaks every Desktop
  line consumer's outage handling at runtime, with nothing failing to compile.
- `ServerLink.watchReadings` builds the same outage with `SubscriptionFrame(unavailable:)`.
- `ServerWatchRetry.afterBaseline` (ends on any failure before a reading, resumes once
  after) and `LineSubscription.onReconnect` are reached only from Mobile:
  `RegistryQuery.served` and `RemoteMobileClient.observe`. Desktop always passes
  `.persistent()`, where `onReconnect` is a no-op.

## Observations (code at 6015e97ef)

- Desktop line consumers: `SessionTranscriptStore.follow`, `SessionContinuityController`,
  `SessionLiveTailController`, `SteerDeliverySubscriptions` (all through
  `RegistryQuery.subscribeRead`), `WorkMemoryView` (`watchMemory`), `ScopedSettingsModel`
  (`ServerClient.subscribe` directly). Each decodes `SubscriptionFrame<T>` from bytes itself.
- `LineSubscription.unreadable` exists because line consumers decode after the link is out
  of reach. Only the transcript store calls it; Settings and Memory show a raw
  `DecodingError` description instead of the two-build sentence.
- A persistent watch already orders the outage after queued readings and, on every
  reconnect, sends checkpoint 0 (or the pending one), so a resumed link is never silent.
  That is everything `onReconnect` and the consumers' own "require a fresh
  acknowledgement" bookkeeping were for.
- Mobile already runs `.persistent()` over the same `connection()` for Tasks, Sessions,
  Machines and the Work tree. Its transcript and files watches are the holdouts.
- Mobile's transcript and Task readers decode off the main actor and coalesce to the
  newest frame, and the Task reader saves raw wire bytes. A raw watch stays a real need.
- `SubscriptionFrame.unavailable` is also a wire field: the server reports a peer
  Machine's outage with it. Client outages and server-reported outages share the type on
  purpose; only the hand-encoding is wrong.

## What to build

One policy (today's persistent one), one raw watch, one place a frame is made.

```swift
public enum ServerSubscriptionUpdate: Sendable {
    /// A reading, with the sentence for a build that can't decode it.
    case reading(RawJSON, unreadable: String)
    case unavailable(String)
}

extension SubscriptionFrame {
    /// The only place an update becomes a frame. A DecodingError becomes
    /// RegistryQueryError(unreadable).
    public init(_ update: ServerSubscriptionUpdate) throws
}

extension ServerLink {
    // retry: parameter gone; baselineDeadline replaces .persistent(baselineDeadline:)
    static func subscribe<Output>(_ query:, buffer: = 8, baselineDeadline: = .seconds(15),
                                  connect:, map:) -> ServerWatch<Output>
    static func watchReadings<Value>(_ query:, as:, baselineDeadline: = .seconds(15),
                                     connect:) -> ServerWatch<SubscriptionFrame<Value>>
    // body: subscribe(…) { try SubscriptionFrame($0) }, decode placement unchanged
}

extension ServerWatch where Output == ServerSubscriptionUpdate {
    /// Typed frames decoded as the consumer pulls them, off the caller's actor
    /// (AsyncThrowingStream(unfolding:) over the raw iterator, @concurrent decode).
    /// checkpoint and cancel pass through.
    public func frames<Value: Decodable & Sendable>(_: Value.Type) -> ServerWatch<SubscriptionFrame<Value>>
}
```

`RegistryQuery`'s seam becomes `subscribeRead: (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>`.
Its public watchers return typed watches through one private
`watch<Value>(_ read:) throws -> ServerWatch<SubscriptionFrame<Value>>`:
`subscribeSessionTranscript`, `subscribeSessionContinuity`, `subscribeSessionLiveTail`,
`subscribeSteer`, `watchMemory`. Real seams (`RegistryQuery.served`,
`RegistryQueryLocal`, `BuiltLf`) are `ServerLink.subscribe(read, connect:, map: { $0 })`.

Why the seam is raw: a closure can't be generic, and the guide rules out a factory
protocol. Decoding for these consumers already happens on their side of the seam today,
so `frames` keeps placement and removes the six hand-written `JSONDecoder` calls.
`watchReadings` keeps decoding in the transport for `LiveWorkTransport` and Mobile's
`observe*`; moving that is a separate measured question (below).

### Consumers

- **Desktop transcript store.** Iterate typed frames; `stream.unreadable()` and
  `decodeFrame` go (the stream's error is already the sentence). `liveTailAnchor` is
  computed where the frame is applied.
- **Continuity, steer delivery, Memory.** Iterate typed frames; same branches.
- **Settings.** `ServerClient.watchReadings(scope, as: ConfigurationScope.self, …)`;
  checkpoint counter becomes `UInt64`. Its outer reopen loop stays for server refusals.
- **Live tail controller.** Drop `onReconnect`, `reconnect(id:checkpoint:)`,
  `checkpointSequence`, `pendingCheckpoint`. An outage frame clears the tail; the
  post-reconnect baseline restores it. The reopen loop narrows to
  `ServerError.code == .unavailable`, the one retryable error that can still surface.
- **Mobile `observe(_:)`** returns the raw persistent watch; `observeTasks` uses it; the
  `connecting:` parameter goes.
- **Mobile transcript stream.** Delete `connecting(_:)`, `requiredCheckpoint`, the 60 s
  `deadline`, and the continuity stop/start on reconnect. `TailUpdate.init` takes an
  update: `.unavailable` shows the existing "Reconnecting for a live transcript." and
  keeps last-good rows; a frame whose `unavailable` the server set keeps its current
  branch. Ack-preserving coalescing stays.
- **Mobile files tree.** Decode with `SubscriptionFrame(update)`; its `unavailable`
  branch already exists.

### What changes for a person

- Desktop: nothing visible. Settings and Memory now say the two-build sentence when a
  reading can't be decoded.
- Mobile transcript and files: a dropped link no longer ends the watch with an error
  and a manual Retry. It says "Reconnecting for a live transcript." and recovers by
  itself with 0.1→4 s backoff; a link that connects but sends no reading is recycled
  after 15 s instead of failing after 60 s. A first connect that fails behaves the same
  way rather than ending. Refusals (`notFound`, wrong Machine, closed client) still end
  the watch, since the persistent policy retries only lost links,
  `ServerWatchUnavailable`, and a cancelled shared opening.
- Suspend still cancels every watch, so a backgrounded phone does not retry.

## Delete — do not maintain

- `ServerLink.lines`, including the hand-encoded outage and the `unreadable` /
  `reconnected` mutexes.
- `LineSubscription` (the struct). `SubscriptionFrame` and `DecodingError.place` survive;
  rename the file `SubscriptionFrame.swift`.
- `ServerWatchRetry`, the `.afterBaseline` arms in `ServerSubscription.failed` and
  `start`, and the `guard case .persistent` in `armBaselineTimer`.
- `ServerClient.subscribe` (Desktop); callers use `watchReadings` or the raw seam.
- Tests that pin the deleted shape: `ServerClientTests` cases built on
  `ServerLink.lines` / `ServerClient.subscribe` move to `watchReadings` or the raw
  watch and assert `.unavailable(reason)` or `frame.unavailable`, never re-decoded JSON.
  Test fakes that build `LineSubscription(lines:…)` (about 23 sites, 17 in
  `SessionTranscriptStoreTests`) yield updates; one test helper turns fixture bytes
  into `.reading`.

Must survive: outage ordered after queued readings and before the next baseline
(`disconnectedWatchKeepsItsQueuedBaselineUntilTheConsumerReadsIt`), resume-token
behaviour, checkpoint coalescing, "fell behind" termination.

## Constraints

- No wire change, no Rust change, no new fixture: `SubscriptionFrame`'s shape is untouched.
- No control or layout changes. Compose nothing new.
- Decode never runs on the main actor.

## Verify (headless)

- `grep -rnE 'LineSubscription|ServerWatchRetry|afterBaseline|onReconnect|"unavailable":' swift --include='*.swift'`
  returns only wire fixtures in tests, no production hit.
- Swift suites from `uv run python scripts/test.py --list` covering `ServerClientTests`,
  `RegistryQueryTests`, `SessionTranscriptStoreTests`, `SessionContinuityControllerTests`,
  `LoopflowiOSTests` pass.
- New tests: (1) a raw watch fed `.unavailable` then `.reading` yields
  `frame.unavailable` then a body through `frames`; (2) an undecodable reading ends
  `frames` with the carried sentence; (3) Mobile transcript stream fed
  reading → `.unavailable` → reading shows live, "Reconnecting…" with last-good rows,
  live, without a retry call; (4) live tail clears on an outage frame and returns on
  the next reading.
- Compile-time proof of the Task's point: adding a required key to `SubscriptionFrame`
  fails in `init(unavailable:)` and nowhere else.

## Demo

Open a Session on the phone against a Machine, stop `lf server` on the Machine, start
it again. Before: the transcript ends with an error and needs Retry. After: it says
"Reconnecting for a live transcript.", keeps the rows, and goes live again untouched.
On Desktop, the same stop/start leaves transcript, Settings and Memory behaving as
they do today.

## Slices (riskiest first)

1. Mobile transcript stream on the raw persistent watch, with test (3). This is the
   only real behaviour change; if it is wrong the collapse is wrong.
2. `ServerSubscriptionUpdate` sentence, `SubscriptionFrame.init(_:)`, `frames`,
   `RegistryQuery` seam and typed watchers; shared controllers and Desktop consumers
   move; test fakes follow.
3. Live tail simplification, Mobile files tree, `observe` signature.
4. Delete `lines`, `LineSubscription`, `ServerWatchRetry`, `ServerClient.subscribe`;
   run the grep.

Estimate: about −200 production lines net, about 250 touched in tests.

## Not in this change

- Moving `watchReadings`' decode off the link actor onto `frames`. It would leave one
  decode path, but pull-decoding raises exposure to the 8-frame "fell behind" cutoff
  on `work.ls`; measure with `DesktopLatencyMeasurement` first.
- `SubscriptionFrame.answers` is `Int?` while checkpoints are `UInt64`.
- `RemoteTaskObservation` treating a client outage as "wait for this part" rather than
  an unavailable reading.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed.
- **Hierarchy.** Unchanged. The Mobile transcript's existing unavailable line carries
  the reconnecting sentence in place of an ended-watch error.
- **Surfaces and themes.** No new primitives; existing transcript unavailable state and
  `InlineCallout` only.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots` to
  confirm the shared chat captures are unchanged, plus one Simulator capture of the
  Mobile transcript in its reconnecting state across Loopflow Dark, Loopflow Light and
  Terracotta.

Placement: Wave `flow` (the Task's existing Wave).
