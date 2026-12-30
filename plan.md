# One page, one queue — 43f204

Flow: `desktop`. Indivisible change, one PR, Swift + docs only (no storage, wire, or Rust changes).

## Outcome & demo

When a Session bound to Work T runs inside a Workspace bound to Work U and displays a compiled Review page (`lf page build` / `lf page show`), inline `ChatPageCard` choices and **Companion → Review** both write to the page owner's queue (`reviewQueues[pageOwner]`, which is U). When that owner is not the Session's own Work, the card tells the person where queued notes will go using the same `QueuedNotesLine` footer Review already renders (`1 note goes with your next message in <U title>` · **Open**).

**Headless acceptance demo:** mount a cross-bound fixture Session's Chat (Session bound to Work T, Workspace bound to Work U) with `CompanionFixture.pageTranscript`; press **Two viewers**; verify `reviewQueues[U].queued(onPage: path) == 1`, `reviewQueues[T].items.isEmpty`, and the card shows `1 note goes with your next message in <U title>` with an **Open** button; press **Open full page** and mount `WorkDetailView`; verify the WebKit page's `ready` handshake reports `choices.test.value == "viewers"`.

## Implementation

Passes 1–3 shipped locally in `e011651af7`. ChatPages carries the page owner’s queue on Desktop and Mobile. Cross-bound and unbound Sessions in a bound Workspace show the destination once a note is queued. The composer and turn diffs stay with the Session.

## Verification

- 20 focused Desktop tests passed, including design discipline and ratchet, the binding matrix, navigation, and WebKit restoration. The final expanded `boundChatReviewsAnUnboundWorkspaceFromEveryPlace` also passed after restoring the screenshot harness's full argument list.
- `uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests/testPageCardQuestionFieldUsesProseTyping` passed on iOS Simulator.
- Inspected all nine wide screenshots in `.lf/scratch/screenshots/` across Loopflow Dark, Loopflow Light and Terracotta. The cross-bound scene shows Two viewers checked, the record-run destination and Open. The bound Session in an unbound Workspace and the unbound Session with zero notes show controls without a footer.
- Docs checked in `docs/surfaces.md` and `docs/view-ontology.md`. Open navigates. The next message there sends the note.

## Canvas finding

`WorkTreeProjection.SessionIndex.add` indexes a Session under its direct Work and Workspace. The Session itself is the third canvas. For an unbound Workspace all three paths restored `viewers` via the WebKit ready handshake. No ancestor Work hosts that Chat in this fixture.

## Evidence (concept review, 2026-12-30)

`lf machine state --json` on both Machines, Sessions with a Workspace: 46 same-Work or both unbound, 1 bound Session in an unbound Workspace (closed), 0 unbound Session in a bound Workspace, 0 cross-bound. A launch in a bound checkout always takes the checkout's Work (`select_execution_work`), so cross-binding needs a rebind after start. Keep the change to the rule plus the footer; add nothing for rarer cases.

## Deferred findings

For `ship-review`. None blocks the outcome.

1. **Two sender rules in one Session pane.** The card writes `reviewQueues[pageOwner]`, but the Chat composer sends `model.review` (the Session's Work) while the Steer composer and TUI **Insert** send `window.reviewComments(for: selection)` (the canvas Work, `WorkSessionDeckView.swift:536`). In a cross-bound Chat the asking Session cannot send the card's answer; from U's Workspace row in TUI it can. Alternative: the Chat's pending reply follows the checkout (questions §1, third option). Separate outcome, about a day; file only if the footer proves a dead end in use.
2. The footer’s **Open** always goes to `.work(owner)`, matching Review's footer; `WorkWindow.openLink` instead stays on the canvas when its Work includes the owner. From U's Workspace row the button leaves a canvas that already sends U's queue. Note only.
3. **Mobile reads the card's page from the Work's Workspace, not the Session's** (`WorkPanelsView.swift:567`, `client.file(work:)`). One page still writes one queue there. A T-bound Session in U's Workspace viewed under T on Mobile would read T's same-named file or show a plain link. Not shown reachable; note only.
4. `docs/surfaces.md` says the card "names the destination" for a foreign owner; the footer appears once a note is queued (per "Hide empty counts and footers"). One clause to tighten.

## Concept review (built, 2026-12-30, HEAD `cdabcf9570`)

Advance. Card and Review both write `reviewQueues[pageOwner]`; the acceptance demo is covered by `chatQueuesPageChoicesWithTheWorkspaceOwner` and `expectViewersInReview`. No review targets raised. Page: `.lf/scratch/concept-review.html`.
