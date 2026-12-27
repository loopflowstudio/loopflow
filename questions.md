# Open questions — aa151f

Assumptions taken headless; each is reversible.

1. **Excerpt check widens the brief.** The brief says pass `sentLineNotes` to Changes. The plan also stops tinting a note (pinned or sent) once the lines under its range differ from what it was written about, because Work changes compare against a mutable "working tree" and a blind union would tint unrelated lines after the agent edits. Side effect: a pinned note whose lines were edited loses its tint in Changes (it still sends, marked "lines since changed"). If the literal union is wanted instead, drop the `excerpt == anchor` guard — one line.

2. **Which Sessions count.** Assumed: every open transcript of the Work, across windows, since pinned notes are per Work and any of its Sessions can send them. Alternative: only the focused Session's.

3. **No note text in Changes.** Chat shows the sent note's text and time under the range; Changes shows tint only, matching how it treats pinned notes. Unasked, so left out.

4. **Lone-`}` detach in `ReviewComment.anchored(in:)`** (see plan follow-ups) was read from code, not reproduced. Worth a Task if confirmed.
