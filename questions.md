# Open questions — 638dab

Assumptions taken headless; each is reversible inside `ThemeChoice.resolve`.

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

3. **Unknown-name notice copy** changes "keeping <theme>" to "using Loopflow
   Dark/Light" since nothing is kept. Authorship of the original sentence was
   not checked; if it is written copy to preserve, say so and only the
   clause changes.

4. **Mobile stays silent about problems.** The README already sends people to
   Desktop's Appearance pane. `Resolved.problems` makes a Mobile notice cheap
   later, but none is designed here.
