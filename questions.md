# Open questions — 568be6

Assumptions taken headless; each is reversible.

1. **Mobile collapses onto the persistent policy.** The brief says "evaluate".
   Taken as yes: Mobile's Task list, Sessions, Machines, and Work tree already
   run persistent watches over the same control link, and collapsing deletes
   `ServerWatchRetry`, `.afterBaseline`, `onReconnect`, and the transcript
   stream's own checkpoint/deadline/continuity-restart bookkeeping. Cost: a
   foreground phone with Chat open and no route to the Machine retries every
   ≤4 s until backgrounded (`suspend()` cancels all watches), whereas today a
   first-connect failure stops and waits for Retry. Reversible by restoring a
   first-connect stop if battery telemetry shows an issue.

2. **Mobile client-outage copy.** A client-side `.unavailable` maps to the
   existing `"Reconnecting for a live transcript."` rather than surfacing
   `ServerLink.disconnected` (which reads as Desktop CLI advice). Server-sent
   `frame.unavailable` keeps its verbatim sentence (e.g. `"Machine offline"`,
   `"Store unavailable"`). While the control link itself is down,
   `SessionChatView` suppresses the transcript banner so `MobileConnectionLine`
   remains the single deck-wide status line.

3. **Raw seam + `ServerWatch.frames(_:)`.** `RegistryQuery.subscribeRead` and
   `ServerClient.subscribe` return `ServerWatch<ServerSubscriptionUpdate>` with
   each `.reading` carrying the sending link’s `ReadOutput`. `ServerWatch.frames(_:)` does
   pull-based `@concurrent` decoding using the stream's shared queue. Swift 6.2
   can call an unfolding closure again after a throw. Dropping its source on
   failure stops queued frames and avoids an unchecked iterator wrapper.
   Decoding inside the transport for `RegistryQuery`
   would require a factory protocol (ruled out by `AGENTS.md`) and move
   transcript-page decoding onto the link actor.

4. **Two decode placements remain** (`watchReadings` on the link actor vs
   `frames` on pull). Left for a measured follow-up with
   `DesktopLatencyMeasurement`; not filed.

5. **Mobile Retry affordance stays.** Still reached on server-sent
   `frame.unavailable` (e.g. `"Machine offline"` while the paired control link
   is up, tested by `SessionChatTests.testCachedChatKeepsItsRowsAndDisablesSendUntilRetryReadsLive`)
   and on server refusals (`not_found`, etc.).

6. **`SubscriptionFrame.answers` becomes `UInt64?` in this change** (concept
   review). Rust sends `Option<u64>`; the Swift mirror alone was `Int?`, so no
   wire change. Every surviving consumer compares it to a `UInt64` checkpoint.
   Reversible.

7. **Use reader cancellation to fence old Chat watches.** Both readers run
   on the main actor. Stopping cancels the task before a replacement starts,
   so checking cancellation after suspension also covers queued frames and
   retry timers. Mobile keeps its separate page ID for one-shot reads.

8. **Keep Mobile Hold during connection retries.** The 15-second baseline
   deadline recycles the link without resetting the 30-second waking clock.
   A server-reported outage or refusal returns held text to the composer.
   Desktop's existing handling of a failed read stays unchanged.

9. **One migration commit.** The shared watch and checkpoint types reach both
   clients and their fakes. Migrating them together avoids an interim line API.
   No caller selected a buffer size or filtered updates after migration, so
   the internal map always delivers to the existing eight-frame buffer.
