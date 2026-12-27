# Open questions — 568be6

Assumptions taken headless; each is reversible.

1. **Mobile collapses onto the persistent policy.** The brief says "evaluate". Taken as
   yes: Mobile's Task list, Sessions, Machines and Work tree already run it over the
   same connection, and it removes `afterBaseline`, `onReconnect`, and the transcript
   stream's own checkpoint/deadline bookkeeping. Cost: a phone with a transcript open
   and no route to the Machine retries every ≤4 s until the screen suspends, where
   today it stops and waits for Retry. If that is unwanted, keep the terminal error on
   the *first* connect only.

2. **Mobile outage copy.** A client-side outage shows the existing "Reconnecting for a
   live transcript." rather than the transport's reason
   (`ServerLink.disconnected` reads as Desktop advice about commands). Is one fixed
   sentence right, or should the reason show after N seconds?

3. **Raw seam, typed watchers.** `RegistryQuery.subscribeRead` returns
   `ServerWatch<ServerSubscriptionUpdate>` and each `.reading` carries its link's
   unreadable sentence. The alternative, decoding inside the transport for these
   consumers too, needs a generic seam (a protocol) and puts transcript-page decoding
   on the link actor.

4. **Two decode placements remain** (`watchReadings` in the transport, `frames` on
   pull). Left for a measured follow-up; not filed.

5. **Mobile Retry affordance.** With self-recovery, the transcript's Retry is reached
   only after a refusal. Left in place.
