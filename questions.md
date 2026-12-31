# Open questions — 84454f

Assumptions taken headless; each is reversible.

1. **Session-keyed, not repository-keyed.** The brief allows either. Taken:
   Session. A repository-keyed read would serve any commit pair in the store
   and could not tell an expired capture from a wrong one.

2. **Name `session.turn_patch`, one-shot (`answer(...)`).** `session.turn_diff`
   differs from `session.turn_diffs` by one letter; Swift already calls the
   value `TurnPatch`. Marked `answer(...)` (`x-subscribable: false`, matching
   `work.review.page` / `work.review.pr` / `work.completion`) because two commit
   OIDs are immutable.

3. **Every card uses `session.turn_patch`, live checkout or not.** Drops
   `workspace.diff` as the card's source instead of adding a fallback, deletes
   Mobile's `turnCheckout` / `SessionChatContainerView.checkout` /
   `TaskSession.checkout` plumbing, and makes the patch exclude `.lf` to match
   the card's counts.

4. **Fork is in scope (pass 3), reading retained captures directly.** Once
   cards expand after cleanup, Fork appears and would fail on the missing `cwd`.
   Looking up `after_oid` directly in `checkout_captures` + `pairs` also avoids
   `session_turn_diffs`'s transcript join and 32 KiB cap. Alternative: leave
   `turn_fork` alone and hide Fork when no checkout resolves.

5. **Retention stays 64 captures / 14 days.** "Historical" therefore means two
   weeks. Lengthening it is a disk question nobody has measured (7,821 refs in
   the main repository today).

6. **Rental give-back still discards captures.** A Session that ran on a
   returned rental has no cards to expand. Bringing its turn refs home is
   separate work, not filed.

7. **Protocol bump to 68 for an added read.** Follows the exact-match
   convention of 66 and 67 (`REVISION` and `MIN_REVISION` together).

8. **One absence answer for an unservable pair (concept review).** Expired,
   pruned, foreign, and repository-folder-gone all return the same `not_found`
   ("not kept on this Machine"). With no repository `session.turn_diffs` yields
   no expandable card, so the separate "repository is not on this Machine"
   answer had no reachable caller. Unknown Session stays its own answer.
   Alternative: restore the third row if a stale client turns up showing the
   wrong sentence.

9. **`workspace.diff` keeps accepting turn OIDs.** Desktop's "Open in Changes"
   for a turn still reads `workspace.changes` / `workspace.diff` with
   `before_oid` / `after_oid`; the doc sentence and the `served_reads` call
   stay. Alternative: move Changes-for-a-turn onto a Session read too, which
   needs a per-file Session patch and a file inventory — separate work.

10. **Match the full interval while searching.** Checking the start only after
    selecting an end could reject a second interval sharing that end commit.
    Fork still supplies just the end. The socket test covers both operations
    against the same removed checkout so they cannot diverge on the fixture.

11. **Reuse the Desktop unbound patch scene for a Session with no checkout.**
    The adjacent Changes scene still exercises a live unbound Workspace. Mobile
    removes the fixture Work’s checkout before expanding. These screens use
    fixture data, with real Git removal and Fork covered by the socket demo.

12. **Keep one pairing rule in `pairs`.** Patch matches both IDs directly.
    Fork carries the verified End commit and its parent in `ForkPoint` so
    restore checks the same HEAD used to place the child. Removed the Swift
    `SessionWorkspace.address` convenience property after its last call site
    went away. The required nullable `id` stays on the wire.
