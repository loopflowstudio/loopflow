# Open questions — 77b9b2

1. **Bound Session narrowing.** Assumed: a bound Session with a live `workspaceId` resolves to that one checkout, not to all of its Work's checkouts. This changes the Shell dock and palette choices on Session pages for bound Sessions whose Work has more than one checkout. It is reversible: drop the early return to restore today's list.
2. **Turn diffs for cross-bound Sessions.** `openChanges` / `readPatch` in `WorkSessionPane.chatActions` still use the page's Work (`workDiff(work: work, …)`). Should they use `presentation.key.task` the way forkTurn now does? This is out of this brief, so it is left unchanged.
