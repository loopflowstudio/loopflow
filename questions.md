# Open questions — 5e2ca1

Assumptions taken (reversible):

1. **How long the hold lasts.** Assumed: for as long as the reader stays open
   and the page's Machine has no live reading, with no timeout. The brief says
   "brief link drop"; a long outage keeps the page too, matching listed pages,
   which already stay indefinitely. A live reading that no longer resolves the
   owner ends the hold and clears `held` (so a subsequent drop cannot resurrect
   a page confirmed gone).
2. **"Not confirmed" is per Machine, not per link.** Assumed
   `feed.liveMachines.contains(machine)`. A peer Machine going unavailable
   while the link is up holds the page the same way (including listed pages
   dropped from a peer-only `ReviewContents` response).

Resolved during kickoff:

- **Desktop parity.** Checked `WorkReviewView.linkedOwner` and
  `WorkTreeProjection.workspace`: `WorkTreeProjection` keeps cached
  `Report<Workspace>` entries after `WorkStore.markFleetCached()`, so Desktop
  does not lose an open linked page on a link drop. Left untouched.
- **Fixture page listing.** Checked `HeldServer` (`TaskFeedTests.swift:485`):
  `study.html` is listed in `work.review`'s `pages`, so the hosted link-drop
  test must add an unlisted compiled page (`sibling.html`) to
  `workspace.file.read`.

Left open:

3. **Copy for a new link followed while disconnected.** It still reads "This
   page is no longer available", which is not true of a page that was never
   confirmed. The brief keeps new lookups live-only and does not ask for new
   copy, so none is added.
4. **Stacked callouts.** During a real link drop `reload()` bumps `pageAttempt`,
   so `ReadingView` may show "Page unavailable" under the Review-level "Review
   unavailable on …". Listed pages already do this. Decide from the Simulator
   capture whether it warrants a follow-up Task.
