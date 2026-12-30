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
clickable path", and `WorkDesktopNavigationTests.unboundChatOpensAReportedPageWithoutACommentQueue`
plus `OffscreenSnapshotHarnessTests` (`.unboundSessionBrief`) currently assert
the bare path. Assumed the simpler rule wins and updated both in the plan. To
keep the old behavior, gate `pages` on `key.task != nil` — one line, but it
reintroduces the precondition.

## 3. TUI Insert uses a third rule (observed, not touched)

`WorkSessionDeckView.swift:536` offers `window.reviewComments(for: selection)`:
the canvas's Work, not the Session's. On the Workspace row for U, a T-bound
Session's **TUI** already offers U's queue while its **Chat** composer offers
T's. After this change that means a card answer can be inserted into the asking
Session from TUI on that canvas but not sent from its Chat. Not in the brief;
it is the same question as the third option in §1.

## 4. Browser-host stamp precedence (verified)

Checked `rust/loopflow/src/lf/commands/page/build.rs:266` (`resolve_work_stamp`)
→ `rust/loopflow-execution/src/ops/context.rs:224-228` (`explain_context`) →
`rust/loopflow-execution/src/ops/run.rs:297-316` (`select_execution_work`):
`select_execution_work` resolves the checkout's bound Work first and falls back
to `WORK_DECLARATION_ENV` (`LF_WORK`) only when the checkout is unbound. This
matches `WorkTreeProjection.pageOwner(_:asking:)` 1:1.

## 5. Focused verification

The screenshot command has no scene selector. Limit the capture arguments locally to the three planned scenes for this run, then restore the full list. Use the iOS runner's documented `-only-testing:LoopflowiOSTests/SessionChatTests/testPageCardQuestionFieldUsesProseTyping` selector because it forwards arguments to xcodebuild. Keep the public ChatPages initializers and module-internal stored properties consistent with SessionChatActions.

## 6. Canvas and history

WorkVisitLog.record updates the current target in place when the canvas is unchanged. Opening a page from the Work row stays on the same Work. Only step back to test the Workspace link when opening the card actually changed canvases.

## 7. Compression

Treat the destination as an optional title and Open action, following the named tuples in SessionChatActions. Only Desktop supplies one when the page and Session have different owners. The queue remains required even when there’s no footer.
