# Keep an open linked Review page through a link drop on Mobile

Task `5e2ca1` (follow-up from `62c95d` / PR #2353 ship-review c1, choice 1a).
One coherent PR on the `mobile` flow (~40 lines of Swift, tests, one doc sentence, Simulator captures).

## Outcome & demo

**Direction (from Task brief):**

> keep the already-resolved owner in MobileReviewView while an in-page linked
> Review reader stays open so a brief link drop does not replace it with This
> page is no longer available or lose scroll position, while leaving new
> reviewOwner lookups live-only.

**User-visible outcome:**
Opening a sibling compiled `.html` page via an in-page link in **Companion → Review** and losing the connection to its Machine keeps the page mounted at its scroll position under the existing **Review unavailable on …** callout, matching pages opened from the Review list. Restoring the link clears the callout without reloading from the top. Following a *new* compiled page link while disconnected still shows **This page is no longer available**, because `MobileWorkTree.reviewOwner` remains live-only.

The same rule covers any open Review page, listed or linked, whose Machine alone stops answering while another Machine still does. Today that page is replaced too: `ReviewContents.load` answers from the live Machine, the silent Machine's pages leave `review.pages`, and its placements are no longer live (found by reading `ReviewContents.swift:66-74` and `MobileTaskList.swift:189`; not reproduced on a device).

**Interactive demo (Simulator, paired to Dev Mac):**
Open **Companion → Review** on a Work, open a page, tap an in-page link to a sibling `.html` page, and scroll halfway down. Stop the server (or toggle airplane mode) for a few seconds: the page stays at the same scroll offset under **Review unavailable on …**. Restore the link: the callout clears and the page stays in place.

**Headless acceptance check:**

```bash
uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests
```

Acceptance requires all of:
1. Pure sequence test for `ReviewPageOwner.owner(resolved:held:confirmed:)` passes. The result is also the next `held`, so fold it over readings `(X, confirmed) → (nil, unconfirmed) → (nil, confirmed) → (nil, unconfirmed)` and expect `X, X, nil, nil`; also `(nil, unconfirmed)` from `held == nil` gives `nil`. This is the proof that a page confirmed gone is not resurrected.
2. Hosted `MobileReviewView` test against an **unlisted** compiled page (`sibling.html` in `HeldServer`, omitted from `work.review`'s `pages` list so only `reviewOwner` supplies the owner) verifies:
   - Before `linkLost()`: `WKWebView` loads `sibling.html`.
   - After `feed.pendingChanges.linkLost()`: the hosted view still shows the `WKWebView` (same `WKWebView` object identity via `===`, proving no teardown / scroll loss) and does not show `"This page is no longer available"`. (This assertion fails on `main`.)
   - While still disconnected, a fresh `MobileReviewView` targeting `sibling.html` shows `"This page is no longer available"` (new lookups stay live-only).
   - After `linkReturned()` + `feed.refresh()` with the workspace still active, the same `WKWebView` remains mounted.
3. Existing un-hosted `review.detail(target).inspect()` tests (`testRepositoryReviewOpensTheWorkWithItsQueuedNote`) pass unchanged.
4. Rendered Simulator PNGs of the disconnected and reconnected linked page are inspected across **Loopflow Light**, **Loopflow Dark**, and **Terracotta**.

## Noun inventory

| Noun | Status | Distinct role / collapse target |
|---|---|---|
| `ReviewPageOwner<Reader>` | **survives** (new, local to `MobileReviewView.swift`) | Owns `@State private var held: WorkId?` scoped to `.id(pageID)`. Separates "unconfirmed Machine during an open read" from "confirmed gone" and "unconfirmed new lookup". |
| `MobileReviewView.detail(_:)` | **survives** (reshaped) | Guards `address` and `ReviewPageItem.isCompiledPath(path)`, computes `resolved` and `confirmed = feed.liveMachines.contains(machine)`, passes them to `ReviewPageOwner` under `.id(pageID)`. |
| `MobileWorkTree.reviewOwner(of:in:)` | **survives** (unchanged) | Live-only ownership lookup (`row.livePlacements`); keeps new lookups unconfirmed offline. |
| `MobileWorkTree.cached` / `TaskFeed.tree` / `TaskFeed.liveMachines` | **survives** (unchanged) | Single link-freshness derivation from #2353 / #2355. |
| `ReviewContents` (`pages`, `hasAnswer`, `unavailableMachines`) | **survives** (unchanged) | Keeps `hasAnswer` and last `pages` when `!window.hasAnswer`. |
| `PageReader` / `ReadingView` / `MobileReviewPage` | **survives** (unchanged) | `Reading.failed` preserves `value = html`; `ReadingView` keeps `content(value)` mounted under an optional `InlineCallout`; `.id(html)` preserves `WKWebView` and scroll position. |
| Duplicate missing-owner `StateView` in `detail(_:)` | **collapsed** | Moves into `ReviewPageOwner`; outer `else` in `detail(_:)` only handles missing `address` or non-compiled path. |
| Page-keyed cache / hold timer / `TaskFeed` hold state | **deleted** (rejected) | Not needed; reader-scoped `@State` under `.id(pageID)` dies automatically on navigation. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical sources:**
  - `TaskFeed.tree` + `TaskFeed.liveMachines` own live workspace ownership (`reviewOwner`) and per-Machine liveness (`liveMachines.contains(machine)`).
  - `ReviewContents.pages` owns listed pages (`listed?.work`).
  - `ReviewPageOwner.@State held` is ephemeral view state bound to one `.id(pageID)` lifetime.
- **State transitions (complete truth table):**
  - `resolved != nil` → returns `resolved`; `held` updates to `resolved` (follows owner changes too).
  - `resolved == nil && !confirmed && held != nil` → Machine has no live reading while reader is already open → returns `held`; `PageReader` and `WKWebView` stay mounted.
  - `resolved == nil && !confirmed && held == nil` → new page lookup while Machine is unconfirmed → returns `nil` → `StateView("This page is no longer available")`.
  - `resolved == nil && confirmed` → live reading confirms workspace ended or left scope → returns `nil` AND clears `held = nil`, so a later disconnect cannot resurrect a dead page.
- **Mechanism (in `swift/LoopflowiOS/MobileReviewView.swift`):**

```swift
/// Keeps the Work a page last resolved to while its reader stays open.
struct ReviewPageOwner<Reader: View>: View {
    let resolved: WorkId?
    let confirmed: Bool
    @ViewBuilder let reader: (WorkId) -> Reader
    @State private var held: WorkId?

    static func owner(resolved: WorkId?, held: WorkId?, confirmed: Bool) -> WorkId? {
        resolved ?? (confirmed ? nil : held)
    }

    var body: some View {
        let owner = Self.owner(resolved: resolved, held: held, confirmed: confirmed)
        Group {
            if let owner {
                reader(owner)
            } else {
                StateView("This page is no longer available")
            }
        }
        .onChange(of: owner, initial: true) { _, next in held = next }
    }
}
```

  `detail(_:)` keeps `if let address, ReviewPageItem.isCompiledPath(path)` and renders:

```swift
ReviewPageOwner(resolved: listed?.work ?? feed.tree?.reviewOwner(of: address, in: work),
                confirmed: feed.liveMachines.contains(machine)) { owner in
    let fileLinks = ownPage ? links
        : links.withFiles(.unavailable("Open this page’s Work to view files."))
    let openLink = fileLinks.reviewHandler {
        target = .page(machineId: machine, workspace: workspace, path: $0, fragment: $1)
    }
    let comments = feed.reviewQueues[owner]
    PageReader(query: query, address: address, path: path, attempt: $pageAttempt,
               message: machineConnectionMessage) { path, html in
        MobileReviewPage(html: html, path: path, fragment: fragment, client: feed.client,
                         interaction: (comments, {
            try await query.workspaceFile(address.workspace, machine: machine, path: $0)
        }), openLink: openLink, fragmentChanged: { live in
            guard review.selection(target, wide: false)?.withoutFragment == pageID else { return }
            target = .page(machineId: machine, workspace: workspace, path: path, fragment: live)
        })
    }
    .withQueuedNotes(comments, reviewing: work, owner: owner,
                     title: feed.workTitle(owner) ?? listed?.workTitle, open: open, showChat: showChat)
}
.id(pageID)
```

  Keying `.onChange(of: owner, initial: true)` on the computed `owner` (rather than only `if let resolved`) guarantees `held` is cleared when a live reading confirms `nil`, preventing zombie resurrection on a later link drop.

- **Probe findings (verified in code at `036a6ef5a5`):**
  1. `HeldServer` (`swift/LoopflowiOSTests/TaskFeedTests.swift:485,555`) returns `study.html` in `work.review`'s `pages` array, so `study.html` is a *listed* page when `MobileReviewView` is hosted. The hosted test must add an unlisted compiled page (e.g., `sibling.html`) to `HeldServer`'s `workspace.file.read` without listing it in `work.review`.
  2. `TaskWorkspaceView.swift:549` hosts `MobileReviewView` with no link-dependent `.id(...)`, and `feed.row(work)?.workspace` plus `feed.workTitle(owner)` read cached placements/rows, so `ownPage`, `fileLinks`, and the queued-notes title stay stable during a drop.
  3. `MobileReviewView.onChange(of: live)` calls `reload()`, which bumps `pageAttempt`. On a real link drop `workspaceFile` fails, `Reading.failed` keeps `value`, and `ReadingView` inserts `InlineCallout("Page unavailable")` as a sibling above `content(value)` without changing `MobileReviewPage`'s structural identity or `.id(html)`.
  4. Multi-Machine case (part of the outcome): if peer Machine B drops while Machine A stays live, `ReviewContents.load` answers with Machine A's pages only (removing Machine B's listed page from `review.pages`). Because `feed.liveMachines.contains(machineB)` is `false`, `ReviewPageOwner` keeps Machine B's open page mounted too.
- **Sibling hosts traced:**
  - **Mobile `MobileReviewView` (this Task):** sole caller of `MobileWorkTree.reviewOwner`; fixed here.
  - **Mobile Review sheet (`TaskWorkspaceView.swift:600-604`):** opens the current Work's own file via `TaskFileView` with `feed.reviewQueues[work]`; never calls `reviewOwner` and already survives drops.
  - **Desktop `WorkReviewView` (`swift/LoopflowMac/Work/WorkReviewView.swift:133-175`):** calls `store.projection.workspace($0.place)?.value` in `linkedOwner`. `WorkTreeProjection.swift:473-475` retains cached `Report<Workspace>` entries after `WorkStore.markFleetCached()`, so Desktop does not lose an open linked page on a link drop (Desktop also allows new linked lookups from cached workspaces; left untouched as out of scope).
  - **Browser loopback (`lf page show`):** serves one local HTML file per token with its own disconnect banner; sibling pages do not navigate in-place across tokens.
- **Docs surface (edited):** `docs/surfaces.md` under **Read while disconnected** (keeps an open Review page, listed or linked, at its scroll position; new `.html` links show **This page is no longer available** until a live reading returns).

## Boundaries & security

- **Latency / scale / recovery:** O(1) `@State` (`WorkId?`) per open page reader, zero timers, zero background tasks, zero additional RPCs. The hold persists while the reader remains open and `machine` is unconfirmed; it ends immediately on a live reading from `machine` that no longer resolves an owner, or when `pageID` changes / the detail view unmounts.
- **Security & privacy:** No changes to auth, credentials, secrets, transport, outbound data, or untrusted HTML/link handling. New `reviewOwner` lookups remain strictly live-only, so a disconnected client never takes ownership from cached placements. Notes written during the drop route to the held owner, which a live reading or a Machine's page list confirmed while this reader was open; listed pages already behave this way. `lf security-review` is not required.

## What goes

- Remove the owner-missing path from `MobileReviewView.detail(_:)`'s outer `if let` (moved into `ReviewPageOwner` so owner-missing rendering exists in one place).
- **Exclusions:** do not modify `MobileWorkTree.reviewOwner`, `MobileWorkTree.cached`, `TaskFeed`, `ReviewContents`, `PageReader`, Desktop `WorkReviewView`, or empty-state copy.

## Passes

Single end-to-end pass (small, indivisible change; riskiest verification first):

1. **Wrapper + wiring (`swift/LoopflowiOS/MobileReviewView.swift`).** Add `ReviewPageOwner` with `static func owner(resolved:held:confirmed:)` and `.onChange(of: owner, initial: true) { _, next in held = next }`. Wire into `MobileReviewView.detail(_:)` under `.id(pageID)`.
2. **Fixture + tests (`swift/LoopflowiOSTests/TaskFeedTests.swift`, `swift/LoopflowiOSTests/SessionChatTests.swift`).**
   - Add unlisted `sibling.html` to `HeldServer`'s `workspace.file.read` (not in `work.review` `pages`).
   - Add the pure sequence test for `ReviewPageOwner.owner(resolved:held:confirmed:)` described under acceptance check 1.
   - Add hosted `MobileReviewView` link-drop test on `sibling.html` asserting same `WKWebView` object (`===`) across `linkLost()` and reconnect, and that a fresh view offline shows `"This page is no longer available"`. Do not add a fixture path that ends a Workspace mid-test; the sequence test covers confirmed-gone.
   - Capture Simulator screenshots of the disconnected and reconnected linked page across **Loopflow Light**, **Loopflow Dark**, and **Terracotta** via `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests`, and inspect every PNG directly.
3. **Docs (`docs/surfaces.md`) — edited.** Updated **Read while disconnected** (`docs/surfaces.md:1703-1708`) to note that an open Review page (listed or linked) stays at its scroll position while new `.html` links show **This page is no longer available** until a live reading returns.

## Visual Intent

- **Chrome budget.** Adds none, removes none. The held linked page stays under the existing **Review unavailable on …** `InlineCallout` and the Back row.
- **Hierarchy.** The Review page content continues to dominate unchanged; the only visual change is that `"This page is no longer available"` no longer replaces it during a drop.
- **Surfaces and themes.** Reuses existing `StateView`, `InlineCallout`, `PageReader`, and `MobileReviewPage` with zero new colors, fonts, tokens, or surface levels.
- **Visual verification.** Render and directly inspect Simulator PNG captures of an open linked page while disconnected and after reconnect across **Loopflow Light**, **Loopflow Dark**, and **Terracotta** before publishing; check whether `ReadingView`'s page-level `"Page unavailable"` callout stacks under the Review-level callout when the reload fails.

## Deferred findings

From concept-review (plan stage, 2026-12-28; page at `.lf/scratch/concept-review.html`). None blocks `implement`.

1. **Mobile and Desktop disagree on linked lookups while disconnected.** Desktop `WorkReviewView.linkedOwner` resolves from the cached Workspace, so a new page link opens offline and the reader reports the failed read. Mobile keeps `reviewOwner` live-only per the Task brief. Matching Desktop would make the hold unnecessary. Constraint kept; challenge recorded. Cost if taken later: one function, two tests (`WorkScopesTests.swift:243`, `TaskFeedTests.swift:896`).
2. **Tapping a new page link mid-drop loses the page being read**, shows copy that is untrue of an unchecked page, and offers only **All** as the way back (questions.md 3). Separate Task, small.
3. **Stacked callouts** (questions.md 4): decide from the Simulator capture.
4. Notes, no real case found: a Machine removed from the tree while its page is open holds the page until the reader closes; a listed page whose owner is outside the live tree would flash unavailable on reconnect until the Review reload lands.
