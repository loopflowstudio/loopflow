# Plan: Polish disconnected Review reader callouts and offline link taps on Mobile

Task `0e585e`, follow-up to `5e2ca1` (PR #2363). One cohesive PR on the `mobile` flow.

## Outcome & demo

An open Mobile Review page says at most one thing when its Machine is away, never shows raw monospace transport errors for an away Machine, never claims an unreachable page is "no longer available", and never trades a readable page for an unreadable one when tapping a link to another page while away.

| Situation | Rendered result |
|---|---|
| Open page, phone link down (or reconnecting before first fresh reading) | The page only. Zero in-panel callouts; `MobileDeckView`'s top connection line is the sole statement. |
| Open page, phone link up with a live reading, peer Machine away | One `InlineCallout` (`tone: .stopped`, secondary ink, no mono) above the page: `"<Machine> is away; showing what was last read"` + **Retry**. |
| Tap a link to a different `.html` page while that Machine is away | Stay put: same `WKWebView`, same scroll offset, unchanged `target`. Notice (`key: "link"`): peer away `"<Machine> is away. Open this link after it reconnects."`; phone link down `"Open this link after the Machine reconnects."` |
| Tap an in-page `#section` or same-page `current.html#section` link while away | Scrolls in place, unchanged. |
| Open a page with nothing read yet while its Machine is away (list row, unlisted link, deep link with `workspace: nil`, Review remounted) | `StateView("Page unavailable", sentence: …)` + **Retry**: peer away `"<Machine> is away. This page opens when it reconnects."`; phone link down `"This page opens when the Machine reconnects."` Never `"This page is no longer available"`. |
| Machine is live, page read fails | Unchanged: `"Page unavailable"` with verbatim mono error via `ReadingView` (`machineConnectionMessage`). |
| Machine is live, owner gone or non-compiled path | Unchanged: `StateView("This page is no longer available")`. |

`"Review unavailable on …"` stays on the Review list, the `!review.hasAnswer` fallback, and `.landed` detail (where missing rows and PR details are its subject). It does not draw over `.page` or `.retainedPage`.

**Headless acceptance check (demo):**

```bash
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/SessionChatTests/testLinkedReviewKeepsItsPlaceAcrossReconnect \
  -only-testing:LoopflowiOSTests/SessionChatTests/testPeerAwayReviewShowsOneCalloutAndKeepsScroll
```

Proves on a disposable iPhone Simulator across `Loopflow Light`, `Loopflow Dark`, and `Terracotta`:
1. Link-down disconnect over an open linked page (`sibling.html`) keeps the exact `WKWebView` instance, scroll offset, and full height with neither `"Review unavailable"` nor `"Page unavailable"` present; tapping another `.html` link (`study.html`) leaves WebView, scroll, and `target` intact and posts `"Open this link after the Machine reconnects."`; a fresh `detail(target)` renders `"Page unavailable"` + `"This page opens when the Machine reconnects."`; reconnect reloads cleanly.
2. Peer-away disconnect keeps the exact `WKWebView` and scroll offset under a single secondary-ink `InlineCallout` (`"Mini is away; showing what was last read"` + **Retry**) with no `"Review unavailable"` or mono error, and clears the callout on recovery.

## Passes

- Built both passes in `46be793e25`. Seven focused Simulator tests and Swift boundary checks passed. Inspected all 15 `.lf/scratch/screenshots/review-*.png` captures, including disconnect, peer loss and recovery at 375 pt in all three themes. The existing `docs/surfaces.md` edits match the rendered copy.

## Findings for review

- A display-only remap of a stored transport error would expose it when liveness returned before the new read finished. `PageReader.Failure.interrupted` keeps no diagnostic. Only live read errors reach the normal failure UI.
- The host returned no SwiftUI accessibility labels. ViewInspector checks rendered reader text and Retry. WebKit tests check the actual scroll offset and selected fragment instead of assuming `WKWebView.url.fragment` exposes an about:blank anchor. The peer test drives a second Machine through the real Mobile reader and measures the viewport against a rendered `InlineCallout`.
- Simulator log in `.lf/scratch/demo-final.log`. The disposable device was deleted. Desktop-specific checks remain for CI.

## Visual Intent

- **Chrome budget.** Removes up to two bordered callouts (~150 pt at 375 pt wide) from above an open Mobile Review page; adds none. Link-down state has zero in-panel chrome (the top connection line is the sole indicator); peer-away state has one `InlineCallout` (sentence, then **Retry** on its own row at 375 pt).
- **Hierarchy.** The rendered Review page dominates. In the peer-away state, one `Typography.textStrong` sentence in `palette.textSecondary` (`WorkTone.stopped`) + one neutral **Retry** button sits cleanly above the WebView; `"Review unavailable on …"` recedes to the list and landed-Work detail where it applies.
- **Surfaces and themes.** Reuses existing `LoopflowDesign` primitives only: `InlineCallout(tone: .stopped)` (no `machine:` mono slot, no failure red on a held page), `StateView`, and `NoticeView`. Zero new tokens, zero leading stripes, zero pills.
- **Visual verification.** Render and inspect `review-disconnected-*`, `review-reconnected-*`, and `review-peer-away-*` PNGs in `Loopflow Light`, `Loopflow Dark`, and `Terracotta` on iPhone Simulator (375 pt width) before publishing.

## Deferred findings

For `ship-review`. None blocks this PR; none is irreversible.

- **The Review list still repeats the connection line when the phone link is down** (`"Review unavailable on studio, Mini"` under `"The Machine is away; showing what was last read"`). This PR applies "a lost link is said once, on the line" to the open reader only. The same `pageAway`-style evidence split on `review.unavailableMachines` would finish the rule; `docs/surfaces.md` currently promises the list callout. Separate outcome, small (one condition, one docs sentence, one test).
- **Built concept review (pass 1): advance.** Every outcome row holds at `2bb85220bf`; page at `.lf/scratch/concept-review.html`.
- **`PageReader` recovery depends on its caller.** It re-reads on `attempt` only; `MobileReviewView.onChange(of: live)` bumps it. A second `away:` adopter that omits the bump would sit on `Reading page…`. Keying the read on `away == nil` too belongs with Desktop adoption. Separate outcome, small.
- **Desktop Review layout was not rendered.** `PageReader` now wraps `ReadingView` in a leading `VStack` on both platforms. Left to CI's Desktop suites.
- **The held sentence lives in `PageReader.display`, not on `PageAway`** (`empty` and `refusal` do). Note only.
- **Desktop `WorkReviewView` still shows the mono `"Page unavailable"` callout for a page on an away Machine.** `PageAway` is shared, so adoption is two call sites plus a liveness derivation from `WorkStore`. Separate outcome, small.
- **The link refusal trusts the liveness reading, not a read.** A stale not-live reading refuses a link that would have loaded until the next `machines.state` frame. The read-first alternative (navigate only once the destination page reads, keep the current page otherwise) removes the inference but needs `PageReader` to hold two pages. Note only; revisit if QA sees a refused link on a live Machine.
- **Three Retry reaches on one screen family:** the held callout and `PageReader`'s empty state retry the page read (`attempt += 1`); `ReviewPageOwner`'s empty state and the list callout run `retry()` (feed refresh + reload); the connection line's Retry also retries Chats. Liveness is pushed and `onChange(of: live)` reloads the page, so each recovers. Note only.
- **Challenged assumption:** `.machine` falls back to `"Another Machine"` on the premise that a paired Machine is never absent from `liveMachines` in a reading it just served. If QA ever shows `"Another Machine is away"` for the paired Machine, restore the paired/another split inside `pageAway`.

