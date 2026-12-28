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
   unavailable on …". All three themes showed both Retry buttons.
   Recommend a separate fix across listed and linked pages. Both notices
   clear on reconnect.

Implementation choices:

- A brand-new Review has no list answer while disconnected. Check the new
  lookup with a fresh `review.detail(selection.target)` outside the mounted
  state. The open reader test uses a real in-page click and closes the
  fixture transport so that both Review and page reads experience the outage.
- Use only the three relevant SessionChatTests selectors on the disposable
  Simulator. Reuse its window for both screenshots to preserve reader state.

Compression kept the page-scoped SwiftUI state. The offline message in the
guide applies to unlisted destinations because listed?.work still resolves
from the last page list. The sequence test's final transition also covers an
offline lookup with no held owner. The hosted test checks a fresh lookup
while another reader holds that same page.
