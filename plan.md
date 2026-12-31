# Save Chat viewport across panel switches and unmounts

Task `eb3867`, follow-up to `7cd87d` (PR #2473). Indivisible change, one PR, Desktop only.

## Outcome & demo

Scrolling up in a Chat (into messages or an expanded checkout diff), leaving it via any unmount—Work switch (sidebar, history, `⌘K` palette), pane Session switcher, `"Open beside"` displacement, or `⌘⇧G` to TUI—and coming back lands on the exact same line at the exact same pixel offset. Leaving while following the latest message still returns to the tail.

**Interactive demo:** Open a long Chat, expand a checkout diff, scroll into its middle. Switch to another Work from the sidebar and back: the same diff line sits at the same height. Repeat via the pane header Session switcher and `⌘⇧G`. Scroll to the tail, switch away and back: still on the tail.

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter SessionChatViewTests
```
Passes new SwiftUI unmount/remount tests (`if` removal and `.id` replacement, tail-following unmount, unmount before a pending restore lands, read stopped and restarted between unmount and remount, two-window isolation, newer-handoff precedence) and the rewritten TUI/expanded-diff round-trip tests.

## Probes & key findings

- **Non-TUI remounts currently drop the reading place.** `SessionChatModel.restoringPlace` is only set by `returnToChat` (TUI) and `restoreReadingPlace` (model init from disk). After a Work or Session switch, the model survives in `SessionTranscriptRegistry`, the view remounts with `restoringPlace == nil` and `continuityScrollTarget == nil`, and `.defaultScrollAnchor(.bottom)` lands on the tail.
- **Hide and zoom do not unmount.** `WorkCanvasHost` renders every pane in `workspace.open` inside `CanvasPlacement` at `opacity(0)` with its `lastSize`, so the `NSScrollView` and clip origin stay alive.
- **Critical probe — SwiftUI `dismantleNSView` ordering.** Probed standalone (`ScrollView` + `LazyVStack` + row and stack-background `NSViewRepresentable` markers under both `if` and `.id` replacement):
  - SwiftUI can call `dismantleNSView` on **row markers before the stack's background marker** (reproduced deterministically when the Chat sits inside a pane `VStack`).
  - Removing row markers inside `dismantleNSView` (current `TranscriptScroll.swift:32`) empties `markers` of every visible row before the background marker's `dismantleNSView` runs, causing `viewport(in: scroll, layout: false)` to return `nil`.
  - Throughout the entire `dismantleNSView` pass, dismantled row `MarkerView`s remain attached to the old `NSScrollView` (`window != nil`, `enclosingScrollView === scroll`) with their exact laid-out frames. Moving table cleanup from `dismantleNSView` to `MarkerView.viewDidMoveToWindow()` (`window == nil ? remove : add`, plus immediate removal in `dismantleNSView` only when `view.window == nil`) preserves all visible row markers during teardown regardless of dismantle order, reads the exact pre-unmount `SavedViewport`, and clears `markers` to `0` once AppKit detaches the views (including on `LazyVStack` row recycling).
  - `view.enclosingScrollView` on the dismantling background marker always identifies the outgoing `NSScrollView`, even during `.id` replacement when a new `NSScrollView` is mounted in the same window.
- **Handoff & continuity stale-viewport bug.** `SessionChatModel.applyReadingHandoff` (when `followHandoff && restoringPlace != nil`) replaces `restoringPlace` without clearing `chatViewport`, and `SessionChatView`'s restore task only cleared `chatViewport` on the `.item` branch. Tying the viewport's lifetime to `restoringPlace` (its `didSet` clears `chatViewport` when the key changes) prevents a saved pixel offset from attaching to a newer handoff or digest jump, with no per-function clears.
- **Remount restores asynchronously (read from code, not yet reproduced).** A remounted Chat lays out at the tail and jumps from `.task(id: Restore)` only once `visible.targets` is non-empty. Stepping through Works with `⌘[` can dismantle it in that gap. Every user scroll path (`chatTranscriptInteraction`, scroll-phase idle, `scrollTranscript`) goes through `setFollowingLatest`, which clears `restoringPlace`; so `restoringPlace != nil` at teardown means the saved place never landed and must not be overwritten.
- **Work and Session switches restart the read; `⌘⇧G` does not.** Under TUI the pane's host stays in `SessionTranscriptStore.hosts` as `.terminal`. Removing the last host runs `deactivate` (`stopReading`, reading marked `waitingForTranscript`); remount runs `activate` → `follow()` over cached rows.
- **Window close / `window.contentView = nil`.** Probed: `window.contentView = nil` detaches the hosting view from the window before `dismantleNSView` runs. Tests must unmount via SwiftUI state (`if` / `.id`), not `window.contentView = nil`.

## Noun inventory

| Noun | Disposition | Role |
|---|---|---|
| `SessionChatModel.saveChatViewport()` | **deleted** | Replaced by `TranscriptScroll` marker dismantle → `chatUnmounted(at:)`; call site in `WorkSessionDeckStore.setMode(.tui)` deleted with it. |
| Host-side unmount/switch hooks (~1 per host from brief) | **collapsed** | Collapsed into `TranscriptScroll`'s existing `LazyVStack` background marker so every SwiftUI unmount path is covered at zero host call sites. |
| `TranscriptScroll` | **survives** | macOS-only scroll bridge; owns weak `markers` table, `scrollView(in:)`, `hasOtherWindow(excluding:)`, and `viewport(in:layout:)`. iOS `#else` stub accepts the same `marker(for:unmounting:)` signature as a no-op `EmptyView()`. |
| `TranscriptScroll.Marker` / `MarkerView` | **survives** | Attaches `ChatTimelineTarget` to row views and an `unmounting:` callback to the `LazyVStack` container; `MarkerView.viewDidMoveToWindow()` owns `markers` add/remove so teardown order cannot drop rows. |
| `SessionChatModel.SavedViewport` | **survives** | Target (`ChatTimelineTarget`) + `deltaY` pixel offset within that target. |
| `SessionChatModel.chatViewport` | **survives** | Pixel refinement of the pending restore. Only non-nil while `restoringPlace != nil`; `restoringPlace`'s `didSet` is the single place that clears it. Folding both into one `(place, viewport?)` value was considered and left: same behavior for about ten renamed sites. |
| `SessionChatModel.restoringPlace` | **survives** | Existing `@Observable` `ChatItemKey?` that arms `continuityScrollTarget` on remount; now also armed by `chatUnmounted(at:)`, and owns `chatViewport`'s lifetime through `didSet`. |
| `SessionChatModel.detachedReadingPlace` | **survives** | Fallback chain `restoringPlace ?? lastVisibleKey ?? lastReportedPlace ?? lastSeenKey` while detached from tail. |
| `SessionChatModel.chatUnmounted(at:)` | **survives** (new) | Single model entry point for Chat unmount: when no restore is pending and `detachedReadingPlace` exists, arms `restoringPlace` then `chatViewport`; otherwise changes nothing. Does not touch `tuiEntry`. |
| `SessionChatModel.tuiEntry` | **survives** | Tracks TUI entry scrollbar state for `returnToChat`; untouched by `chatUnmounted` (so synchronous `enterTerminal` before dismantle is preserved) and cleared in `returnToChat`'s `defer`. |
| `SessionChatModel.returnToChat(offset:atBottom:viewport:)` | **survives** | TUI-only return policy: jump to latest if TUI reached bottom, match terminal passage if TUI scrolled, else keep armed `chatViewport` + `restoringPlace`. |
| `SessionChatView.restoredViewport` | **survives** | Local `@State` holding `SavedViewport` while `LazyVStack` settles row geometry via `onGeometryChange`. |

Migration-only pieces: none (in-memory Swift UI/model change; no schema, storage, or wire DTO changes).

## Design

### `TranscriptScroll` (`swift/Loopflow/Views/Chat/TranscriptScroll.swift`)

- `MarkerView` keeps `weak var table: NSHashTable<MarkerView>?` and updates membership in `viewDidMoveToWindow()` (`if window == nil { table?.remove(self) } else { table?.add(self) }`).
- `marker(for target: ChatTimelineTarget? = nil, unmounting: ((SessionChatModel.SavedViewport?) -> Void)? = nil) -> some View` passes `self` and `unmounting` into `Marker.Coordinator` (refreshed in `updateNSView`).
- `Marker.dismantleNSView(_ view:coordinator:)`:
  1. If `let unmounting = coordinator.unmounting`, `let scroll = view.enclosingScrollView`, and `!coordinator.scroll.hasOtherWindow(excluding: scroll)`: call `unmounting(coordinator.scroll.viewport(in: scroll, layout: false))`.
  2. If `view.window == nil`: remove `view` from `markers` (handles views dismantled before ever joining a window).
- `viewport(in scroll: NSScrollView, layout: Bool) -> SessionChatModel.SavedViewport?`:
  - `if layout { scroll.layoutSubtreeIfNeeded() }`
  - Scans `markers.allObjects` where `view.enclosingScrollView === scroll`, `let target = view.target`, computes topmost intersecting row's `deltaY`.
  - Existing `var viewport` delegates to `mountedScrollView.flatMap { viewport(in: $0, layout: true) }`.
- `hasOtherWindow(excluding scroll: NSScrollView) -> Bool`:
  - Returns `true` iff any marker in `markers` has `window != nil && window !== scroll.window && enclosingScrollView != nil`.
  - A replacement `NSScrollView` in the *same* window (e.g. `.id` change) has `window === scroll.window` and does not block saving.
- iOS `#else` stub updates `marker(for:unmounting:)` to accept the same optional callback and return `EmptyView()`.

### `SessionChatModel` (`swift/Loopflow/Views/Chat/SessionChatModel.swift`)

```swift
var restoringPlace: ChatItemKey? {
    didSet { if restoringPlace != oldValue { chatViewport = nil } }
}

func chatUnmounted(at viewport: SavedViewport?) {
    // A restore that never landed is still the place; any scroll would have cleared it.
    guard restoringPlace == nil, let place = detachedReadingPlace else { return }
    restoringPlace = place   // didSet clears the old viewport first
    chatViewport = viewport
}
```

- `detachedReadingPlace` is already `nil` while following latest, and `setFollowingLatest` leaves no viewport behind, so the following case needs no branch.
- No `chatViewport = nil` in `followContinuity(to:)` or `applyReadingHandoff(_:follow:)`: both assign `restoringPlace`. Delete the explicit clear in `setFollowingLatest(_:)` too.
- A handoff that names the same item keeps the offset; a different item drops it.

### `SessionChatView` (`swift/Loopflow/Views/Chat/SessionChatView.swift`)

- Container background marker (line 493): `.background { model.transcriptScroll.marker(unmounting: model.chatUnmounted) }`.
- Restore `.task(id: Restore)`: drop the now-redundant `model.chatViewport = nil` inside `if case .item = target` (`model.followContinuity(to: target)` sets `restoringPlace = nil`, whose `didSet` clears it, after `saved` was captured in `timeline(hasOlder:)`).

## Source of truth & affected surfaces

- **Canonical state:** `SessionChatModel` (owned per `(machineId, sessionId, task)` in `SessionTranscriptRegistry`) holds `isFollowingLatest`, `detachedReadingPlace`, `restoringPlace`, and in-memory `chatViewport`. `TranscriptScroll` holds the weak marker table for active macOS `NSScrollView`s.
- **Affected surfaces & callers:**
  - `SessionChatView` (`swift/Loopflow/Views/Chat/SessionChatView.swift`) — shared view; wires the unmount callback and consumes `restoringPlace` + `chatViewport` on remount.
  - `WorkSessionDeckView.swift` (`WorkSessionDeckStore`, `WorkSessionPane`) — removes `model.saveChatViewport()` in `setMode(.tui)`. All Desktop unmount transitions (`WorkWindowView` `.id(selection)`, `WorkPanes.show`, `WorkPanes.openBeside`, `showsTerminal`) flow through `SessionChatView` unmount automatically.
  - `SessionChatContainerView.swift` (iOS) — unaffected; compiles against the updated no-op `#else` stub in `TranscriptScroll`.
  - `docs/surfaces.md` — updated (exact Chat scroll position across Work/Session switches, **Open beside**, **⌘⇧G**, pane hide, rapid **⌘[** / **⌘]** steps, two-window behavior, and in-memory vs. relaunch scope).
- **Absent & fallback states:**
  - `isFollowingLatest == true` or no reading place (e.g. checkout-only Chat with no messages) → `detachedReadingPlace == nil`, nothing armed → remount lands at tail.
  - Unmounted again before the restore landed → `restoringPlace` still set → saved place and offset kept as they were.
  - No visible row markers at dismantle → `chatViewport = nil`, `restoringPlace = place` → graceful passage-level fallback.
  - Saved target removed/aged out before remount → `saved == nil` → existing `.task` falls back to `position.scrollTo(id: .row(target), anchor: .bottom)`.
  - Two windows on one Session → dismantling window skips save so the live window's `@Observable restoringPlace` is not triggered.
  - App restart → `chatViewport` is in-memory only; relaunch restores persisted `ChatItemKey` via `SessionChatStateStore`.

## Boundaries & security

- **Latency & scale:** `viewport(in: scroll, layout: false)` inspects only mounted `MarkerView`s in that `NSScrollView` (tens of lazy rows) with no forced layout pass (`< 1 ms` on `@MainActor`).
- **Memory:** Zero new persistent state; reuses the single `SavedViewport?` slot. `NSHashTable.weakObjects()` plus `viewDidMoveToWindow()` cleanup prevents detached marker accumulation during scrolling or switches.
- **Security:** Pure local UI scroll-state change. No auth, secrets, network/outbound data, persistence, or untrusted input involved; `lf security-review` is not needed.

## What goes

- Delete `SessionChatModel.saveChatViewport()` in `swift/Loopflow/Views/Chat/TranscriptScroll.swift`.
- Delete `model.saveChatViewport()` in `WorkSessionDeckStore.setMode(.tui)` in `swift/LoopflowMac/Work/WorkSessionDeckView.swift`.
- Delete `coordinator.remove(view)` from `TranscriptScroll.Marker.dismantleNSView` (replaced by `MarkerView.viewDidMoveToWindow()` + `view.window == nil` guard).
- Delete the `.item`-only `model.chatViewport = nil` in `SessionChatView.swift` and the one in `setFollowingLatest(_:)` (superseded by `restoringPlace`'s `didSet`). The test at `SessionChatViewTests.swift:340` assigns `chatViewport` directly; arm `restoringPlace` first there.
- Replace the two manual `model.saveChatViewport()` calls in `SessionChatViewTests` (`findAndFocusReturnFromInsideAnExpandedDiff`, `terminalRoundTripRestoresTheExactChatOffset`) with real SwiftUI unmounts.
- **Exclusions (follow-ups, not this Task):**
  - Re-anchoring to the same row on pane/window resize (zoom width change, split divider drag, window resize) — resize trigger, not an unmount.
  - Closing and reopening a Work window (`⌘W`).
  - iOS pixel-offset viewport capture (`TranscriptScroll` is macOS-only).

## Passes

1. **Core unmount hook & failing-first test (riskiest pass).** Add `unmountingChatRestoresTheExactOffset(arguments: [.removed, .reidentified])`, a tail-following unmount test, and a test that unmounts a remounted Chat before its restore settles and expects the original offset on the next mount, in `SessionChatViewTests` (confirming failure at HEAD). Implement `MarkerView.viewDidMoveToWindow()` cleanup, `viewport(in:layout:)`, `marker(for:unmounting:)`, `SessionChatModel.chatUnmounted(at:)`, and wire `SessionChatView`. Verify green via `scripts/test_desktop.sh --filter SessionChatViewTests`.
2. **Delete `saveChatViewport`, harden edge cases, and update docs.** Delete `SessionChatModel.saveChatViewport()` and its `WorkSessionDeckStore.setMode(.tui)` call; add `hasOtherWindow(excluding:)` skip; move the `chatViewport` clear into `restoringPlace`'s `didSet` and delete the manual clears; rewrite `findAndFocusReturnFromInsideAnExpandedDiff` and `terminalRoundTripRestoresTheExactChatOffset` to unmount through SwiftUI; add two-window isolation and newer-handoff tests; add one required test where the transcript read stops and restarts between unmount and remount (through `SessionTranscriptStore.deactivate`/`activate` with a fake query, or a `WorkPage` Session switch if fixtures carry a transcript) and the offset is still exact; update `docs/surfaces.md`.
3. **Verification & visual check.** Run `scripts/test_desktop.sh --filter 'SessionChatViewTests|SessionChatModelTests|DesignDisciplineTests|DesignRatchetTests'`, run `scripts/check_swift_multiplatform_boundaries.py`, render and inspect Desktop screenshots (`uv run python scripts/loopflow-dev.py screenshots`) across Loopflow Dark, Loopflow Light, and Terracotta, and verify the interactive demo behavior.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. `WindowHeader`, `PaneHeader` (≤ 38 pt, ≤ 3 trailing controls), and resting `72–76 pt` `Composer` (unmounted under TUI) are unchanged.
- **Hierarchy.** Unchanged (`Heading > Content > Control/Metadata`, `sidebarFirstControl.minY == topRowStage.minY`). The only visible change is that the transcript rests at the exact previous line after remounting.
- **Surfaces and themes.** No new `LoopflowDesign` primitives, surfaces, or colors; neutral across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect the rendered Chat PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm nothing shifted at rest; behavioral restore is verified by `SessionChatViewTests` and the Desktop walkthrough.

## Deferred findings

From concept review (plan stage, `.lf/scratch/concept-review.html`). None blocks `implement`; `ship-review` decides each.

- **Teardown capture depends on undocumented SwiftUI ordering.** Rows stay attached during `dismantleNSView` in the spike, but nothing documents it. Alternative: capture at scroll idle and after paging keys, with no teardown hook, which would also cover `⌘W` but goes stale when layout moves the clip without a scroll. Kept the probed approach; failure mode is passage-level restore. The `if` and `.id` unmount tests are the tripwire.
- **Two answers to "mounted elsewhere".** `hasOtherWindow(excluding:)` reads marker windows; `SessionTranscriptStore.hosts` already counts hosts. Not merged: the model does not know its store, and `onDisappear` vs `dismantleNSView` order is unprobed. Separate outcome, about a day.
- **Stale comment or stale probe.** `SessionTranscriptStore.swift:105` says zoom mounts a replacement host; the probe in this plan says zoom keeps the pane mounted. Check during the Desktop walkthrough and fix whichever is wrong.
- **`⌘W` and reopen lands on the tail while detached.** Arming the restore on mount (unmount only records pixels) would give passage-level restore after window close and make a failed capture harmless. The shared view also mounts on iOS, so that path needs its own check. Separate outcome.
