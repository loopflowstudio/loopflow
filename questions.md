# Open questions — eb3867

1. **Hook lives in the marker, not at "one call site per host".** The brief
   (ship-review 1a) asked for an unmount/switch hook with about one call site
   per host. The spike showed SwiftUI's `dismantleNSView` already fires with
   the scroll view intact, so the plan has zero host call sites and removes the
   one that exists. Assumed this meets the intent. A host-side hook would have
   to cover `navigate`, history, palette, Session switcher, and `openBeside`.

2. **Hide and zoom.** The brief lists them as losing the offset. From the code
   neither unmounts the pane. Assumed no work is needed for hide; zoom's rewrap
   is filed under follow-ups rather than folded in. If either really loses the
   place in the app, that is a different bug than this one.

3. **Today's Work-switch behaviour.** Brief: restores to the turn passage.
   Code reading: lands on the tail. Slice 1's test at HEAD answers it; the
   design is the same either way.

4. **Two windows on one Session.** Chose: the window still open keeps the
   place, the one that left saves nothing. Alternative is a saved viewport per
   host, which splits a reading place the model treats as one.
