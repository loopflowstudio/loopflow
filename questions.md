# Open questions — a7521b

Assumptions taken headless; each is reversible before the protocol ships.

1. **`side` instead of an OID.** `session.turn_file` takes
   `side: "before" | "after"` rather than a third OID that must equal one of
   the pair. Assumed because it cannot name a commit outside the turn.
   Alternative: `at_oid`, mirroring `workspace.file.read`'s `at`.
2. **Any path in the capture is readable**, not only the turn's changed
   files. Assumed: the capture is the boundary, and a filter would be a
   guard with no product meaning. Captures hold tracked files plus untracked
   files Git does not ignore, the same reach as the working-tree read.
3. **Turns always read through the Session**, even with a live checkout.
   Assumed: one path, so zero/one/many checkouts behave alike. Cost: a turn
   whose captures are not retained on this Machine fails Whole file with the
   same "not kept" error as its patch (it could not open the diff either).

Concept review (plan pass) kept 1–3 and added:

4. **Swift reuses `ReviewSelection.Side`** for the `side` argument instead of
   a new Swift `TurnSide`; its raw values are already `before`/`after`.
   Alternative: a separate wire enum in `SessionTurnDiff.swift`.
5. **`WorkSourceView` takes a `read` closure** instead of a `SourceOrigin`
   enum. Alternative: the enum, if a later surface needs to compare origins.

6. **The read closure takes the byte limit.** Keep 1,048,576 in WorkSourceView so Files and both Changes sources share it.

7. Compression keeps side selection on the validated RetainedPair and exposes only a turn read from workspace files. The shared commit reader can stay private. WorkSourceView uses the snapshot's path for highlighting, which both file reads return.
