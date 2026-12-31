# Open questions and assumptions (9c661d)

Headless design and kickoff; each choice is reversible in one line.

1. **Top air is `Spacing.md` (12 pt), not `Spacing.xl` (20 pt).** The brief asks for "edge-aware vertical air" without a number. Measured on `/private/tmp/qa549/notice-sheet-Loopflow-Light.png`, the shadow's dark body sits in the first ~9 pt above the pill, tapering to `rgb(244, 244, 244)` (~4% tint) at 12 pt and pure white at 18 pt. 12 pt matches the side inset from #2488 so the pill sits evenly inside its top corner while clearing the dark shadow body from the header divider. Bottom stays `Spacing.xl` (20 pt).

2. **Entrance travels the air distance (12 or 20 pt) instead of `.move(edge:)`'s full pill height.** The brief says "top/bottom entrance"; the literal reading is `.move(edge: edge)`. A full-height move from the top slides the pill across the sheet/panel header, which is the chrome this Task is clearing. The chosen rule also shortens the bottom entrance from 60–130 pt to 20 pt on iPhone hosts and on Desktop's pre-window fallback. If the longer bottom travel is wanted, keep `.move(edge: .bottom)` for `.bottom` only.

3. **`.compositingGroup()` before `.shadow(...)` is included, though the brief does not name it.** `Notice.swift:152` is the only `.shadow(` in `swift/`; without `.compositingGroup()`, `Text` and `strokeBorder` cast their own `#000000` shadows onto `surfaceElement` (confirmed in `notice-sheet-Loopflow-Light.png`, `notice-ready-sheet-Loopflow-Light.png`, and `mobile-review-landing-Loopflow-Light.png`). `LoopflowPalette` keeps ground colors closed behind `.ground(_:in:)`, so `.compositingGroup()` is the clean one-line fix. Drop it if it interferes with `NoticeHold` or `.textSelection(.enabled)`.

4. **`NoticeView` anchors itself; iPhone hosts drop `alignment:`** (concept-review, replacing the earlier "edge argument beside the host's alignment"). `NoticeView` ends in `.frame(maxHeight: .infinity, alignment:)`, which macOS's `NoticePresentation` already did for bottom. The edge is then said once per host, a forgotten edge gives a whole bottom Notice instead of a top pill with bottom air, and `MobileDeckView`'s 44 pt clearance stays an ordinary outer `.padding`. Cost: `NoticeView` no longer hugs vertically, so the #2488 size test is replaced by a frame-position test. To undo: delete the `.frame` line and restore `alignment:` at four sites.

5. **Desktop hosts keep their inert `alignment: .bottom`.** Removing it is a no-op but touches four Desktop views from a `mobile` change; listed under Deferred findings instead.

6. **A `notice-panel-<theme>` capture joins `testSheetNoticesInsetAcrossThemes`.** Without it no capture renders `MobileDeckView`'s own top overlay; `mobile-review-*` renders a hand-written copy.

7. The accessibility identifier `notice` belongs to Text. ViewInspector exposes modifiers but cannot report the rendered pill frame. Measure the opaque center column with SwiftUI ImageRenderer at 1×, so a diagnostic or shadow cannot shift the measured edge.

8. The shared scroll view was the UIKit hit-test result even within the SwiftUI Notice; this cannot prove gesture routing. Keep rendered placement assertions and leave actual taps and selection to mobile QA.

9. In the whole-deck sheet capture, two frames visibly alike differed only at a native sheet edge (e.g. x=1169 y=316, one 8-bit level). Dark and Light failed the 4 s stability check even when the Notice animation was disabled. Mounting the sheet host alone lost the deck’s Waiting feed. Kept the full deck and hid its duplicate Notice while the Work sheet is up, preserving expiry. The unchanged pixel comparison and deadline passed twice, with the same frames in the Notice region.
