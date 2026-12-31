# Open questions

Assumptions taken headless; each is reversible.

1. **Hint, not bridge.** Taken because a bridge serves one host of four and
   misses the SVG and scripted pages that make up 101 of the 107. Reopen if
   the intent was that agent-written `<img src="shot.png">` pages should simply
   work in live Review, accepting that browser and retained copies differ.

2. **Should stamps accept SVG?** 485 of 523 sibling image references are SVG.
   `<img>`-loaded SVG runs no script, so pinning it by SHA-256 is plausible, but
   those pages also carry their own `<style>` and `<script>`, which
   `lf page build` refuses. SVG alone would not make them compile.

3. **Are multi-file mini-sites Review pages at all?** The `manabot.growth`
   galleries are made to be opened from disk. Review lists every
   `.lf/scratch/**/*.html`. An **Open in Browser** action for pages on this
   Machine would render them fully; no such action exists today, and it does
   nothing for a remote Machine or iPhone.

4. **Retained pages lose their captures.** Retention copies HTML only, so a
   retained compiled page shows `unavailable. Rebuild with lf page build.` for
   every capture, and the 37 retained catalogs show 2,992 missing PNGs. Copying
   captures needs a budget decision against the 64 MiB per Work cap (one
   catalog is 24 MiB). The detector skips `img[data-lf-src]` so already-compiled
   retained pages keep `runtime.js`'s inline error without a conflicting
   "use `lf page build`" banner; hand-written retained pages (such as the 37
   catalogs) still show the notice.

5. **Count remote files in the same notice?** `https:` and protocol-relative
   `//` images fail under the network block with no explanation either. Left
   out to keep the sentence about one cause.

6. **Catalog follow-up depends on a measurement** nobody has taken: opening a
   compiled page with 78 stamped captures (24 MiB) on Desktop and Mobile.

7. **Fact, not a count.** The notice reads `Files beside this page did not
   load` with no number. Taken in concept review because the count left out CSS
   `url()` and late-inserted elements, so it was a floor shown as a total, and
   because yes/no removes the set, cap and plural sentences. Reopen if the
   number itself is wanted; it returns as one property on
   `ReviewPageFileNotice`.

8. The detail leads with embedding files directly so inline styles and scripts
   have an actionable remedy too. It keeps the data URI and PNG/JPEG guidance.

9. Desktop and Mobile share the notice layout and keep the handler scoped to each rendered document. The guide uses “Review pages” for the HTML retained by `is_compiled_page`, including hand-written pages.

10. Removed the offscreen click-through test after CI timed out before either click and the test passed in isolation. Direct navigation-policy tests cover anchors and web handoff. The remaining Review tests cover fragment changes in a mounted page and clicks between sibling pages.

11. Removed `reviewPageReportsSiblingFilesWithoutImages` after CI timed out in the audio and script cases and the six-case matrix passed in isolation. The mounted image test still covers reporting a failed load, clearing the notice on rewrite, and reporting a late-inserted image. The offscreen matrix had repeated the SwiftUI-to-WebKit mount for each element type.
