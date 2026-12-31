# Open questions — 6ab07a

Assumptions taken headless; each is reversible.

1. **Work page entry is the Command Palette, not a header `···`.** The brief says
   "row context menu and/or Work page menu". The Desktop Work page has no
   Work-level menu today, and a header control for one rare destructive item is
   chrome the page does not otherwise need. Assumed: palette row now, a full
   Mobile-parity `···` menu as a separate Task if wanted.

2. **Right-clicking a marked row abandons that row only.** Finder convention would
   act on the whole marked selection. Assumed single-row because the brief asks
   for `works: [id]`, the sheet names what ends, and the batch bar is right there.
   Alternative: on a marked row, title it "Abandon N Selected…" and pass the selection.

3. **No destructive tint in the menus.** NSMenu (table) cannot match SwiftUI's
   destructive role without an attributed title; assumed plain ink in both.

4. **Disabled, not hidden, when the Machine is not live.** No reason is shown
   because Desktop has no sentence for a refused triage (it does have per-item
   reasons elsewhere: `attendanceHelp(id)` on the table's Attend item,
   `PageAway.machine` in Review), and the batch bar is silent the same way. If the Machine's refusal reason
   should travel on the wire (Mobile shows one), that is a Rust change and its own Task.

5. **After abandoning the Work on the canvas, the page stays on it.** Unchanged
   behavior from batch Abandon, but this path makes it common. Observe in the demo:
   does the page read clearly as abandoned, or should the window step Back?

6. **Native menu verification is headless.** ViewInspector could not discover
   the SwiftUI context menu through WorkSidebarView. The sidebar test invokes
   the shared row action and taps the sheet’s Cancel button. The AppKit test
   opens the table’s actual NSMenu and chooses Abandon after collapsing its
   parent. Leave the physical sidebar right-click for interactive review.
