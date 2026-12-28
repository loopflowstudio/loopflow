# One away notice on a Mobile Review page, and links that don't strand you

Task 0e585e, follow-up to 5e2ca1 (PR #2363). Indivisible change, one PR, `mobile` flow.

## Observed today (code at 0aec652011)

With a Review page open on the phone and its Machine gone:

- `MobileReviewView` draws **Review unavailable on …** / "Some pages and PR details may be missing." / **Retry** above everything, including an open page the sentence says nothing about.
- Under the back button, `ReadingView` draws **Page unavailable** / **Retry** and puts the failure in `InlineCallout`'s `machine:` slot, so `machineConnectionMessage` (or a raw `ServerError` message) is set in mono.
- When the phone's own link is down, the connection line above the panels already says **Reconnecting**, then "The Machine is away; showing what was last read" with its own **Retry**. Three statements, three Retry buttons, one fact.
- Tapping a link to another `.html` page swaps `target`. `.id(pageID)` remounts the reader with no held owner: an unlisted page shows **This page is no longer available** (not known; the Machine can't say), a listed one shows **Page unavailable** plus the transport error. Page links add no Back stop, so the page that was readable is gone.
- A page listed on a peer Machine drops out of `review.pages` once another Machine answers, so "listed" and "unlisted" behave the same for an away peer.

## What to build

A page reader says at most one thing about an away Machine, and never trades a readable page for an unreadable one.

| Situation | After |
|---|---|
| Page open, its Machine away, phone link down | The page. Nothing in the panel; the connection line is the statement. |
| Page open, a peer Machine away, link up | One callout above the page: "mini-heart is away; showing what was last read" + **Retry**. Secondary ink, no mono. |
| Tap a link to another page while that Machine is away | Stay put: same WebView, same scroll. Notice: "mini-heart is away. Open this link after it reconnects." |
| Tap a `#section` link while away | Scrolls in place, as now. |
| Open a page with nothing read yet while its Machine is away (list row, deep link, Review remounted) | **Page unavailable** / "mini-heart is away. This page opens when it reconnects." / **Retry**. Never "no longer available". |
| Machine live, read fails | Unchanged: **Page unavailable** with the Machine's verbatim error in mono. That error is the Machine speaking. |
| Machine live, owner gone | Unchanged: **This page is no longer available**. |

The **Review unavailable on …** callout stays on the list and on landed-Work detail, where missing rows and PR details are its subject. It does not draw over `.page` or `.retainedPage`.

Rejected: navigating to an away state with a way back (page links have no Back stop by design); probing the linked page before swapping (a second read path to keep honest).

## Data structures and key functions (sketch)

```swift
// swift/Loopflow/Views/PageReader.swift
/// How a page says its Machine is away. Nil while the Machine is live.
public struct PageAway: Equatable {
    public var held: String?   // above the last page read; nil when something above already says it
    public var empty: String   // in place of a page never read
}
```

- `PageReader` gains `away: PageAway? = nil`. With `away` set and a failed read: held content goes to `ReadingView` as `.available(value)`, so the WebView keeps its place in the tree and no "Page unavailable" callout draws; `away.held` draws as one `InlineCallout` sibling above it; with no content the failure sentence is `away.empty`. Reads still run, so **Retry** and a stale liveness reading recover by themselves.
- `MobileReviewView.pageAway(_ machine: String) -> PageAway?`: nil when `feed.liveMachines.contains(machine)`; `held` is nil when `feed.pendingChanges.link != .connected`. Passed to both `PageReader` call sites (live and retained pages).
- `selectPage` refuses a different `path` while `pageAway(machine) != nil` and posts the notice with key `"link"`. `fragmentChanged` (same path) is untouched.
- `ReviewPageOwner`: a nil owner with the Machine away renders the `away.empty` state; `reviewPageOwner(resolved:held:machineIsLive:)` is unchanged.

Desktop passes no `away` and keeps today's behavior.

## Delete — do not maintain

- `message: machineConnectionMessage` on the two Mobile `PageReader` calls stays only for live-Machine failures; no new mapping of transport errors to copy.
- The offline branch of the `find(text: "This page is no longer available")` assertion in `testLinkedReviewKeepsItsPlaceAcrossReconnect`, and the matching sentence in `docs/surfaces.md` (Mobile "Read while disconnected").
- Survives: `reviewPageOwner`, the held-owner test, `ReadingView` for every other caller.

## Slices (riskiest first)

1. `PageAway` in `PageReader`; prove the mounted WebView and scroll offset survive failure toggling (the #2363 regression).
2. Refuse page links while away; notice.
3. Hide the list callout over readers; away state for a nil owner.
4. `docs/surfaces.md`; screenshots.

## Verify

`uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests`

- `testLinkedReviewKeepsItsPlaceAcrossReconnect`, extended: after the disconnect the window holds neither "Review unavailable" nor "Page unavailable"; clicking a second page link leaves `window.firstView(WKWebView.self) === page`, the offset, and `selection.target` unchanged and `feed.notices.current` carries the away sentence; a fresh `review.detail(target)` finds "is away. This page opens when it reconnects."
- A hosted `PageReader` with `away.held` set and a failing `load` after one good read: one callout, content still mounted (covers the peer-away case the single-Machine fixture can't reach).
- Demo on a phone: open a Review page, scroll, sleep the Mac, tap a link to another page. The page stays; one line says why.

## Visual Intent

- **Chrome budget.** Removes up to two bordered callouts (about 150 pt at 375 pt wide) from above an open page; adds none. Link-down case has zero in-panel chrome.
- **Hierarchy.** The page dominates. The away callout is one `textStrong` sentence in secondary ink plus one button; the list callout recedes to the list.
- **Surfaces and themes.** `InlineCallout` (`tone: .stopped`, no `machine:`), `StateView`, `NoticeView`. No new primitive, no red for a held page.
- **Visual verification.** Inspect `review-disconnected-*` and the new peer-away capture in Loopflow Dark, Loopflow Light, and Terracotta; check for a callout flicker between liveness dropping and the link reporting `.blip`.

## Follow-ups (not this PR)

- Give the connection line an as-of time for the open page, as Changes and Files do.
- Desktop Review stacks the same two callouts; `PageAway` makes it one call-site change.
