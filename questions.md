# Open questions — fa3fd8

Assumptions taken headless; each is reversible.

1. **The f1 finding text was not recoverable.** The `b230e8` Workspace and its
   ship-review page are gone; the plan works from the Task brief, Jack's comment
   on `b230e8`, and the merged PR #2324 code.
2. **Live workspace file rewrites are watched while a live Review page is open.**
   Neither `WorkReviewView` nor `MobileReviewView` previously subscribed to
   `workspace.files.watch`, so `lf page build` in a terminal would not reload an
   open Review page. Watching `observeFiles` / `.workspaceFilesWatch` for the
   open page's workspace (keyed on `TaskFilesRevision.fileStamp(for:)`) makes
   live rebuilds reload in place without touching `git diff` or disturbing other
   sibling pages. Remove the watch task if manual/checkpoint-only reloads were
   preferred.
3. **Live fragment changes add no Back stop on Mac** and replace the top sheet
   page in place on iPhone (matching #2324's "Desktop adds no Back stop").
4. **A link to the page already on top of the iPhone sheet updates its fragment
   in place instead of pushing a second copy.** The sheet and its stack both
   use the path as the identity for a Review page. Other sheet types still
   match the complete value.
5. **iPhone scroll position across a rewrite stays a follow-up**, as `.id(html)`
   recreates the `WKWebView` on changed HTML.
6. **Resolved during kickoff:** `WebPage.url` on macOS 26 was probed directly
   (both `withObservationTracking` and SwiftUI `.onChange(of: page?.url)`) and
   confirmed to publish `history.replaceState`, `location.hash =`, anchor
   clicks, and hash clearing on both `about:blank` and `file://` bases.
7. Placement: the Task sits under LOO-1270 in the `flow` Wave. Left as is.
8. **Concept review (plan pass):** a page's report that its fragment moved is
   recorded with `WorkWindow.noteTarget` on Mac and
   `MobileSheetStack.replace` on iPhone so panel changes leave focus alone.
9. Both Review hosts already pass a subscription-capable RegistryQuery to PageReader. Watch the open file there to share cancellation and stamp comparison, using a fixture query instead of adding a second watch hook to WorkFixtureTransport. Retained pages use the load-only initializer.
10. Share the same-document anchor check with TerminalHyperlink. An empty string means an empty anchor, and the exact document URL clears the fragment too. Pass the current report closure to observe to avoid a stale SwiftUI capture.
11. **CI repair:** Assert WebKit's selected DOM anchor in the fragment-navigation test. Both document bases selected the expected anchor in the headless probe, but their native scroll offsets differed. Leave scroll restoration coverage in the separate rewrite test.
