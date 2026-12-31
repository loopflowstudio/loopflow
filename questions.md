# Open questions — 1c4698

Kickoff ran headless. §1 is a real choice; the rest are assumptions taken (each
reversible) or resolved by code probes.

1. **Build the keystone now, or the answer source first?** Measured on this
   Machine: 0 of 1,171 controls on 328 kept pages have a matching recorded
   reply; the 14 steers that ever carried one are from Nov 28 – Dec 4. Decisions
   now arrive as prose comments (`d4dd19`: `Accepted 1a (…) and 2a (…)`), which
   exact matching cannot read. The plan proceeds with the keystone as briefed,
   because the stamp shape and rendering are needed by any source. If it should
   not ship until it shows something on real pages, a follow-up to record prose
   decisions in the page's reply form becomes the keystone and this becomes its
   second slice.
   *Concept review (plan stage):* confirmed on the page that filed this Task.
   `d4dd19`'s kept `ship-review.html` holds choice `f2` with options
   `Fix here | File Task | Drop`; its Work's only replies are two prose comments
   (`Accepted 1a (…) and 2a (…)`), so that card stays unanswered after this
   lands. "1a"/"2a" are page text, not option values, so prose parsing cannot
   close it. Recommendation taken: build the keystone here with the outcome
   scoped to control replies, and file the answer source as the next Task
   (plan `## Deferred findings` 1). Still a person's call whether this ships
   before that one exists.

2. **No time window.** A reply applies whenever the kept build has a control
   with the same reply prefix and matching option(s). A page rebuilt after the
   reply keeps its answer. Tradeoff: a page that re-asks an identical question
   in a later round shows the earlier answer until a new one is sent.
   Alternative: require reply newer than the page's mtime, which drops answers
   whenever an agent rebuilds after being answered.

3. **Any author counts.** A reply from a Session standing in renders the same as
   a person's; the kept page does not show who answered or when. Alternative:
   carry `at` and author in each answer and print a line under the control.

4. **Unanswered stays silent.** A control with no recorded answer gets no "no
   answer recorded" line. A pasted terminal reply is recorded nowhere, so
   silence means "not recorded", not "not answered"; the docs state this.

5. **Question answers and trailing text (probed).** Verified `ChatDraft.join` in
   `SessionChatModel.swift:881` puts typed Desktop prose *before* `\n\n` +
   `ReviewComment.message`, so Desktop prose does not trail a last-position
   question on the same line. A manually edited reply that appends prose on the
   same line after a question still captures to `\n` / `(N) \`` / ` [already ran:` /
   ` <!-- loopflow-` / EOF. Choices and multiselects are unaffected.

6. **Second SQLite connection inside retention (probed).** Verified all four
   `retain_from_checkout` call sites (`task/retirement.rs:273`,
   `task/delivery.rs:931`, `task/delivery.rs:1226`, `workspace.rs:2018`) run
   outside any open SQLite write transaction. `read_work_replies_at` opens
   read-only unmigrated (`open_unmigrated` + savepoint), matching
   `read_workspaces_at`.

7. **A question's answer replaces its box** with `<p class="lf-answer">` (or
   appends it when no static `textarea`/`input` exists in the HTML), because a
   disabled two-row textarea clips long answers and cannot scroll in WebKit.
   `base.css` excludes `.lf-answer` from `:has(> p, ...)` so `data-label`-only
   questions keep their heading.

8. **Duplicate `reference` ambiguity.** Skips *any* controls sharing the same
   `reference` on one page (even with different kinds/options), so a choice
   reply can never be misread as a freeform answer to a same-labeled question.

9. To check just the retained page across three themes, temporarily filter the Desktop snapshot test's Surface.all arguments locally and restore the harness after capture. The screenshots command otherwise captures every surface.

10. During compression, read the selected home's replies only when there are pages to keep. Take the snapshot under the existing destination lock so overlapping merge and prune writers read replies in publication order. Keep the stamp format and the separate unavailable and empty states.
