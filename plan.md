# One Review queue per Work for the whole app

Task b8225d. Follow-up to #2344 ship-review f1 (choice 1a). Indivisible change, one PR, `desktop` flow.

## Problem (observed at 2c9ab2734d)

- Desktop makes one `ReviewQueues` per window (`WorkSessionDeckStore.reviewQueues`, `WorkSessionDeckView.swift:23`). Chat is not per window: `SessionTranscriptRegistry` hands every window the same `SessionChatModel`, so a Chat draft typed in one window shows in the other.
- So a note pinned in window A is invisible in window B, while the Chat it will ride on is shared. Either window can send that Chat; only one drains its notes.
- #2344 papered over the mismatch: `Submission.review` is a weak link back to "the queue this submission drew from", `ReviewComments` is `Equatable` by identity only so `Submission` can stay `Equatable`, and every send path threads `including: ReviewComments?`.
- Mobile already has one queue set per pairing (`TaskFeed.reviewQueues`); it only carries the same plumbing.

## What to build

A Work has one Review queue in the app. Pin a note, mark a page, or select lines in any window and every window on that Work shows it: the Changes tint, the `ReviewList` count, the Chat annex, the Steer count line, the TUI **Insert** footer. Whichever window sends takes the notes; sent tints appear in all of them. Closing a window loses nothing. Relaunch still clears everything.

The in-progress note (selected lines plus the text being typed) lives on the same object and becomes shared too, the same way a Chat draft is.

## Demo

Open one Task in two Desktop windows (`⌘N`, navigate both to it). In window A open Changes, click a line, write a note, **Pin note**. Window B's Chat already shows the note above its composer and its Changes shows the tint. Send from B: both windows clear the pending note and both show the sent tint after the Machine confirms. Close B; A keeps the tint.

## Data structures

```swift
// Loopflow/Models/ReviewComments.swift
@MainActor public final class ReviewQueues {          // unchanged shape: [WorkId: ReviewComments]
    public subscript(work: WorkId) -> ReviewComments
}
@MainActor @Observable public final class ReviewComments { … }   // no Equatable

// LoopflowMac/SessionTranscriptStore.swift
final class SessionTranscriptRegistry {
    let reviewQueues = ReviewQueues()                 // the process-wide home
}

// Loopflow/Views/Chat/SessionChatModel.swift
public final class SessionChatModel {
    public let review: ReviewComments?                // this Session's Work queue; nil when unbound
    public init(review: ReviewComments? = nil)
    struct Submission { id, delivery, draft, state }  // no queue link
}
```

The registry already is the process-wide object every deck receives, already swaps to a private instance for a non-home directory (test isolation), and is where each model is built — so it owns the queues rather than a second singleton travelling beside it. `open(_:query:)` builds the model with `key.task.map { reviewQueues[WorkId($0)] }`.

A Chat pane's queue was the *selection's* Work; the model's queue is the *Session's* Work (`key.task`, from `projection.work(for:)`). These agree for every selection that shows a Chat: `.work(id)` lists only `states[id]` Sessions, `.session` and `.workspace` resolve through the same `sessionWork` map, and unbound Sessions have neither.

## Key functions

- `SessionChatModel.canSubmit` / `submit(delivery:attachImage:using:)` read `self.review`. `confirm`/`forget` call `review?.confirm(id)` / `review?.forget(id)`; both are already no-ops for an id with no delivery.
- Chat views read `model.review` (`ChatComposerView`, `ChatComposerInput{Mac,IOS}`, `SessionChatView` page and diff cards).
- `WorkWindow.reviewComments(for: ViewAddress.Place) -> ReviewComments?` is the one Desktop lookup for Review, Changes, the Steer count line and TUI Insert: `store.projection.workID(for:)` into `deck.transcripts.reviewQueues`.
- `WorkWindow.composer(for:)` builds `WorkComposer(selection:)`, so `submit(to:target:delivery:)` and `canSubmit(in:)` resolve the queue through that lookup at call time (a Session's Work can change when it is bound). `forgetReview` captures the queue strongly.
- Mobile: `SessionChats` owns `reviewQueues` and builds each Work-routed stream's model with its queue; `TaskFeed.reviewQueues` forwards to it. Machine-routed previews get nil.

## Constraints

- No persistence. Queues and tints still die with the process.
- No eviction. A queue now lives until quit instead of until its window closes; pending marked screenshots are the only heavy contents and leave on send.
- Steer *text* drafts stay per window (`WorkComposer`); only the notes they carry are shared.
- Two live WebViews on one review page share one page state. `TaskHTMLView` already re-applies `savedPageState` on change (`:140`), which is what makes a mark in A appear in B; it must settle, not echo.

## Delete — do not maintain

- `WorkSessionDeckStore.reviewQueues`.
- `Submission.review` and its comment; the `review:` argument when building a `Submission`.
- `ReviewComments: Equatable` and its `==`.
- `including:` on `SessionChatModel.submit`/`canSubmit` and `WorkComposer.submit`/`canSubmit`; `SessionChatActions.reviewComments`; `SessionChatView(reviewComments:)`; `SessionChatContainerView.reviewComments`; `WorkSteerInputRow.comments`; `WorkSessionPane.reviewComments`.
- `[weak comments]` in `WorkComposer`.
- Test `sharedChatKeepsEachWindowsDeliveriesSeparate` (`WorkCompanionTests.swift:494`) — it pins the behavior being removed.
- "per Work and window" in `docs/view-ontology.md:166`.

Must survive: `ReviewDelivery` routes and confirm-on-receipt, refusal returning notes to the draft, the 32 KiB and marked-screenshot refusals on Steer, re-anchoring after **Refresh changes**.

## Slices (riskiest first)

1. Registry owns the queues; decks, Review, Changes, Steer and Insert read through `WorkWindow.reviewComments(for:)`. Two-window test: pin in one `WorkWindow`, read it from a second on the same `WorkStore`.
2. Same review page open in two windows: marks made in one appear in the other and neither sync drops the other's notes or composites. Fix the bridge if it echoes.
3. `SessionChatModel(review:)`; drop `including:`, `Submission.review`, `Equatable`, `SessionChatActions.reviewComments`. Mobile `SessionChats` owns the queues.
4. `WorkComposer` drops `including:` and the weak capture.
5. Docs: `docs/view-ontology.md:166`; one sentence in `docs/surfaces.md` Changes (~`:531`) that notes show in every window on the Work.

## Verify

```bash
uv run python scripts/test.py --list   # must select swift and ios; run those two suites
grep -rn 'including: *comments\|weak var review\|ReviewQueues()' swift --include='*.swift'
```

Both suites pass (the touched files are `WorkCompanionTests`, `WorkReviewTests`, `DesktopCheckpointSteerTests`, `SessionChatModelTests`, `ChatPageCardTests`, `SessionTranscriptStoreTests`, and iOS `SessionChatTests`, `TaskFeedTests`); the grep prints only `SessionTranscriptRegistry`, `SessionChats`, and standalone `ReviewList` test fixtures. New tests: a note pinned through one window is sent by the other and tints both; `dismiss` and `resetComposer` forget the delivery on the model's own queue; a registry for a non-home directory has its own queues.

## Visual Intent

- **Chrome budget.** No chrome added, folded or removed. Composer stays in its 72–76 pt resting height; the Steer count line and Chat annex are unchanged.
- **Hierarchy.** Unchanged. The only visible difference is that an existing tint, count or annex line appears in a second window.
- **Surfaces and themes.** Existing `MetaText`, `QueuedNotesLine`, `DiffSurface` tints. No new primitive, no color change.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`; inspect the Changes sent-tint, Steer-with-queued-note and `ChatTurnDiffCard` captures in Loopflow Dark, Loopflow Light and Terracotta and confirm they match `main`. Run the two-window demo on the Dev build.
