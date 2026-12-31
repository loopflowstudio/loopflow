# Open questions — a7521b

Assumptions taken headless; each is reversible before the protocol ships.

1. **`side` instead of an OID.** `session.turn_file` takes
   `side: "before" | "after"` rather than a third OID that must equal one of
   the pair. Assumed because it cannot name a commit outside the turn.
   Alternative: `at_oid`, mirroring `workspace.file.read`'s `at`.
2. **Any path in the capture is readable**, not only the turn's changed
   files. Assumed: the capture is the boundary, and a filter would be a
   guard with no product meaning. Captures hold untracked files Git does not
   ignore, the same reach as the working-tree read.
3. **Turns always read through the Session**, even with a live checkout.
   Assumed: one path, so zero/one/many checkouts behave alike. Cost: a turn
   whose captures are not retained on this Machine fails Whole file with the
   same "not kept" error as its patch (it could not open the diff either).
4. **Mobile untouched.** Not traced whether Mobile's Whole file has the same
   gap for turns; file separately if it does.
