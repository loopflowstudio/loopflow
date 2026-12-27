# One persistent watch for every Swift live read

Task 568be6. Implementation complete. Full suites and visual checks belong to gate and review.

## Outcome & demo

Every Swift live subscription—Desktop and Mobile—runs on one persistent watch
policy (`ServerWatch`, 100 ms → 4 s backoff, 15 s baseline deadline, `mark(0)`
on reconnect) and constructs outage frames in one typed place
(`SubscriptionFrame.init(_: ServerSubscriptionUpdate)`). Hand-encoded outage
JSON, `LineSubscription`, `ServerWatchRetry`, and `onReconnect` are gone.
The `.unavailable` case initializes every required field directly.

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

## Implementation

- Passes 1–3 shipped together in the local commit `6e421e1a8`. Both Swift clients use persistent watches, typed outages, and UInt64 checkpoints. No line API remains.
- Pass 4 focused checks passed at `6e421e1a8`. Gate and review own the full Swift, iOS, loopflow and architecture suites, the two-Machine integration test and visual verification below.

## Findings for review

- The focused Swift rerun passed 68 tests in six suites (`.lf/scratch/swift-watch-2.log`). Production Swift has zero retired APIs or hand-encoded outage frames. A temporary `swiftc -emit-sil` probe added and decoded a required key and failed only at the outage initializer. Plain `-typecheck` does not check definite initialization.
- Swift 6.2 calls an unfolding stream again after a throw. The first run reproduced a queued outage escaping after a decode error. `ServerWatch.frames` now drops its source and cancels on failure. It pulls from the existing bounded queue via `first(where:)` off the main actor, with no unchecked iterator wrapper.
- Mobile keeps the original waking time and a held message across the 15-second link retry. An explicit server failure returns held text to the composer. Desktop's existing failed-read behavior stays unchanged.
- Mobile transcript and Files recover through the persistent watch. The foreground phone retries until suspended, including on initial link failure. No transport, schema, or auth changes on the server.

## Deferred findings

From the plan-stage and built concept reviews (built review at `5c90414e6`: outcome holds, no review targets). None blocks; `ship-review` decides each.

1. **Two ways to turn a raw watch into a typed one.** `watchReadings` decodes on
   the link reader inside `subscribe(map:)`; `frames` decodes on the consumer's
   pull. `map:` is now private with two callers (identity and
   `SubscriptionFrame.init`). Once measured with `DesktopLatencyMeasurement` on a burst of `work.ls`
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
5. **The build-mismatch sentence is assembled in three places.**
   `ReadOutput.decode` already maps a `DecodingError` to the sentence plus
   where decoding stopped. `SubscriptionFrame.init(_:)` reaches past it to
   `output.json` and repeats the mapping without the place;
   `ServerSubscription.receive` has a third copy for its `answers` peek. This
   work, about ten lines: call `output.decode(Self.self)`, make
   `ReadOutput.json` and `.unreadable` private again, update the
   `RegistryQueryTests` expectations. Visible change: a fake reading with no
   link reports "lf query JSON did not decode" instead of a raw
   `DecodingError`. Recommended fix-here.
6. **The typed frame forgets an outage's origin.** Mobile Chat and the Mobile
   Task list read the raw `ServerSubscriptionUpdate` to tell a lost link from
   a server-reported outage; everything else uses `frames`. Note only; a
   third raw consumer would justify carrying the origin on the frame.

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

## User-facing docs

- `docs/server.md` (Keep working through a connection loss)
- `docs/surfaces.md` (Loopflow Mobile, Read while disconnected and Work on another Machine)
