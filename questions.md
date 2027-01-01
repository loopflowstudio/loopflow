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
4. **`lf work ls`** for a request-only Work (no workspace/Run) will read Waiting
   instead of Unstarted. Assumed wanted.
5. **Re-notify after a repair Run ends still failed.** Assumed wanted.
