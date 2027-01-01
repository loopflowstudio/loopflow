# Open questions (e4fdfa)

Assumptions taken in `plan.md`; each is a string change and reversible.

1. **The word changes too: `Ready to complete` → `Completion queued`.** The
   brief quotes the sentence; the title says "Ready to complete copy". Taken
   as both, because the word makes the same false claim on sidebar rows.
   Alternative: keep the word, change only the sentence (drops the edits to
   `docs/surfaces.md`, `docs/work.md`, and the word assertions).
   Other words considered: `Completing` (false when a request is stuck),
   `Completion pending` (no better than queued).
2. **`<label> will complete when PR #<n> merges` keeps its label.** It repeats
   the Work under the Desktop title just as the settlement error did. Left
   alone because the same string is the `lf work complete` reply and the
   Notice, which need the label, and ~15 tests and docs pin it. Dropping it
   from the wire sentence only would make the row and the Notice differ.
3. **The queued sentence still offers the command** (`Finish now: lf work
   complete <label>`). Alternative: `Completion is queued.` alone. Kept
   because a request left behind by an interrupted settlement has no other
   way forward a person can see. On a parent with open children the command
   will ask for a `--children` choice.
4. **`LOO-12: Could not complete: …` has two colons in `lf ready`.** Accepted
   for one print path with no special case. Alternative wording without the
   lead-in (`<error>. Retry: …`) reads badly alone in a notification.
5. **Parent with open children loses its queued request silently at merge**
   (`CompletionSettlement::WaitingForChildren`). Behaviour, not copy; not
   filed.
6. The Mobile Waiting test passes a failed sentence through the list and detail.
   Use the LOO-2 settlement error there to exercise the updated copy. Desktop
   and Rust retain the closed-PR case.
