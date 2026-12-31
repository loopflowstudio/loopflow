# Open questions — 84454f

Assumptions taken headless; each is reversible.

1. **Session-keyed, not repository-keyed.** The brief allows either. Taken:
   Session. A repository-keyed read would serve any commit pair in the store
   and could not tell an expired capture from a wrong one.

2. **Name `session.turn_patch`.** `session.turn_diff` differs from the
   existing `session.turn_diffs` by one letter. Swift already calls the value
   `TurnPatch`.

3. **Every card uses the new read, live checkout or not.** This drops
   `workspace.diff` as the card's source instead of adding a fallback. It also
   makes the patch exclude `.lf`, matching the card's counts; today the two can
   disagree.

4. **Fork is in scope (slice 4).** Once cards expand after cleanup, the Fork
   button shows and would fail on the missing `cwd`. Alternative: leave
   `turn_fork` alone and hide Fork when no checkout resolves.

5. **Retention stays 64 captures / 14 days.** "Historical" therefore means two
   weeks. Lengthening it is a disk question nobody has measured (7,821 refs in
   the main repository today).

6. **Rental give-back still discards captures.** A Session that ran on a
   returned rental has no cards to expand. Bringing its turn refs home is
   separate work, not filed.

7. **Protocol bump to 68 for an added read.** Follows the exact-match
   convention of 66 and 67. If added operations no longer need a bump, drop it
   and the release note.
