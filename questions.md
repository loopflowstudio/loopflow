# Open questions — 1b240e

1. **Disabled Attend still shows the attendance sentence.** When the owner is
   offline or a write is sending, the item is disabled but hovers
   `Attend · Its checkpoints come to you on …`. The Brief bell and sidebar
   hover bell share that text.
   Decision: leave `attendanceHelp` unchanged so all three surfaces stay
   consistent; changing disabled Attend copy is separate work.

2. **Exact disabled Abandon tooltip copy.** Settled on:
   - `<Machine> is offline.` (named owner or sole named cached reporter)
   - `This Mac is offline.` (local Machine offline)
   - `The owning Machine is offline.` (unnamed owner offline)
   - `No live Machine reports this Work.` (multiple/unnamed cached reporters or no local Machine connected)
   - `Another triage action is in progress.` (`triaging` or `asking != nil` while Machine is live)
   Offline reason takes precedence when both offline and busy hold.

3. **SwiftUI `.help` inside `contextMenu` — RESOLVED by probe.**
   Verified on macOS 26.7.4 / Swift 6.2.3 via `NSHostingView.menu(for:)`:
   `.help(text)` populates `NSMenuItem.toolTip` on both enabled and disabled
   buttons, while `.help("")` sets `toolTip = ""`. Conditional `if let help`
   leaves `toolTip == nil`. No `NSMenu` bridge fallback is needed.

4. **Enabled Abandon has no tooltip.** Silence is right: the title and
   confirmation sheet already describe the action, and the brief asks only for
   disabled items to explain themselves.

5. **`attendanceAction(for:)` helper.** Assumption (concept review, headless): not
   added. `rowMenu(for:)` is its only caller, so the Attend/Unattend action is
   built inline there. Reversible.

6. **Should disabled Attend explain itself too?** Still open for `ship-review`
   (plan Deferred findings 1–2). Pass 1 follows decision 1 above.

7. Placed the rendered sidebar and table comparison in WorkOutlinerRegressionTests
   to reuse its window, mouse, and layout helpers. The test clicks Attend on the
   sidebar, then checks that an already-open Unattend action cannot write after
   the Machine disconnects. Navigation tests cover the remaining Abandon reasons.

8. Compress keeps the window's triage check with the store's attendance check
   in `WorkWindow.canChangeAttendance(_:)` for the menu and both bells.
   Store writes and batch triage retain their own rules. The outliner tests
   use the shared live fixture so they wait for local Machine identity too.
