# Open questions — 638dab

Assumptions taken headless; each is reversible inside `ThemeChoice.resolve` or `AppearanceStore`.

1. **Desktop stops keeping the last good theme on a bad `theme:`.** Today a
   typo by hand keeps the colors on screen until relaunch (test
   `outsideEditsReloadAndUnknownNamesKeepTheLastGoodTheme`). The plan draws
   Loopflow's default for the failed side at once, because Mobile has no
   history and a history-dependent rule cannot be identical on both. The
   alternative is a shared resolver that takes the previously drawn pair as
   its fallback; both surfaces would then match only if they saw the same
   sequence of edits.

2. **An unreadable single name keeps its side** (dark theme → Loopflow Dark in
   both appearances). The alternative is to treat it like an unknown name and
   follow the system. Chosen because the declaration still says "one dark
   theme always", and Desktop's Settings needs a mode for it either way.

3. **Unknown-name notice copy** changes "keeping `<theme>`" to "using
   Loopflow’s default" since nothing is kept and in a mixed pair like
   `light:Folio,dark:Onxy` the light appearance draws Folio while the dark
   fallback is Loopflow Dark. Authorship of the original sentence was not
   checked; if a specific side name (`Loopflow Dark`/`Loopflow Light`) is
   preferred, `Problem.unknown` can carry its fallback side.

4. **Mobile stays silent about problems.** The README already sends people to
   Desktop's Appearance pane. `Resolved.problems` makes a Mobile notice cheap
   later, but none is designed here.

5. **Absent `theme:` draws a personal `Loopflow Light` / `Loopflow Dark`
   override when one exists** (reversed in concept review). An unstated or
   failed side is the default *name* looked up like any other, and the Machine
   now always sends files with those two names so Mobile sees the same
   override. The earlier assumption (bundled built-in, no Rust change) made
   Desktop draw a theme no row in Settings names, with no notice. Alternative
   if the Rust change is unwanted: keep the bundled built-in for unstated
   sides and accept that mismatch in Settings.

6. **Desktop's `notice` becomes derived** from the current declaration
   problems plus a transient failure. Alternative: keep the stored string and
   `keepingNotice` flag; then a mode toggle clears a notice whose problem
   still holds until the next file-watch tick.

7. **A pinned theme’s editing side comes from its known declaration.** A personal
   file named Loopflow Dark could itself be light. Deriving the editor mode from
   the fallback’s colors in that case would hide the dark file needing repair.
   Desktop uses the pinned side to keep the right name available in Settings.

8. **The shared result carries the editor selection directly.** Only Desktop and
   the new tests read the branch's three selection fields. A system pair has
   two usable names, and a pinned choice has one name and its original side.
   Omitted and unknown names select the default as before. Problems still
   distinguish unknown names from omitted ones.
