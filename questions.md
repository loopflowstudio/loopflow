# Open questions — 1b240e

1. **Disabled Attend still shows the attendance sentence.** When the owner is
   offline or a write is sending, the item is disabled but hovers
   `Attend · Its checkpoints come to you on …`. The bells share that text.
   Assumed: leave it; changing it means changing `attendanceHelp` for all three
   surfaces, which is beyond this Task. Worth its own Task if it bothers anyone.

2. **Exact tooltip copy.** Drafted `<Machine> is offline.`, `No live Machine
   reports this Work.`, `Another triage action is in progress.` No direction
   was given on wording.

3. **SwiftUI `.help` inside `contextMenu` is unverified.** Slice 1 of the plan
   checks it by hand; the fallback (one `NSMenu` builder for both surfaces) is
   named there. Assumed the simple path until the check says otherwise.

4. **Enabled Abandon has no tooltip.** Assumed silence is right; the brief asks
   only for disabled items to explain themselves.
