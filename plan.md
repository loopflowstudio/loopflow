# One page, one queue — 43f204

Flow: `desktop`. Indivisible change, one PR, Swift only (no storage, wire, or Rust changes).

## Problem

A Session bound to Work T runs in a Workspace bound to Work U and shows a page
(`lf page show .lf/scratch/x.html`). On Desktop today:

- The Chat card's choices land in T's queue (`model.review = reviewQueues[key.task]`).
- **Open full page** opens Review under U, whose reader writes U's queue (`reviewQueues[pageOwner]`).

Pick "Two viewers" in the card, open the full page: the radio is empty. Answer
there too and two different conversations each get half an answer.

## Observations (verified in code)

- `WorkTreeProjection.pageOwner(_:asking:)` (`swift/LoopflowMac/Work/WorkCompanionStore.swift:30`)
  already names one owner: the Workspace's Work, else the asking Work. Chat uses
  it only as a gate (`WorkSessionDeckView.swift:709`), then ignores its answer
  and writes the Session's queue.
- Review already has the foreign-owner case: a descendant's page under a parent
  Work writes the descendant's queue and shows
  `1 note goes with your next message in <title>` + **Open**
  (`PageReader.withQueuedNotes`, `swift/Loopflow/Views/QueuedNotesLine.swift:5`).
- The browser host agrees with Workspace-first: `lf page build` stamps the Work
  from the checkout's context with no Session selector
  (`rust/loopflow/src/lf/commands/page/build.rs:266`, `resolve_work_stamp`), and
  the dock steers that Work. A Session bound after launch does not change it.
- Mobile cannot express the split: Chat is keyed by Work, reads the page through
  that Work, and opens it in that Work's own Workspace
  (`swift/LoopflowiOS/WorkPanelsView.swift:567`). No Mobile behavior changes.
- Three optionals must agree for a card to show controls today: `actions.readPage`,
  `actions.openPage`, and `model.review`. The third is why an unbound Session in
  a bound Workspace gets a bare path even though the page has an owner.

## Design

**The page's owner owns the queue on every surface.** The Chat card writes
`reviewQueues[pageOwner(files, asking: key.task)]` — the same queue the full
page writes. When that owner is not the Session's own Work, the card says where
the answer goes, with the sentence and button Review already uses for a
descendant's page.

What a person sees, by binding:

| Session | Workspace | Card choices queue to | Under the card once a note is queued |
|---|---|---|---|
| T | unbound | T | nothing (rides this Chat's next message, as today) |
| T | U | **U** (was T) | `1 note goes with your next message in <U title>` · **Open** |
| unbound | U | **U** (was: bare path, no choices) | same line · **Open** |
| unbound | unbound | no card | — |

**Open** navigates to `.work(owner)`, the same destination as the Review footer.
**Open full page** is unchanged and now shows the card's selections.

The unbound-Session row is not asked for by the brief; it falls out of dropping
the `model.review != nil` precondition. See questions.md §2.

### Data structure

One type replaces the `readPage` / `openPage` pair and the card's borrowed
`model.review`:

```swift
// swift/Loopflow/Views/Chat/SessionChatView.swift
public struct ChatPages {
    public struct Elsewhere { let title: String; let open: () -> Void }
    let comments: ReviewComments                                  // the page owner's queue
    let read: (String, UInt64) async throws -> TaskFileSnapshot
    let open: (String) -> Void                                    // Open full page
    let elsewhere: Elsewhere?                                     // nil when this Chat's own messages carry the queue
}

public struct SessionChatActions { …; public let pages: ChatPages?; … }
struct ChatPageCard: View { let path: String; let pages: ChatPages }
```

`ChatPageCard.comments` stops being optional; the "bare path" body remains only
for a page that cannot be read or has no controls.

### Key functions

- `WorkSessionDeckView.chatActions` — resolve `owner = projection.pageOwner(files, asking: key.task)`
  once; build `ChatPages(comments: deck.transcripts.reviewQueues[owner], read:, open:,
  elsewhere: owner == key.task ? nil : .init(title: projection.title(for: .work(owner)),
  open: { window.navigate(to: .init(place: .work(owner))) }))`. `pageFiles` goes away.
- `ChatPageCard.body` — after the controls, when `pages.elsewhere` is set:
  `QueuedNotesLine(title: "Open", message: { QueuedNotesLine.sentence(count: comments.queued(onPage: path), destination: elsewhere.title) }, action: elsewhere.open)`.
  It renders nothing at zero notes.
- `SessionChatView.pageCard` — `actions.pages.map { pages in { ChatPageCard(path: $0, pages: pages) } }`.
- `SessionChatContainerView` (Mobile) — builds `ChatPages(comments: feed.reviewQueues[work.id], …, elsewhere: nil)`.

`SessionChatModel.review` stays the Session's own queue for the composer and
turn-diff notes. Only pages leave it.

### Failure and recovery

- Owner's queue is shared by every window; a note queued from the card survives
  closing the Chat and shows in U's Review row count and U's composers.
- Rebuilding the page clears stale choices through the existing
  `pageReady(path:buildID:)` on the owner's queue — one queue, one reset.
- Workspace binding changes while Chat is open: `chatActions` recomputes on
  render, so the next render uses the new owner. Notes already queued stay in
  the old owner's queue (same as Review today).

## Demo

Headless: a cross-bound fixture Session's Chat card; press **Two viewers**; the
footer reads `1 note goes with your next message in <U title>`; press
**Open full page**; the WebKit page reports the same selection.

## Visual Intent

- **Chrome budget.** No new chrome. One conditional metadata line inside the
  existing card, absent until a note is queued and absent whenever the Session's
  Work owns the page. Nothing folded.
- **Hierarchy.** Card order stays filename + **Open full page** › control label ›
  options › footer. The footer is `MetaText` + one quiet button, below the
  options, so it reads as consequence, not as a control competing with them.
- **Surfaces and themes.** Reuse `QueuedNotesLine` (`MetaText`,
  `LoopflowButtonStyle(.quiet)`) unchanged; no card, border, pill, or tint added.
- **Visual verification.** New offscreen scene `work-cross-bound-session-page`
  (card with a selected choice and the footer), plus the existing
  `work-bound-session-unbound-workspace` (must show no footer). Inspect both in
  Loopflow Dark, Loopflow Light, and Terracotta.

## Verify

```bash
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkCompanionTests|ChatPageCardTests'
uv run python scripts/loopflow-dev.py screenshots
```

Expected:

- Cross-bound test: selecting through `actions.pages.comments` gives
  `reviewQueues[owner].queued(onPage: path) == 1`, `reviewQueues[task].items.isEmpty`,
  `pages.elsewhere?.title` is U's title, and after `open(path)` the reader's
  queue holds that same note. This fails on `main`.
- Binding matrix (`WorkCompanionTests.swift:192`): `chat.pages != nil` iff Session
  or Workspace is bound; `pages.elsewhere == nil` iff the Session's Work is the owner.
- `uv run python scripts/test_ios.py` still compiles and passes `SessionChatTests`
  (constructor change only).

## Delete — do not maintain

- `SessionChatActions.readPage` and `.openPage`, their init parameters, and the
  Mobile container's two stored properties → `pages`.
- `ChatPageCard.comments: ReviewComments?` and its `guard let comments` paths.
- `pageFiles` in `chatActions`.
- The name and split assertion of
  `crossBoundChatOpensTheWorkspaceOwnersPageAndForksOnTheSessionMachine`; the
  fork-on-Session-Machine half must survive.
- `docs/surfaces.md:845-851`: the sentences "Choices stay in sync when Chat and
  Review share the same Work" and "An unbound Session shows just a clickable
  path in a bound Workspace". Replace with the rule and the footer.

Must survive: `model.review` as the composer and turn-diff queue; `pageOwner`;
Workspace-first link routing; Review's `linkedOwner` isolation.

## Slices (riskiest first)

1. `ChatPages` type, card reads it, Desktop wiring, cross-bound test red → green.
2. Footer line in the card; binding-matrix test.
3. Mobile container and snapshot-harness constructors; iOS suite.
4. New offscreen scene, three-theme inspection, docs paragraph.

Placement: child of LOO-1270, as filed. No follow-up is required by this design.
