# Open questions — 1c12d3

Each has an assumption the plan already takes; all are reversible.

1. **Where the direction came from.** The 168299 ship-review comment records
   "Q1 -> 1a (filed follow-up 1c12d3 to anchor Work ID matching to leading
   characters)" as "acted in Jack stead". The anchoring rule has not been
   confirmed first-hand.

2. **Shortest term that searches IDs.** Assumed: none. `a` matches every ID
   whose key begins with `a` (about 1 in 16) instead of today's nearly all. A
   floor of 3 or 4 characters would quiet one- and two-letter title searches
   further, but rows would appear only once the floor is reached.

3. **Tracker identifiers.** Assumed: still match anywhere (`913` finds
   `LOO-913`, `12` finds `LOO-120`), for tracker-linked Work only. The brief
   names Work IDs only.

4. **The kind prefix is not searchable.** Concept review changed this: the
   earlier plan let `task_` (and so `task`, `ta`, `t`) match every `task_` ID,
   284 of 309 open rows for `task`. Now a term matches the ID with `repo_`,
   `proj_`, `task_` removed, and a kind or `lf-` spelled in front of the term is
   dropped without being compared, so `task_301` also finds `repo_301…`. An
   opaque historical ID such as `deep_target_99` matches from its first
   character; the live store has none.

5. **Ranking in ⌘K.** Assumed: unchanged, only an exact full ID or tracker
   identifier leads. Now that an ID match is rare and deliberate, a leading-ID
   match (`1c12d3`) could lead as well. Separate change.

6. **`lf-<hex>` spelling.** Concept review changed this: `lf-1c12d3` works in
   `lf work ls` and in Desktop search alike, because `lf-` is dropped from the
   term like a kind prefix (the spelling `lf work show` already accepts). `lf`
   and `lf-` alone match no ID. Desktop never prints `lf-`; accepting it there
   costs nothing and keeps one fixture for both engines.

7. **Scope of normalization.** Keep the optional search spellings local to
   search. Task label creation and shortening retain the released behavior,
   since they also run on stored IDs outside search.

8. **CI repair scope.** The move-back test should check whether the source Run
   carrier exited. The stored PID can remain until exit bookkeeping settles,
   so use OS process identity evidence, as the adjacent recovery test does.
