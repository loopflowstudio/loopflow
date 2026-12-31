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
   catalog is 24 MiB).

5. **Count remote files in the same notice?** `https:` images fail under the
   network block with no explanation either. Left out to keep the sentence
   about one cause.

6. **Catalog follow-up depends on a measurement** nobody has taken: opening a
   compiled page with 78 stamped captures (24 MiB) on Desktop and Mobile.
