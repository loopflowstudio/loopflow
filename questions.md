# Open questions — 8a225d

1. **Disclosure key drops `turn`, and the row identity follows.** The brief says "keyed on SessionTurnDiff so unjoined rows work". The plan keys on `SessionTurnDiff.ID` (`beforeOID`, `afterOID`, `recordedAt`) because the server re-derives `turn` on every read (`turn_snapshots.rs:729`). Concept review made the same ID the scroll-target identity (`ChatTimelineTarget.diff(SessionTurnDiff.ID)`), so a join no longer rebuilds the card. Assumed; reversible. Fallback is the whole value in both places, which snaps or reloads an open well on join.

2. **`findAndFocusReturnFromInsideAnExpandedDiff` on remount.** Expected: the saved offset is discarded (cards are absent on first layout), the reader lands on `passage`, then the well reopens without a press. If Pass 1 instead sees the offset restore into the patch, the interval list's owner is the cause (plan `## Deferred findings` d1); do not widen timeouts.

3. **Diff line fill vs word fill in pixel assertions.** `ChatTurnDiffCard` renders diff lines inside `.codeWell()` on `.stage`, and `LoopflowPalette.diffLine` uses `DiffHighlight.lineOpacity` (`0.45`) for line backgrounds (opaque `palette.diffAdded`/`diffRemoved` only paints changed words on paired lines). The plan checks the composited line fills `ThemePaint(rgb: ..., opacity: DiffHighlight.lineOpacity).over(palette.codeWell.over(palette.stage))` rather than raw opaque `palette.diffAdded`/`diffRemoved`.

4. **Capture framing on 375×844 iPhone.** A `3 files · +18 −2` patch with zero context lines is ~640 pt tall plus the skipped-snapshot row, slightly taller than the ~590 pt iPhone Chat viewport. Placing the `-2` lines in file 3 ensures both added and removed fills appear after `jumpToLatest()`. If inspecting the Simulator PNGs shows the card heading scrolled off and we want it in frame, verify in Pass 3 whether the framing looks right or adjust the patch height.

5. **Loaded patch stays card-local `@State`.** A recycled open card re-reads `work.diff` and briefly shows "Loading patch…". Kept out of scope unless Simulator/usage shows visible scroll jitter.

6. **Verified framing.** At 375 pt the expanded image starts partway through Route.swift. Kept the bottom framing to show both types of line, Fork and the skipped snapshot. The collapsed image includes the full heading. The Mac remount test also confirmed the fallback to the saved passage in question 2.

7. **Lookup in the lazy stack.** The server retains at most 64 captures per Session (`turn_snapshots.rs`, `RETAIN`). Resolve each rendered diff against that small list, keeping first-match semantics and avoiding a second index on every timeline update. Revisit if the server starts paging long snapshot histories.
