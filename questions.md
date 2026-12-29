# Open questions — 9ba34b

1. **Hand-written pages lose `localStorage` persistence on the local Mac.** 63 of 262 hand-written
   scratch pages on this Machine store a theme or picks there. On `about:blank` the access throws;
   62 guard it and simply forget across reloads, as they already do on remote Machines and iPhone.
   Assumption taken: accept the loss, no storage shim. The alternative is a document-start script
   that supplies an in-memory `localStorage` on every host, which fixes the one unguarded page but
   still does not persist.

2. **Relative images, CSS, video, and fonts in hand-written pages render nowhere in Review today**
   (107 pages with a relative `<img>`). The `file:` base never loaded them. This Task leaves that as
   it is. Making them render is a separate outcome: either `lf page build` becomes the only way a
   page shows pictures, or Review reads sibling scratch files for unstamped pages too. Not filed.

3. **An absolute `file://` link to a sibling compiled page** opens in Files instead of Review after
   this change. Assumption: fine; compiled pages write relative links, and no page on this Machine
   was found relying on the absolute form.

4. **The probe ran outside the app.** `WKWebView` and `WebPage` in an unsandboxed command-line binary
   loaded no sibling file on a `file:` base. Implementation should confirm once inside the Dev app
   (a hand-written page with a sibling `<img>`, before the change) so the PR can state it flatly.
