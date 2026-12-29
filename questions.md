# Open questions — 9ba34b

1. **Hand-written pages lose `localStorage` persistence on the local Mac.** 63 of 262 hand-written
   scratch pages on this Machine store a theme or picks there. On `about:blank` the access throws;
   62 guard it and simply forget across reloads, as they already do on remote Machines and iPhone.
   Assumption taken: accept the loss, no storage shim. The alternative is a document-start script
   that supplies an in-memory `localStorage` on every host, which fixes the one unguarded page but
   still does not persist.
   Concept review re-scanned independently (338 pages, 268 hand-written, 65 touching
   `localStorage`): the same single page has an access outside a `try`, in a click handler, so no
   page stops running at load.

2. **Sibling assets in hand-written pages.** The inventory found 107 pages with relative
   images. Native Review now requires self-contained pages or stamped captures. Whether to
   support sibling assets through the bridge remains a separate decision.

3. **Absolute `file://` links to a sibling compiled page** no longer resolve to `.page`:
   `file:///co/tech-topics.html` opens in Files (via `TerminalHyperlink(url:)`) and
   `file:///co/tech-topics.html#topic:7` is refused with the shared line-fragment check (matching
   Chat and Terminal). Assumption: fine; compiled pages write relative links, and no page on this
   Machine was found relying on the absolute form.
   This also changes remote Machines and iPhone: there `file:///co/notes.md#summary` opens the
   file today and is refused after. Accepted as the same rule Chat and Terminal apply; pinned by
   two new `pageLinksKeepTheSharedChecks` rows.

4. The mounted pre-change TaskHTMLView gave different answers by directory.
   Under this checkout's .lf/scratch neither base loaded shot.png, style.css or go.js.
   Under URL.temporaryDirectory the file base loaded all three. An embedded copy of
   the PNG loaded in all four cases (see origins.log and ReviewOriginProbe.swift).
   Assuming the single about:blank policy still applies to temporary checkouts.
   Those pages can lose sibling resources. Document that exception for review.

5. Use WebKit's default for WebPage.load(html:). The installed macOS SDK declares
   about:blank as the default, and the mounted local and remote tests check location.href.
   Keep URL.reviewDocument internal to the shared navigation policy.
