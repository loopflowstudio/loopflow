# Open questions — b8225d

Assumptions taken headless; each is reversible.

1. **Owned by the registry, not a sibling singleton.** The brief says "beside `SessionTranscriptRegistry`". The plan puts `reviewQueues` *on* the registry because the registry builds each Chat model and must hand it its queue, and it already carries the home-vs-test-directory split. A separate `ReviewQueues.shared` would need the same split and a second injection path. Say so if a peer object is wanted.

2. **The in-progress note is shared too.** `ReviewComments.selection` and `.draft` sit on the queue, so line selection and half-typed note text mirror across windows, like a Chat draft. Keeping them per window would mean splitting them off `ReviewComments`; not planned.

3. **Queues are never evicted.** They used to die with their window; now with the process. Sent tints therefore outlive a closed window, which the docs line "Relaunching Desktop clears all tints" already describes. No eviction for ended Work is planned.

4. **Chat queue = the Session's Work.** Today a Chat pane uses the selected Work's queue. The plan binds the model to `key.task`. Reading `WorkTreeProjection`, these are the same Work for every selection that shows a Chat. If a Session can be listed under two Works' states, `sessionWork` keeps the last one and that is the queue it gets.

5. **Steer text drafts stay per window.** Only notes are unified. Two windows can each hold a different Steer draft for the same Work and whichever sends first takes the notes.

6. **Two WebViews on one review page.** Untested today because queues were per window. Slice 2 exists to find out whether the existing `savedPageState` re-apply settles or echoes, and whether composites survive a peer's sync.
