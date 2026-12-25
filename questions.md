# Open questions — 1c12d3

Each has an assumption the plan already takes; all are reversible.

1. **Where the direction came from.** The 168299 ship-review comment records
   "Q1 -> 1a (filed follow-up 1c12d3 to anchor Work ID matching to leading
   characters)" as "acted in Jack stead". The anchoring rule has not been
   confirmed first-hand.

2. **Shortest term that searches IDs.** Assumed: none. `a` matches every ID
   that begins with `a` (about 1 in 16) instead of today's nearly all. A floor
   of 3 or 4 characters would quiet one- and two-letter title searches further,
   but rows would appear only once the floor is reached.

3. **Tracker identifiers.** Assumed: still match anywhere (`913` finds
   `LOO-913`, `12` finds `LOO-120`). The brief names Work IDs only.

4. **Which prefixes are optional.** Assumed: the closed list `repo_`, `proj_`,
   `task_`. An opaque historical ID such as `deep_target_99` matches from its
   first character only. The alternative, any `word_`, would make `target`
   match it.

5. **Ranking in ⌘K.** Assumed: unchanged, only an exact full ID or tracker
   identifier leads. Now that an ID match is rare and deliberate, a leading-ID
   match (`1c12d3`) could lead as well. Separate change.

6. **`lf-<hex>` as a search term.** Assumed: keeps working in `lf work ls`
   (free, via the stored identifier tested from its start) and is not
   recognised in Desktop, which never shows that spelling.
