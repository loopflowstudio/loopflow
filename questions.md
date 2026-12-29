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

2. **Relative images, CSS, video, and fonts in hand-written pages render nowhere in Review today**
   (107 pages with a relative `<img>`). The `file:` base never loaded them. This Task leaves that as
   it is. Making them render is a separate outcome: either `lf page build` becomes the only way a
   page shows pictures, or Review reads sibling scratch files for unstamped pages too. Not filed.

3. **Absolute `file://` links to a sibling compiled page** no longer resolve to `.page`:
   `file:///co/tech-topics.html` opens in Files (via `TerminalHyperlink(url:)`) and
   `file:///co/tech-topics.html#topic:7` is refused with the shared line-fragment check (matching
   Chat and Terminal). Assumption: fine; compiled pages write relative links, and no page on this
   Machine was found relying on the absolute form.
   This also changes remote Machines and iPhone: there `file:///co/notes.md#summary` opens the
   file today and is refused after. Accepted as the same rule Chat and Terminal apply; pinned by
   two new `pageLinksKeepTheSharedChecks` rows.

4. **The probe ran outside the app.** `WKWebView` and `WebPage` in an unsandboxed command-line binary
   loaded no sibling file on a `file:` base. Implementation should confirm once inside the Dev app
   (a hand-written page with a sibling `<img>`, before the change) so the PR can state it flatly.
