# Open questions — b230e8

Assumptions taken headless (each reversible):

1. **Scope is live pages only.** Retained pages and landed summaries keep
   today's `"This Work landed. View files in the PR."` Retained siblings are
   follow-up A. The brief names only `ViewAddress.Target.page`.
2. **Mac opens the sibling in the Review being read** (`window.canvas`), not in
   the owning Work the way file links do. Reading a parent Work's Review should
   not jump Works to follow a cross-reference.
3. **iPhone replaces the page in Review, pushes a sheet from a sheet.** In
   Review the only way back is the page's own link or `"All N"`; there is no
   in-Review back stack. In a sheet, pressing Back unmounts the sibling and
   reloads the linking sheet page at its original `(path, fragment)`.
4. **Any compiled-path sibling qualifies** (`.html`, not `.page.html`), stamped
   or not, matching what Chat page cards and checkpoints can already open
   (including sheet pages once `TaskFileView` drops its duplicate stamp gate).
5. **`foo.html#L12` and `foo.html#Links` from a page open the rendered page**
   at that fragment, not source at line 12. Source lines belong to
   `.page.html`, which still opens in Files.
6. **The fragment is an arrival point, not tracked state.** See plan
   Source of truth & follow-up B.

7. **Following a sibling link adds no Back stop on Mac.** It changes the
   target inside the same Place, like picking another row in the Review list.
8. **iPhone finds a page's owning Work from live placements**
   (`MobileWorkTree.reviewOwner(of:in:)`), the way Mac asks the Workspace,
   rather than from another listed page in the same Workspace.

Probe settled:
- Scripted `location.hash = "#" + fragment` works on `about:blank` in both
  `WKWebView` and macOS `WebPage` (fires `hashchange`, scrolls anchors, does
  not re-trigger `didFinish`). WebKit passes `about:blank%23<fragment>` to
  `decidePolicyFor`, so iOS `ReviewPageLinks` allows non-link navigations via
  `TerminalHyperlink.isDocumentAnchor(_:in:)` rather than `URLComponents.fragment`
  stripping.

Undecided, left open: whether Chat links to compiled HTML should also render
(follow-up C).

- The local WebKit test writes a real temporary HTML file. A probe found
  that a nonexistent file URL silently ignores location.hash changes even
  after loadHTMLString succeeds. The repository navigation fixture uses
  its peer Machine because its local /checkout paths are fictitious.

- Compression keeps the file fallback for callers without a live Review.
  Only live readers use `MobileLinks.reviewHandler(openPage:)`. The iOS
  navigation delegate uses the page parser's existing nil result for safe
  in-document anchors, including WebKit's encoded separator.

- During sync onto main, kept the CI repair's synchronous routing test and
  folded same-document anchor coverage into the repository sibling test.
  The separate iOS anchor scrolling capture stays retired. The synchronous
  test exercises both the live Review opener and the file fallback.
