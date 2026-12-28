# Open questions — 7f137d

Each has a default taken in plan.md; all are reversible.

1. **Clearing a sent tint.** One rule: a tint lasts as long as its receipt stands. Chat
   **Dismiss** and a Steer's **Take it back** clear it; Insert has no receipt, so its tint
   lasts until relaunch or until the lines are rewritten. Default: accept that. Alternative: a
   "Clear sent notes" control in Changes — new chrome, not added without a call for it.
2. **Marked screenshots from the Steer field.** A Work Steer can reach Sessions in several
   checkouts and Machines, and there is no one checkout to save images in. Default: refuse
   the whole send with the existing "Marked images need a Session checkout." and keep the
   queue. Alternative: save into the Work's single local checkout when every reached Session
   is local.
3. **Wording.** `Inserted HH:MM` under a line pasted into a terminal, beside Chat's
   `Sent HH:MM`. Assumed; not quoted direction.
4. **Sent state is now per window** (it follows the queue) rather than shared through the
   process-wide transcript registry. Assumed acceptable since the pending queue already is.
5. **Steer-field unconfirmed sends** drop their tint permanently (the Work composer has no
   later reconciliation, unlike Chat). Assumed consistent with "unconfirmed leaves no tint".
6. **Queued-note count when no live Session is reachable (`canSend == false`).** Default:
   still show the quiet `MetaText` count line above the Steer input while the send button
   stays disabled (matching TUI/Review, where queued notes remain visible while the action
   is disabled). Alternative: hide the count line whenever `!canSend`.
7. **Chat cards show every sent note of the Work**, not only notes sent from that Chat, so
   Session A's card can say `Sent 10:02` for a note Session B received. Default: accept; the
   label describes the note. Alternative: record the receiving Session on the delivery and
   filter each card to its own Session.
8. **A taken-back Steer does not return its notes to the queue** (typed Steer text is not
   restored today either). Default: the delivery is forgotten and the notes are gone.
9. **Draft during a Steer send.** Stage notes through WorkComposer.stage before the request.
   The disabled field shows the full message while waiting, so a refused send naturally
   leaves the notes and later drops in order. The existing byte limit applies to that draft
   even when a drop arrives mid-send.
10. **Chat queue ownership.** Keep the weak window link on each submission alongside its request ID. Queue equality is identity, so windows with identical notes remain distinct. The queue still owns all delivery data.
