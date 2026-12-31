# Open questions — eb3867

1. **Hook lives in the marker, not at "one call site per host".** The brief
   (ship-review 1a) asked for an unmount/switch hook with about one call site
   per host. Probes showed SwiftUI's `dismantleNSView` on the `LazyVStack`
   background marker fires with the outgoing `NSScrollView` and all row frames
   intact (once marker removal moves to `viewDidMoveToWindow()` so child-first
   dismantle order cannot empty the table). Assumed zero host call sites meets
   the intent better than wiring `navigate`, history, palette, Session
   switcher, and `openBeside` separately.

2. **Hide and zoom.** The brief lists them as losing the offset. From
   `WorkCanvasHost.swift`, neither unmounts the pane (panes stay mounted at
   opacity 0 with `lastSize`). Assumed no unmount work is needed for hide;
   zoom's width-change rewrap is a resize problem left out of this Task.

3. **Two windows on one Session.** Chose: when a second window still has the
   same `SessionChatModel` mounted, the unmounting window skips saving so
   arming `@Observable restoringPlace` does not yank the open window. The
   alternative (per-window saved viewport) splits a reading place the model
   treats as one.

4. **Closing a Work window (`⌘W`).** Probed `window.contentView = nil` /
   `window.close()`: the hosting view detaches from its window before
   `dismantleNSView` runs. Kept out of scope as a follow-up; this Task covers
   all in-window panel switches, Session switches, Work switches, and TUI
   switches.

5. **Interrupted restore.** Keep the pending restore. The unguarded version
   replaced row 44 at 20 pt with row 60 at 16 pt in the rapid navigation test.

6. **One pending restore.** Compression replaced the property observer with a
   single optional (place, viewport) pair. Assumed a handoff naming the same
   item should still keep the offset. Changing the item drops it.

7. **Implementation and verification.** Kept the viewport reader scoped to an explicit
   NSScrollView. After deleting the host save, the only consumers of the
   key-window lookup and forced layout were tests. Markers join the weak table
   only on window attachment, so never-attached markers need no teardown.
   Exercised navigation with an offscreen Work window reporting visible occlusion
   so the real Store projects fresh reads. The existing guide change in 75ae9e92ca
   already covers the requested behavior.

8. **Interrupted restore in CI.** Use a tail-only transcript for the intermediate
   mount so the saved passage remains unavailable until after unmount. This
   keeps the teardown regression in the test without assuming that a layout
   call runs before SwiftUI starts restoring.
