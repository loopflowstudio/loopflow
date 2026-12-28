# Open questions — fa3fd8

Assumptions taken headless; each is reversible.

1. **The f1 finding text was not recoverable.** The b230e8 Workspace and its
   ship-review page are gone; the design works from the Task brief and the
   merged code. Assumed f1 = "an in-page panel change is lost on rewrite because
   the address never learns it."
2. **Live fragment changes add no Back stop on Mac** and replace the top sheet
   page on iPhone. Assumed, matching #2324's "Desktop adds no Back stop."
3. **A link to the page already on top of the iPhone sheet replaces its
   fragment instead of pushing a second copy.** This changes #2324's behavior
   for that one case. Simpler option taken; say so if stacking was intended.
4. **iPhone scroll position across a rewrite is left as a follow-up**, though
   #2324 listed it as a post-merge check. Include it here if "preserve" was
   meant to cover scroll on the phone too.
5. **`WebPage.url` publishing `replaceState` is unproven** (only `WKWebView.url`
   was probed). Slice 1 settles it; the fallback is named in the plan.
6. Placement: the Task sits under LOO-1270 in the `flow` Wave. Left as is.
