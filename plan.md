# Preserve active Review page panel across rewrites and sync live hash

Task `fa3fd8`, follow-up to #2324 (`b230e8`). Single PR, Swift + docs only (no Rust, SQLite, or wire-protocol changes). Flow: `desktop`.

## Outcome & demo

A Review page's address (`ViewAddress.Target.page` on Mac and iPhone Companion → Review; `MobileSheetStack.Page.reviewPage` in iPhone Chat sheets) stays synchronized with the page's live URL fragment in both directions:

- Clicking a `data-show` / `<lf-map>` panel (`history.replaceState`), setting `location.hash`, or clicking an in-page `#anchor` updates the address's `fragment` immediately.
- When the open live Review page is rewritten in its Workspace (via `lf page build` observed through `workspace.files.watch`, or via a checkpoint/reconnect reload), the page reloads in place onto the **same sibling page**, the **same active panel**, and on Mac the **same scroll offset**—without resetting to the initial link fragment or default panel, without stealing focus from Terminal/Chat, and without adding a Mac Back stop.
- Quitting and reopening Desktop restores the last live panel (`WorkVisitLog`). In iPhone Chat sheets, **Back** returns to the previous page at the panel it was left on, and following a link to the page already on top updates its fragment in place instead of pushing a duplicate sheet.

**Demo:**
- **Mac (Dev build):** open a Work's **Companion → Review** on a compiled page with panels (e.g. `tech-map.html`), click a node so a non-default panel opens, scroll (or follow a sibling link `tech-topics.html#topic:7` and switch to `topic:8`). In a terminal run `lf page build .lf/scratch/tech-map.page.html` (or `tech-topics.page.html`) in that Workspace. Within ~1 s the page reloads in place with the same page, the same active panel open, and the same scroll position. Quit and reopen Desktop: same page and panel.
- **iPhone (Simulator):** open `tech-topics.html#topic:7`, switch panels via `replaceState` to `topic:8`, deliver a `workspace.files.watch` rewrite for `tech-topics.html`: the page reloads at `topic:8`.

**Headless acceptance checks:**
```bash
cd swift && swift test --disable-sandbox --filter 'WorkReviewTests|TerminalHyperlinkTests|SessionLinksTests'
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests/testRepositoryReviewFollowsUnlistedSiblingAndKeepsItsOwner
```
(`gate`/CI owns full `uv run python scripts/test.py swift ios`.)

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. `WindowHeader`, `PaneHeader`, `ModeStrip`, and composer stay untouched.
- **Hierarchy.** Unchanged; the Review page keeps the pane, and `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` stay untouched. The only visible change is that the active panel survives a reload.
- **Surfaces and themes.** No new `LoopflowDesign` primitives; `TaskHTMLView`, `MobileReviewPage`, `PageReader`, and `MobileSheetContainerView` are reused as they are across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect affected Review PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (must stay visually clean and unregressed), plus one iPhone Simulator capture of a Review page after a rewrite with a non-default panel open.

## Passes

Pass 1 complete in `fc6f876ebe`. Shared PageReader watches workspace.files.watch on both platforms via RegistryQuery. Mac records live panels without navigating. Debouncing inside the load cancelled arrival and lost clicks, so the timer now runs separately. Nine focused tests and a two-build WebKit probe using lf page build passed.

Pass 2 complete in `60a7d50cc7`. iPhone observes live Review URLs, preserves same-page sheet identity and restores the last fragment on Back. Seven SessionLinks tests and the focused Simulator rewrite and ownership test passed.

Pass 3 complete with `889e312088` and `60a7d50cc7`. Reread docs/surfaces.md and inspected the narrow and wide Desktop Review captures in all three requested themes plus the Simulator capture showing Topic 8 on Build 2 in .lf/scratch/inspection/.

## Deferred findings

For `ship-review`. From the concept review of the plan (`.lf/scratch/concept-review.html`); none blocks this PR.

- **Panel is in the address; scroll is view-local.** Leaving Review and returning, or quitting, restores the panel at the top of the page; iPhone loses scroll on every rewrite (`.id(html)`). Carrying scroll beside the fragment changes a persisted shape, so it is a separate outcome (~1 day).
- **An in-page `#anchor` resets every panel, and live sync makes that durable.** `runtime.js:240-243` re-applies group defaults on any `hashchange`; the address now records the anchor, so the panel is gone after the next rebuild. Existing runtime behavior; separate outcome (~10 lines in `runtime.js` plus a page test).
- **A page in an iPhone Chat sheet stays stale after a rebuild** (`TaskFileView.load()` is one-shot). The documented live reload applies to Companion → Review.
- **iPhone observes the page URL only behind `page.interaction != nil`** (`MobileReviewPage.swift`, `makeUIView`). Mac observes every page and lets the default no-op `fragmentChanged` absorb retained ones; the iPhone guard changes nothing and can go (one line).
- **`fileStamp(for:)` falls back to the Workspace revision** for a page outside the bounded scratch walk, so each file batch re-reads it. Identical HTML never reaches the web view. Accepted trade; the name is slightly wider than the fact.

Built concept review (pass 1, `2d427b2406`): no review targets; the report-versus-navigation split holds on both platforms and is pinned by `WorkReviewTests`.
