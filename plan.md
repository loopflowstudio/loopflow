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

## Noun inventory

| Noun | Disposition | Reason / exact behavior |
|---|---|---|
| `PageAway` (`swift/Loopflow/Views/PageReader.swift`) | **survives** (new, reshaped by concept review) | `enum PageAway { case link; case machine(String) }`: the evidence for why the page cannot be read. `.link` = the phone has no current reading from its paired Machine (the connection line already says so); `.machine(name)` = a current reading says this peer is away. Owns all three sentences (`notice: String?`, `empty`, `refusal`) so copy is written once. Replaces the earlier two-string bag (`held: String?`, `empty: String`), whose nil-ness encoded the same two cases and left the third sentence in `selectPage`. |
| `awayMachineName(_:)` | **deleted** (never built) | Only `.machine` names a Machine, and that case needs a current reading in which the paired Machine is live, so the `"The paired Machine"` branch has no caller. `pageAway` uses the label, else `"Another Machine"`. |
| `PageReader` (`swift/Loopflow/Views/PageReader.swift`) | **survives** (reshaped) | Gains `away: PageAway? = nil`. Wraps optional `away.notice` callout + one unconditional `ReadingView(displayedPage, ...)` inside `VStack(alignment: .leading, spacing: Spacing.sm)` with `.task`/`.task(id:)` on the `VStack` so `WKWebView` structural identity never resets and tasks never duplicate. |
| `ReadingView` (`swift/Loopflow/Views/ReadingView.swift`) | **survives** (unchanged) | Owns live-Machine read failures (`InlineCallout(unavailable, machine: failure)` / `StateView`) for Changes, Files, Workflow, Desktop Review, and live Mobile Review. |
| `ReviewPageOwner` (`swift/LoopflowiOS/MobileReviewView.swift`) | **survives** (reshaped) | Holds last confirmed owning `WorkId` across disconnects; renders `StateView("Page unavailable", sentence: away.empty) { Button("Retry", action: retry) }` when `owner == nil` and `away != nil`. |
| `ReviewPageOwner.machineIsLive` parameter | **collapsed** into `away: PageAway?` | `away == nil` is `machineIsLive`; removes a duplicate boolean that could drift from `pageAway`. `ReviewPageOwner.held` (the held `WorkId`) keeps its name; nothing on `PageAway` is called `held`. |
| `reviewPageOwner(resolved:held:machineIsLive:)` | **survives** (unchanged) | Pure owner-retention rule, unit-tested directly. |
| `MobileReviewView.pageAway(_:)` | **survives** (new helper) | Single derivation of `PageAway?`: `nil` when `feed.liveMachines.contains(machine)`; `.machine(label ?? "Another Machine")` when `feed.pendingChanges.link == .connected && !feed.liveMachines.isEmpty`; else `.link`. Used by both `PageReader` call sites, `ReviewPageOwner`, the `workspace == nil` compiled-path fallback, and the page-link handler. |
| Page-link refusal | **collapsed** into the existing `MobileLinks` refusal shape | Same `Notice(reason, key: "link")` that `MobileLinks.Files.unavailable` posts. The gate wraps the `openPage` closure handed to `reviewHandler`; `selectPage` stays plain navigation, so `fragmentChanged` cannot be refused. |
| `MobileReviewView` list callout (`"Review unavailable on …"`) | **survives** (scoped) | Draws only when not showing a `.page` or `.retainedPage` reader. |
| Offline `"This page is no longer available"` behavior, test assertion, and `docs/surfaces.md` sentence | **deleted** | Replaced by `away.empty` whenever the page's Machine is away. |

Migration-only pieces: none (no SQLite, wire DTO, or persisted format changes).

## Source of truth & affected surfaces

- **Canonical state:**
  - Machine liveness: `feed.liveMachines` (from `TaskFeed.tree`, which falls back to `cachedTree` — emptying `liveMachines` — whenever `pendingChanges.link != .connected`, `readingLink != linkGeneration`, or `tasks.failure != nil`).
  - Phone link state: `feed.pendingChanges.link` (`.connected`, `.blip`, `.away`), rendered globally above panels by `MobileDeckView.connectionStatus` (`MobileConnectionLine`).
  - Who is away: decided by evidence, never by the page's address alone. Without a current reading (`link != .connected` or `liveMachines.isEmpty`) the phone knows nothing about any peer, so no sentence names one: `.link` copy says `"the Machine"`, matching `PendingChanges.awayText`, and makes no "is away" claim during a `.blip` that the connection line only calls **Reconnecting**. With a current reading, `.machine(feed.machineLabels[machine] ?? feed.ready.reports[machine]?.label ?? "Another Machine")` keeps real hostnames (`mini-heart`, `studio`) verbatim.
- **Consumers:**
  - `swift/Loopflow/Views/PageReader.swift` — shared by Mobile and Desktop Review. Desktop `WorkReviewView` passes no `away` (defaults to `nil`), keeping existing Desktop behavior untouched.
  - `swift/LoopflowiOS/MobileReviewView.swift` — both `PageReader` call sites (`.retainedPage` and `.page`), `ReviewPageOwner`, `workspace == nil` compiled-path fallback, list callout visibility, and `selectPage` link gate.
  - `swift/LoopflowiOS/TaskWorkspaceView.swift` (`TaskFileView` sheet review page) — unaffected: sheets have a `Back` button in `MobileSheetContainerView` and do not use `PageReader` or `ReviewContents`.
  - `docs/surfaces.md` — Mobile "Read while disconnected" and link table entries.
- **Absent / error states and critical invariants (verified by code probes):**
  - **Zero reconnect flicker:** On disconnect, `RemoteMobileClient` calls `linkLost()` synchronously, making `link != .connected` and `liveMachines.isEmpty` together. On reconnect, `linkReturned()` sets `link = .connected` and bumps `linkGeneration` *before* the first fresh `tasks` reading arrives, leaving `liveMachines.isEmpty` temporarily. `pageAway` returns `.machine` only when `feed.pendingChanges.link == .connected && !feed.liveMachines.isEmpty`, so `notice` is `nil` (`.link`) during both link-down and the reconnect gap, and non-nil only when a live fleet reading confirms a peer Machine is away.
  - **SwiftUI identity & task safety in `PageReader`:** Never branch `_ConditionalContent` around `ReadingView` (would unmount `WKWebView` and lose scroll) and never attach `.task` to a multi-child `Group` (SwiftUI attaches modifiers to each child, re-triggering `load()` when the callout toggles). Wrap `PageReader.body` in `VStack(alignment: .leading, spacing: Spacing.sm)` with `.task` / `.task(id: attempt)` on the `VStack`, and feed `ReadingView` a single computed `displayedPage`:
    - `away == nil || page.failure == nil` → `page`
    - `away != nil && page.failure != nil && page.value != nil` → `.available(html, readAt: page.readAt)` (suppresses `ReadingView`'s mono callout while keeping `content(path, html)` mounted at the exact same structural slot; this local remap is the only place a failed read is presented as available — do not add an away mode to `ReadingView`, which seven other readers share)
    - `away != nil && page.failure != nil && page.value == nil` → `.unavailable(lastGood: nil, reason: away.empty, readAt: page.readAt)` (renders `StateView("Page unavailable", sentence: away.empty) { Button("Retry", action: retry) }`)
  - **Reads still run while away:** `PageReader` still attempts `load()` on `attempt` changes, so **Retry** or a stale liveness reading recovers automatically when the read succeeds (`page = .available(html)` clears `page.failure` and hides `away.notice`).
  - **Link gate precision:** `selectPage` stays plain navigation (rename its parameters to `(nextPath, nextFragment)` to stop shadowing outer `path`). The gate is the `openPage` closure passed to `fileLinks.reviewHandler`: when `nextPath != path` and `let away = pageAway(machine)`, post `Notice(away.refusal, key: "link")` and return without mutating `target`; otherwise call `selectPage`. KVO `fragmentChanged` calls `selectPage` directly and explicit `current.html#section` has `nextPath == path`, so both keep scrolling in place. Under `Link.away` the event Notice shows for six seconds over the standing away condition (`NoticeCenter.current`), then the condition returns.

## Boundaries & security

- Pure client-side SwiftUI presentation and navigation gating. No auth, secrets, outbound network changes, wire DTO changes, SQLite migrations, or untrusted-input parsing changes. `lf security-review` is not required.
- **Recovery / latency limits:**
  - `selectPage` reads `feed.liveMachines` at tap time; if `liveMachines` is briefly stale (peer just returned before next `machines.state` frame), a different-page tap refuses until the next reading arrives.
  - `ReviewPageOwner.held` remains view `@State`; if `MobileReviewView` itself is torn down while offline (e.g., switching Companion modes and returning to a `.page` target), it shows the honest `away.empty` `StateView` + **Retry** rather than `"This page is no longer available"`.
  - Cold-opening Review while offline (`!review.hasAnswer`) keeps `"Review unavailable on …"` visible so the panel is never blank.

## What goes

- **Removed / replaced:**
  - `ReviewPageOwner.machineIsLive: Bool` parameter (replaced by `away: PageAway?` + `retry: () -> Void`).
  - Rendering `"Review unavailable on …"` above `.page` and `.retainedPage` readers in `MobileReviewView`.
  - Offline `"This page is no longer available"` assertion in `testLinkedReviewKeepsItsPlaceAcrossReconnect` (`swift/LoopflowiOSTests/SessionChatTests.swift`), and the matching sentence in `docs/surfaces.md` ("Read while disconnected").
  - `page.bounds.height < height` disconnect wait condition in `testLinkedReviewKeepsItsPlaceAcrossReconnect` (was an artifact of the stacked callouts shrinking the WebView; replace with a deterministic failure-count wait on `ControlRoute` and assert `page.bounds.height == height`).
- **Exclusions (not this PR):**
  - Adding an `as of` timestamp for open Review pages to the top connection line.
  - Adopting `PageAway` in Desktop `WorkReviewView` (one call-site follow-up once `PageAway` ships).
  - Silencing `"Review unavailable on …"` on the Review list when the top connection line is also visible.

## Passes

### Pass 1 — `PageAway` in `PageReader` + `MobileReviewView` callout & link-tap polish
*Proves the riskiest invariants first: `WKWebView` identity and scroll offset survive failure toggling, zero flicker on link-down/reconnect, and link taps never strand the reader.*

1. **`swift/Loopflow/Views/PageReader.swift`:**
   - Add `public enum PageAway: Equatable, Sendable { case link; case machine(String) }` with three computed sentences:
     - `notice: String?` — `.link` → `nil`; `.machine(m)` → `"\(m) is away; showing what was last read"`.
     - `empty: String` — `.link` → `"This page opens when the Machine reconnects."`; `.machine(m)` → `"\(m) is away. This page opens when it reconnects."`.
     - `refusal: String` — `.link` → `"Open this link after the Machine reconnects."`; `.machine(m)` → `"\(m) is away. Open this link after it reconnects."`.
   - Add `away: PageAway? = nil` to both `PageReader.init` overloads.
   - Compute `displayedPage` and wrap `if let notice = away?.notice, page.value != nil, page.failure != nil { InlineCallout(notice, tone: .stopped) { Button("Retry") { attempt += 1 } } }` + `ReadingView(displayedPage, ...)` in `VStack(alignment: .leading, spacing: Spacing.sm)` with `.task` and `.task(id: attempt)` on the `VStack`.
2. **`swift/LoopflowiOS/MobileReviewView.swift`:**
   - Compute `selected = review.hasAnswer ? review.selection(target, wide: false) : nil` once in `body`; hide the `"Review unavailable on …"` `InlineCallout` when `selected` is `.page` or `.retainedPage`.
   - Add `pageAway(_ machine: String) -> PageAway?` (nil when `feed.liveMachines.contains(machine)`; `.machine(label ?? "Another Machine")` iff `feed.pendingChanges.link == .connected && !feed.liveMachines.isEmpty`; else `.link`).
   - Add one private `awayPage(_ away: PageAway)` builder for `StateView("Page unavailable", sentence: away.empty) { Button("Retry", action: retry) }`, used by `ReviewPageOwner`'s empty branch and the `workspace == nil` fallback so the two outer empty states cannot drift.
   - Pass `away: pageAway(machine)` to both `.retainedPage` and `.page` `PageReader` call sites.
   - Update `ReviewPageOwner` to take `away: PageAway?` and `retry: () -> Void`, deriving `machineIsLive: away == nil`, and showing `StateView("Page unavailable", sentence: away.empty) { Button("Retry", action: retry) }` when `owner == nil` and `away != nil`.
   - Handle `.page(machine, nil, path, _)` when `ReviewPageItem.isCompiledPath(path)` and `let away = pageAway(machine)` with the same `away.empty` `StateView` + **Retry**.
   - Pass `fileLinks.reviewHandler(openPage: { nextPath, nextFragment in ... })`: if `nextPath != path` and `let away = pageAway(machine)`, post `Notice(away.refusal, key: "link")` and return without changing `target`; else `selectPage(nextPath, nextFragment)`. `fragmentChanged` keeps calling `selectPage` directly.
3. Run focused headless macOS Swift test `swift test` / `WorkCompanionTests.pageRefreshKeepsRenderedHTML` (or Xcode iOS build) to verify both Desktop and Mobile compile and live-Machine failure tests still pass.

### Pass 2 — Simulator tests, screenshots, visual inspection & docs
1. **`swift/LoopflowiOSTests/SessionChatTests.swift`:**
   - Extend `ControlRoute` to track `failures: Int` so `testLinkedReviewKeepsItsPlaceAcrossReconnect` deterministically waits for `PageReader`'s failed reload after `feed.liveMachines.isEmpty`.
   - Update `testLinkedReviewKeepsItsPlaceAcrossReconnect`:
     - After disconnect: assert `window` has neither `"Review unavailable"` nor `"Page unavailable"`, `window.firstView(WKWebView.self) === page`, `page.scrollView.contentOffset.y == offset`, and `page.bounds.height == height`.
     - Click `"study.html"` while disconnected: assert `WKWebView === page`, offset and `selection.target` unchanged, and `feed.notices.current?.text == "Open this link after the Machine reconnects."` (`key == "link"`).
     - Click an in-page `"#top"` (or `#section`) link while disconnected: confirm it does not trigger the away refusal notice.
     - Inspect fresh `review.detail(selection.target)`: assert `"Page unavailable"` and `"This page opens when the Machine reconnects."` (and not `"This page is no longer available"`).
     - Reconnect: assert `returned.fileReads` non-empty, same `WKWebView`, same scroll offset, same height.
   - Add `testPeerAwayReviewShowsOneCalloutAndKeepsScroll`:
     - Verify `MobileReviewView` hides `"Review unavailable on Mini"` over a `.page` while keeping it on `.review` and `.landed`, and verify hosted `PageReader` + `MobileReviewPage` with `away: .machine("Mini")` across `Loopflow Light`, `Loopflow Dark`, and `Terracotta` renders one secondary-ink callout (no `"Page unavailable"`, no mono error), keeps the `WKWebView` instance and scroll offset across failure + recovery, and captures `review-peer-away-<theme>.png`.
     - Verify fresh `PageReader` with `away: .machine("Mini")` and failing initial `load` renders `StateView("Page unavailable", sentence: "Mini is away. This page opens when it reconnects.")` + Retry.
     - Assert `PageAway.machine("Mini").refusal == "Mini is away. Open this link after it reconnects."` and `PageAway.link.notice == nil` (the peer refusal has no Simulator path in the fixture's one-Machine link-down test).
2. **`docs/surfaces.md` (updated pre-implementation):**
   - Updated in place: Mobile "Read while disconnected" and the Review link table (`docs/surfaces.md`). Verify final copy matches implementation during Pass 2.
3. **Verify & inspect screenshots:**
   - Run `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests` and `uv run python scripts/check_swift_multiplatform_boundaries.py`.
   - Inspect rendered `review-disconnected-*`, `review-reconnected-*`, and `review-peer-away-*` PNGs across `Loopflow Light`, `Loopflow Dark`, and `Terracotta`.

## Visual Intent

- **Chrome budget.** Removes up to two bordered callouts (~150 pt at 375 pt wide) from above an open Mobile Review page; adds none. Link-down state has zero in-panel chrome (the top connection line is the sole indicator); peer-away state has one compact single-line `InlineCallout` with one **Retry** button.
- **Hierarchy.** The rendered Review page dominates. In the peer-away state, one `Typography.textStrong` sentence in `palette.textSecondary` (`WorkTone.stopped`) + one neutral **Retry** button sits cleanly above the WebView; `"Review unavailable on …"` recedes to the list and landed-Work detail where it applies.
- **Surfaces and themes.** Reuses existing `LoopflowDesign` primitives only: `InlineCallout(tone: .stopped)` (no `machine:` mono slot, no failure red on a held page), `StateView`, and `NoticeView`. Zero new tokens, zero leading stripes, zero pills.
- **Visual verification.** Render and inspect `review-disconnected-*`, `review-reconnected-*`, and `review-peer-away-*` PNGs in `Loopflow Light`, `Loopflow Dark`, and `Terracotta` on iPhone Simulator (375 pt width) before publishing.

## Deferred findings

For `ship-review`. None blocks this PR; none is irreversible.

- **The Review list still repeats the connection line when the phone link is down** (`"Review unavailable on studio, Mini"` under `"The Machine is away; showing what was last read"`). This PR applies "a lost link is said once, on the line" to the open reader only. The same `pageAway`-style evidence split on `review.unavailableMachines` would finish the rule; `docs/surfaces.md` currently promises the list callout. Separate outcome, small (one condition, one docs sentence, one test).
- **Desktop `WorkReviewView` still shows the mono `"Page unavailable"` callout for a page on an away Machine.** `PageAway` is shared, so adoption is two call sites plus a liveness derivation from `WorkStore`. Separate outcome, small.
- **The link refusal trusts the liveness reading, not a read.** A stale not-live reading refuses a link that would have loaded until the next `machines.state` frame. The read-first alternative (navigate only once the destination page reads, keep the current page otherwise) removes the inference but needs `PageReader` to hold two pages. Note only; revisit if QA sees a refused link on a live Machine.
- **Three Retry reaches on one screen family:** the held callout and `PageReader`'s empty state retry the page read (`attempt += 1`); `ReviewPageOwner`'s empty state and the list callout run `retry()` (feed refresh + reload); the connection line's Retry also retries Chats. Liveness is pushed and `onChange(of: live)` reloads the page, so each recovers. Note only.
- **Challenged assumption:** `.machine` falls back to `"Another Machine"` on the premise that a paired Machine is never absent from `liveMachines` in a reading it just served. If QA ever shows `"Another Machine is away"` for the paired Machine, restore the paired/another split inside `pageAway`.

