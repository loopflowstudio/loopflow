# Open questions — Task 291851

Headless choices made during kickoff. Each is reversible in a few lines.

1. **Narrow Desktop Review (`< 720 pt`) with a page open.** Because an unzoomed
   Desktop Companion pane in a `1440×900` window is `< 720 pt`, leaving the
   list-level `Review unavailable on <Peer>` banner (`InlineCallout` default
   `.failure` red) above `GeometryReader` stacks a failure-red banner directly
   above the calm stopped-tone `<Peer> is away; showing what was last read`
   callout while `ReviewList` is hidden. **Choice:** hide the list banner when
   `!wide && readingPage` (matching Mobile's `!readingPage` gate), and keep it
   at `≥ 720 pt` where the list is visible beside the page. Passed over:
   leaving the banner unconditional above `GeometryReader`.
2. **Cross-page links tapped while the Machine is away.** Desktop still
   navigates and lands on `Page unavailable`; Mobile keeps the current page and
   posts `PageAway.refusal`. **Choice:** leave unchanged — out of scope for the
   brief's two `PageReader` call sites and task-key self-recovery.
3. **Local Machine not live on Desktop.** Reads `<this Mac's label> is away;
   showing what was last read`. **Choice:** acceptable for the rare local
   server restart. Passed over: using `.link`, which renders nothing on a held
   page because Desktop has no Mobile-style connection line.
4. **Wide mode implicit selection (`target == .review`).** If a peer's page was
   auto-selected via `target == .review` (never explicitly clicked) and another
   Machine answers `ReviewContents.load`, `review.pages` drops the away peer's
   page and `review.selection(.review, wide: true)` switches away. Explicitly
   selected `.page` and `.retainedPage` targets stay mounted via cached
   `WorkTreeProjection.workspace`. **Choice:** leave `ReviewContents.selection`
   unchanged; out of scope for this Task.
5. **Going away triggers one read expected to fail.** That fail-fast read is
   what transitions `PageReader` into `.interrupted` so the held callout
   appears on the fleet push. Verify during QA that an away peer fails fast
   rather than hanging on a transport timeout.

Concept review (2026-12-28): no irreversible choice found. Item 4 has a real
case (laptop plus always-on Machine, zoomed Review auto-showing the newest
page); it stays out of this Task as `plan.md` deferred finding d1, and the demo
now clicks the page first. Items 1 and 5 carry into d2 and d3.

Implementation — use the actual WorkDetailView pane at 520 pt and 1,000 pt
(zoomed) for screenshots. These sizes put the reader on either side of the
720 pt list breakpoint regardless of the surrounding window's sidebar and
Session layout. The screenshot command has no surface option, so limit its
test arguments locally to the three new scenes for inspection and restore the
full catalog before commit.

Compress — treat “Pages open offline” as the local file behavior documented
under Review pages. Desktop can keep a loaded page open, but a first remote
read needs the Machine. The reconnect section now covers both cases.
The 18 page captures in .lf/scratch/screenshots/compress/ match the earlier
review/ PNGs byte for byte after moving GeometryReader around the whole pane.

CI repair — measure theme colors in the Review pane header. The shared pixel
at (20, 1000) falls inside the embedded page at narrow widths, where WebKit
uses the document's color scheme. Keep the snapshot assertions and both pane
widths. Limit the local test arguments to the affected Review scenes and
restore the catalog before committing.
