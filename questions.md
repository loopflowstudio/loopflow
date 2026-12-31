# Open questions and assumptions (9c661d)

Headless design; each was decided the reversible way and can be flipped in one line.

1. **Top air is `Spacing.md` (12 pt), not `Spacing.xl` (20 pt).** The brief asks for "edge-aware vertical air" without a number. 12 pt matches the side inset and clears the shadow's 6 pt upward reach. 20 pt would mirror the bottom but sits visibly lower than the side margins. Bottom stays 20 pt.

2. **Entrance travels the air distance (12 or 20 pt) instead of `.move(edge:)`'s full pill height.** The brief says "top/bottom entrance"; the literal reading is `.move(edge: edge)`. A full-height move from the top slides the pill across the sheet header, which is the chrome this Task is clearing. The chosen rule also shortens the bottom entrance from 60–130 pt to 20 pt on iPhone hosts and on Desktop's pre-window fallback. If the longer bottom travel is wanted, keep `.move(edge: .bottom)` for `.bottom` only.

3. **`.compositingGroup()` before the shadow is included, though the brief does not name it.** The light captures show ghosted Notice text; the cause is inferred, not tested. It is one line in the modifier chain being edited and the three-theme capture check would otherwise pass over blurred text. Drop it if it interferes with holding or text selection.

4. **Edge is an init argument defaulting to `.bottom`,** so Desktop and bottom hosts stay as written. The alternative, a `.notices(center, edge:)` host modifier owning both the overlay alignment and the edge, would touch all eight hosts and still need a side door for `MobileDeckView`'s 44 pt header clearance.
