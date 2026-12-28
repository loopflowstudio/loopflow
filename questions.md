# Open questions — b230e8

Assumptions taken headless (each reversible):

1. **Scope is live pages only.** Retained pages and landed summaries keep
   today's "This Work landed. View files in the PR." Retained siblings are
   follow-up A. The brief names only `ViewAddress.Target.page`.
2. **Mac opens the sibling in the Review being read** (`window.canvas`), not in
   the owning Work the way file links do. Reading a parent Work's Review should
   not jump Works to follow a cross-reference.
3. **iPhone replaces the page in Review, pushes a sheet from a sheet.** In
   Review the only way back is the page's own link or "All N"; there is no
   in-Review back stack.
4. **Any compiled-path sibling qualifies** (`.html`, not `.page.html`), stamped
   or not, matching what Chat page cards and checkpoints can already open.
5. **`foo.html#L12` from a page opens the rendered page**, not source at line
   12. Source lines belong to `.page.html`, which still opens in Files.
6. **The fragment is an arrival point, not tracked state.** See plan
   Constraints and follow-up B.

Not yet run: a scripted `location.hash` change on `about:blank` in the iPhone
`WKWebView` (slice 1 proves or refutes it; fallback is loading with a document
URL that already carries the fragment).

Undecided, left open: whether Chat links to compiled HTML should also render
(follow-up C).
