# Open questions (51272a)

Assumptions taken in `plan.md`; each is reversible.

1. **Run in the way.** Failed completion counts as Waiting only with no Run or
   an Ended Run. Alternative: always (even while a repair Run is Working).
   Took the gated form so a person who already restarted the Run is not still
   counted and alerted.
2. **"Ready to complete" stays Idle.** Its sentence ("run lf work complete X")
   also asks a person to act, and it is what a parent waiting for children
   reads as, which looks like wrong wording. Out of this brief; worth its own
   look.
3. **No wire field for wait reasons.** Clients derive the completion item from
   `status == waiting && completion.status == failed`, like stops and landings.
   A typed `waits` list on `WorkExecution` would be the stricter single source
   but needs a protocol bump; not taken.
4. **`lf work ls`** for a request-only Work (no workspace/Run) with a failed
   completion will read Waiting instead of Unstarted. Assumed wanted. A
   request-only **Ready to complete** Work stays Unstarted (filter keys on
   `status == Waiting`, not on having a completion).
5. **Re-notify after a repair Run ends still failed.** Assumed wanted.
6. **All Work State cell & Brief children read `"Waiting · Completion failed"`.**
   Existing `[statusWord, completion?.word]` composition produces `"Waiting · Completion failed"`
   (secondary `"Waiting"` + warning `"Completion failed"` via `applyDetail`),
   matching `"Stopped · Completion failed"`. Alternative: suppress `"Waiting"`
   when `completion.status == .failed`. Kept the unspecial-cased composition;
   sidebar already uses `StatusDot` + `"Completion failed"` without repetition.

7. Added a partial index for queued requests because Machine state omitted
   Work with a request alone. The single-Work projection already kept it.
8. In `lf ready`, keep the sentence's leading Work label when it matches
   the CLI label, printing it once with the attendance marker if applicable.
9. CI repair uses exact-input SwiftPM cache hits. Both failed jobs restored the
   same cross-source cache and reused the RegistryQuery test object. The earlier
   successful job on the same runner image compiled that object. The focused
   test passed locally on Swift 6.2.3. A cache miss now rebuilds the tests.
