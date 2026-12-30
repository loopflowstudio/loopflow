# Decisions & open questions — 43f204

Direction quoted from the brief: "Unify ChatPageCard and full-page review queues
on one Work owner so one page always writes to one queue."

The f992fe ship review left the direction open: "Decide whether Chat should be
Session-first (requiring WorkReviewView to accept a foreign bound Workspace) or
route card choices to the page's owner Work so one page always shares one queue."

## 1. Which Work owns the queue (chose: the page's owner; tension left open)

Chosen: the card writes the page owner's queue (Workspace's Work first), and
says so with the existing `… in <title>` · **Open** line.

Why: a page file has one Workspace and so one derivable owner, but no recorded
asker. Review lists it under U, the browser dock steers the checkout's Work, and
`pageOwner` already answers U. Only an owner-keyed rule can make "one page, one
queue" literally true; any asker-keyed rule leaves the Review-list route writing
a second queue.

The cost, not resolved: the Session that showed the page is the one waiting, and
its own Chat no longer carries the answer. The person is told and is one click
from U, but the reply reaches U's conversation, not the asking Session.

Passed over:

- **Session-first** (full page opened from Chat writes T). Needs Review under T
  to read a Workspace bound to U, which `linkedOwner` blocks on purpose, and the
  restored `.page` target would have to remember its asker. The same page from
  U's Review list would still write U.
- **The Chat's whole queue follows the checkout** (`model.review` becomes the
  page owner's queue, so the asking Session's next message carries the answer
  and the turn-diff notes). Best delivery, widest change: `model.review` is fixed
  when the transcript store opens, T's **Steer** would then drain a different
  queue than T's Session Chat, and it changes line-note routing nobody asked
  about. Worth a look if the footer proves to be a dead end in practice.

## 2. Unbound Session in a bound Workspace gains inline choices (assumed yes)

Dropping the `model.review != nil` precondition gives this Chat the same card
as everyone else, queued to U with the footer. Docs currently promise "just a
clickable path". Assumed the simpler rule wins. To keep the old behavior, gate
`pages` on `key.task != nil` — one line, but it reintroduces the precondition.

## 3. TUI Insert uses a third rule (observed, not touched)

`WorkSessionDeckView.swift:536` offers `window.reviewComments(for: selection)`:
the canvas's Work, not the Session's. On the Workspace row for U, a T-bound
Session's **TUI** already offers U's queue while its **Chat** composer offers
T's. After this change that means a card answer can be inserted into the asking
Session from TUI on that canvas but not sent from its Chat. Not in the brief;
it is the same question as the third option in §1.

## 4. Not verified

`explain_context` precedence was read only as far as `source = "checkout"` with
no Session selector. If the page stamp can resolve to a Session-bound Work some
other way, the "browser agrees" observation in the plan weakens; the design does
not depend on it.
