# Keep an open linked Review page through a link drop on Mobile

Task 5e2ca1. Follow-up from 62c95d (PR #2353) ship-review c1, choice 1a.
Indivisible change, one PR, `mobile` flow. Roughly 40 lines of Swift plus tests.

## Direction (quoted from the Task brief)

> keep the already-resolved owner in MobileReviewView while an in-page linked
> Review reader stays open so a brief link drop does not replace it with This
> page is no longer available or lose scroll position, while leaving new
> reviewOwner lookups live-only.

## What a person sees

Today: open **Companion → Review**, open a page, tap a link to a sibling
compiled page, scroll down. The link to the Mac blips. The page is replaced by
"This page is no longer available". When the link returns the page comes back
at the top.

After: the linked page stays where it was scrolled, exactly as a page opened
from the list already does. The existing "Review unavailable on …" callout
says the link is down. Following a *new* page link while the link is down
still says the page is unavailable, because nothing has ever confirmed which
Work owns it.

The rule in plain words: **an open linked page behaves like a listed page
during a link drop.**

## Observations (read from code at 036a6ef5a5)

- `MobileReviewView.detail` (`swift/LoopflowiOS/MobileReviewView.swift:130`)
  resolves the owner as `listed?.work ?? feed.tree?.reviewOwner(of:in:)` on
  every render. The owner gates the whole reader branch.
- Listed pages survive a drop: `ReviewContents.apply` ignores a window with no
  answer, so `review.pages` and therefore `listed` stay.
- Linked pages (reached through `openLink` → `target = .page(…)`, never in
  `review.pages`) depend on `reviewOwner` alone. `TaskFeed.tree` returns
  `cached` while the link is down, `cached` has no live placements, so
  `reviewOwner` returns nil (pinned by
  `testWorkAndReviewWaitForAReadingOnTheNewLinkEvenWhenNothingChanged`).
- nil flips the `if let owner` branch, which destroys `PageReader` and its
  web view. That is the scroll loss; the reader rebuilt on reconnect starts
  from `.loading`.
- The owner is not needed to read the page (`query.workspaceFile(address…)`).
  It picks the note queue (`feed.reviewQueues[owner]`), the queued-notes line,
  and its title. `feed.workTitle` and `row.workspace` read cached placements,
  so both hold through a drop.
- `PageReader` already keeps its last html when a reload fails
  (`Reading.failed` keeps `value`; `ReadingView` renders content under an
  inline callout). Once the branch stops flipping, nothing else tears down.
- nil from `reviewOwner` is ambiguous today: "this Machine has no live reading"
  and "a live reading says the Workspace ended or left this scope" look the
  same. `feed.liveMachines.contains(machine)` separates them.

## What to build

One small wrapper view in `MobileReviewView.swift` that owns the hold, placed
under the existing `.id(pageID)` so the held owner lives and dies with the
reader. No timer, no cache keyed by page, nothing in `TaskFeed` or
`MobileWorkTree`.

```swift
/// Keeps the Work a page last resolved to while its reader stays open.
struct ReviewPageOwner<Reader: View>: View {
    let resolved: WorkId?        // listed?.work ?? tree.reviewOwner(…), as today
    let confirmed: Bool          // the page's Machine is live, so nil means gone
    @ViewBuilder let reader: (WorkId) -> Reader
    @State private var held: WorkId?

    static func owner(resolved: WorkId?, held: WorkId?, confirmed: Bool) -> WorkId? {
        resolved ?? (confirmed ? nil : held)
    }

    var body: some View {
        Group {
            if let owner = Self.owner(resolved: resolved, held: held, confirmed: confirmed) {
                reader(owner)
            } else {
                StateView("This page is no longer available")
            }
        }
        .onChange(of: resolved, initial: true) { if let resolved { held = resolved } }
    }
}
```

`detail(_:)` keeps the `address` and `isCompiledPath` guard, then builds
`ReviewPageOwner(resolved:confirmed:) { owner in …existing PageReader… }.id(pageID)`
with `confirmed: feed.liveMachines.contains(machine)`. The `.id(pageID)` moves
from the reader to the wrapper.

Why each property holds:

- **Brief drop keeps the page.** `resolved` goes nil and `confirmed` goes
  false in the same render; `held` was recorded while live; the `if let`
  branch does not flip, so `PageReader` keeps its state and scroll.
- **New lookups stay live-only.** A different page is a different `pageID`,
  so it gets fresh `@State` with `held == nil`. There is no way to reach
  another page's held owner.
- **A live "gone" still wins.** With the Machine live, nil shows "no longer
  available" as today. The hold bridges only readings the phone cannot confirm.
- **Owner changes are followed.** When a live reading resolves a different
  Work, `resolved` wins and `held` updates.
- **`reviewOwner` and `cached` are untouched.** #2353's one-freshness-owner
  rule stands; `cached.reviewOwner == nil` tests stay as written.

The same wrapper also covers a listed page that drops out of `review.pages`
while its Machine is not live. That is the same rule, not a second feature.

## Demo

Simulator, paired to the Dev Mac: open a Work's **Companion → Review**, open a
page, tap a link to a sibling `.html` page, scroll halfway. Stop the server
(or toggle airplane mode) for a few seconds. The page stays at the same scroll
position under "Review unavailable on …". Restore the link: callout clears,
page still in place.

## How to verify (headless)

```bash
uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests
```

1. Pure rule, table test on `ReviewPageOwner.owner(resolved:held:confirmed:)`:
   resolved wins; unconfirmed nil returns held; confirmed nil returns nil;
   no held and nil returns nil.
2. Hosted test next to `testRepositoryReviewOpensTheWorkWithItsQueuedNote`
   (HeldServer, `study.html` on the fixture Task, target built with the
   explicit Workspace so `reviewOwner` supplies the owner): host
   `MobileReviewView`, wait for the reader, call
   `feed.pendingChanges.linkLost()`, assert the hosted tree still contains
   the page's `MobileReviewPage` and not "This page is no longer available",
   and that the web view instance is the same object before and after (the
   real scroll-loss guard). Then, with the link still lost, a fresh
   `MobileReviewView` on the same target shows "This page is no longer
   available" (new lookups live-only).
   If `study.html` turns out to be listed in the hosted fixture, add an
   unlisted compiled page to HeldServer's Workspace files rather than
   weakening the assertion.
3. Existing `detail(target).inspect()` tests pass unchanged: un-hosted,
   `resolved` alone decides.

Expected: all green; test 2 fails on `main` at the `linkLost()` assertion.

## Constraints

- No change to `MobileWorkTree.reviewOwner`, `cached`, or `TaskFeed.tree`.
- No new copy. No new control. Compose from `StateView` only.
- No held state outside the reader's lifetime.

## Delete — do not maintain

Nothing earlier attempted this. The inline `else { StateView("This page is no
longer available") }` in `detail` for a missing owner moves into the wrapper;
the outer one remains only for a missing address or non-compiled path. Do not
leave both paths rendering the owner-missing case.

## Slices

1. Wrapper + pure rule + table test.
2. Wire into `detail`, hosted link-drop test (riskiest: proving the web view
   instance survives).
3. One sentence in `docs/surfaces.md` under **Read while disconnected**: an
   open Review page stays readable; new page links wait for the link.
4. Simulator captures across Loopflow Light, Loopflow Dark, Terracotta.

## Visual Intent

- **Chrome budget.** Adds none, removes none. The held page sits under the
  existing "Review unavailable on …" `InlineCallout` and the Back row.
- **Hierarchy.** The page content dominates, unchanged. The only visible
  difference is that the empty state no longer replaces it during a drop.
- **Surfaces and themes.** Reuses `StateView`, `InlineCallout`, `PageReader`,
  `MobileReviewPage`. No color, no new surface level.
- **Visual verification.** Simulator captures of a linked page while
  disconnected and after reconnect, in Loopflow Light, Loopflow Dark, and
  Terracotta, inspected before publishing. Check whether the page-level
  "Page unavailable" callout stacks under the Review-level one (see
  questions).

## Follow-ups (not filed)

- Loopflow Desktop resolves linked owners from `store.projection`
  (`WorkReviewView.linkedOwner`); whether a link drop there shows the same
  flash is unchecked.
