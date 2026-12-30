# Open questions — 8a225d

1. **Disclosure key drops `turn`.** The brief says "keyed on SessionTurnDiff so unjoined rows
   work". The plan stores `(beforeOID, afterOID, recordedAt)` instead of the whole value, because
   the server re-derives `turn` on each read (`turn_snapshots.rs:729`) and a whole-value key would
   close an open well when the join arrives. The model API still takes `SessionTurnDiff`.
   Assumed; the fallback is `Set<SessionTurnDiff>`, a one-line change.

2. **Loaded patch stays in the card.** A recycled open card re-reads `work.diff` and shows
   "Loading patch…" briefly, which can shift rows while scrolling back up. Not measured. If it is
   visible on a phone, the patch reading belongs in the model beside the disclosure.

3. **Row identity on a join flip.** `ChatTimelineTarget.diff` is still the whole value, so the
   card remounts when `turn` changes. Switching it to the capture identity would stop that but
   changes scroll-target equality; left alone.

4. **Capture framing.** The plan calls `jumpToLatest()` after opening so the well is on screen,
   and sizes the fixture patch to one screen. Unverified until a Simulator renders it; if the
   heading scrolls off, shorten the fixture patch rather than scripting offsets.

5. **Does a lazy stack drop the card's state in practice?** Taken from the ship-review finding,
   not reproduced here. The remount test covers the same loss deterministically.
