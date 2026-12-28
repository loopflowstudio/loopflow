# Open questions — 5e2ca1

Assumptions taken (reversible):

1. **How long the hold lasts.** Assumed: for as long as the reader stays open
   and the page's Machine has no live reading, with no timeout. The brief says
   "brief link drop"; a long outage keeps the page too, matching listed pages,
   which already stay indefinitely. A live reading that no longer resolves the
   owner ends it.
2. **"Not confirmed" is per Machine, not per link.** Assumed
   `feed.liveMachines.contains(machine)`. A peer Machine going unavailable
   while the link is up holds the page the same way.

Left open:

3. **Copy for a new link followed while disconnected.** It still reads "This
   page is no longer available", which is not true of a page that was never
   confirmed. The brief keeps new lookups live-only but does not ask for new
   copy, so none is added.
4. **Stacked callouts.** During a drop the reader's reload fails, so
   `ReadingView` may show "Page unavailable" under the Review-level "Review
   unavailable on …". Listed pages already do this. Decide from the Simulator
   capture whether it needs its own Task.
5. **Desktop parity.** Not checked whether `WorkReviewView.linkedOwner` loses
   a linked page on a link drop.
