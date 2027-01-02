# Open questions (9819e8 design)

Assumptions taken headless; each is reversible.

1. **Chose routing over documenting plan-only cleanup.** The brief allowed
   either. Routing picked because the holder is reachable in the case the
   brief names (connected peer) and can refuse and report truthfully.

2. **A holder that is gone for good.** With routing, Abandon refuses while the
   claiming Machine is unreachable. Assumed: a released rental no longer holds
   a claim, so its Work abandons here. Not verified by a run. For a dead
   personal Machine, what releases its claim today? `work.unassign` also routes
   to the writer and refuses when it is unreachable, so it is not the escape.
   If nothing is, this needs a decision: an explicit "abandon here anyway"
   (plan-only, said out loud in the sheet) or a way to release a dead
   Machine's claim. Left open on purpose — do not invent a flag for it in this
   PR.

3. **A teammate's claim.** Does `Reading::route` answer `claimed: true` with
   the teammate's Machine, which this Mac may have no SSH route to? If so
   Abandon on a teammate's Work refuses with "machine … is not added". Is that
   the wanted answer, or should someone else's claim abandon plan-only?
   Slice 1 should print what the route is for this case.

4. **Descendants held on a third Machine.** `--children abandon` settles them
   in the parent's transaction on the parent's holder; their live-work refusal
   and cleanup still see only that Machine and converge by sync. Not fixed
   here. Worth its own Task if it bites.

5. **`work.complete`** has the same shape (cleanup scheduled only where it
   ran) but #2554 deliberately made it need only this Mac. Left `Here`.

6. **`OnHolder` vs reusing `OnHub`.** New variant chosen because unclaimed
   Work on a spoke would otherwise need the hub to abandon. If slice 1 shows
   `remote_ownership_writer` already answers `None` there, drop the variant
   and use `OnHub`.
