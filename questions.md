# Open questions — 1c4698

Design ran headless. §1 is a real choice; the rest are assumptions taken, each
reversible.

1. **Build the keystone now, or the answer source first?** Measured on this
   Machine: 0 of 1,171 controls on 328 kept pages have a matching recorded
   reply; the 14 steers that ever carried one are from Nov 28 – Dec 4. Decisions
   now arrive as prose comments (d4dd19: `Accepted 1a (…) and 2a (…)`), which
   exact matching cannot read. The plan proceeds with the keystone as briefed,
   because the stamp shape and rendering are needed by any source. If it should
   not ship until it shows something on real pages, the first follow-up in
   `plan.md` (record prose decisions in the page's reply form) becomes the
   keystone and this becomes its second slice.

2. **No time window.** A reply applies whenever the kept build has a control
   with the same reply prefix and that option. A page rebuilt after the reply
   keeps its answer. The cost: a page that re-asks an identical question in a
   later round shows the earlier answer until a new one is sent. Alternative:
   only replies newer than the page file's mtime, which drops answers whenever
   the agent rebuilds after being answered.

3. **Any author counts.** A reply from a Session standing in is shown the same
   as a person's. The kept page does not say who answered or when. Alternative:
   carry `at` and author in each answer and print one line under the control.

4. **Unanswered stays silent.** A control with no recorded answer gets no "no
   answer recorded" line. A pasted terminal reply is recorded nowhere, so
   silence means "not recorded", not "not answered"; the docs say so.

5. **Question answers may over-capture.** A Desktop reply is the page items
   followed by whatever was typed after them in the same message, so a question
   in last position takes that prose to the end of the line as its answer.
   Choices and multiselects are not affected.

6. **A second SQLite connection inside retention.** `retain_from_checkout`
   reads replies by database path (WAL, unmigrated open, as `prune` already
   reads Workspaces) rather than threading the store through four call sites.
   If a caller is found holding a write transaction at that point, pass the
   texts in from that caller instead.

7. **A question's answer replaces its box** with a paragraph, because a
   disabled two-row textarea clips long answers and cannot scroll in WebKit.
