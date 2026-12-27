# Open questions — aa151f

Assumptions taken headless; each is reversible.

1. **Drift rule widens the brief.** The brief says pass `sentLineNotes` to Changes. Work changes compare against a mutable "working tree", so a blind union would tint unrelated lines after the agent edits. Concept review replaced the planned excerpt guard with the existing `ReviewComment.anchored(in:)`: a note tints where its lines now sit and not at all once detached, matching the range and "lines since changed" marker in the message. If the literal union is wanted instead, paint `note.original` — one line.

2. **Which Sessions count.** Assumed: every open transcript of the Work, across windows, since pinned notes are per Work and any of its Sessions can send them. Alternative: only the focused Session's.

3. **No note text in Changes.** Chat shows the sent note's text and time under the range; Changes shows tint only, matching how it treats pinned notes. Unasked, so left out.

4. **Lone-`}` detach in `ReviewComment.anchored(in:)`** is now fixed in this Task (original position wins), because the paint rule reads it. Read from code, pinned by a new test rather than reproduced in the app. Its only production caller is `WorkChangesView.load`; the change only keeps unmoved notes attached.

5. Compression keeps the separate whole-file cleanup deferred. All in-repo consumers of line anchoring can use an optional range for the current position. Only message formatting falls back to the original range for detached notes.
