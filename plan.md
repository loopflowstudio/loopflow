# Save the Chat reading place whenever Chat unmounts

Task eb3867, follow-up to 7cd87d (PR #2473). Indivisible change, one PR, Desktop only.

## Problem

Scroll up in a Chat, leave it, come back: the same lines should be under the
same pixels. Today that holds only for the ⌘⇧G round trip through TUI, because
`WorkSessionDeckStore.setMode(.tui)` is the only caller of `saveChatViewport()`.

## Observations (code at de5df7c913)

- **Nothing arms a restore on a non-TUI remount.** `restoringPlace` is set by
  `returnToChat` (TUI) and by `restoreReadingPlace` (model init, from disk).
  After a Work switch the model survives in `SessionTranscriptRegistry`, the
  view remounts with `restoringPlace == nil`, `continuityScrollTarget` is nil,
  and `.defaultScrollAnchor(.bottom)` wins. The brief says this case "restores
  to the turn passage"; from the code it lands on the tail and the tail then
  overwrites `lastVisibleKey`. Not run in the app — slice 1's failing test
  settles which.
- **What unmounts a Chat on Desktop:** canvas change (`WorkWindowView` keys
  `WorkPage` with `.id(selection)`; reached from `navigate`, history, palette),
  swapping the Session in a pane (`WorkPanes.show` replaces `open[index]`),
  `openBeside` displacing the second pane, and Chat → TUI.
- **Hide and zoom do not unmount.** `WorkCanvasHost` keeps every pane in
  `workspace.open` mounted at opacity 0 with its last size, so the scroll view
  and its offset survive. The brief lists them; they need no save. (Zoom does
  rewrap text in the pane that grows — a resize problem, see follow-ups.)
- **iOS has no saved viewport.** `TranscriptScroll` is macOS-only.
- **Spike** (`.lf/scratch/spike/unmount.swift`, standalone, `swiftc` + run):
  ScrollView + LazyVStack + representable markers, unmounted by `if` and by
  `.id` change. In both, at `dismantleNSView` of the stack's background marker
  the old scroll view is in its window with rows laid out: the computed
  viewport equals the one read before the flip (`row 120 delta 26.5`).
  `.onDisappear` matched too. `viewWillMove(toWindow: nil)` is too late under
  `.id`: the lookup found the *replacement* scroll view (`row 183`).

## What to build

The model's own marker reports the unmount. No host call sites.

`TranscriptScroll`'s targetless marker (the one behind the `LazyVStack`,
`SessionChatView.swift:493`) exists exactly as long as the scroll content does.
Its `dismantleNSView` computes the viewport from **that view's own**
`enclosingScrollView` — never the "any mounted scroll view" lookup, which is
ambiguous while a replacement is mounted — and hands it to the model.

```swift
// TranscriptScroll
func marker(for target: ChatTimelineTarget? = nil,
            unmounting: ((SessionChatModel.SavedViewport?) -> Void)? = nil) -> some View
private func viewport(in scroll: NSScrollView, layout: Bool) -> SessionChatModel.SavedViewport?
//   `viewport` (tests, mounted reads) = viewport(in: mountedScrollView, layout: true)
//   dismantle path passes layout: false — the last laid-out frame is what was read,
//   and forcing layout inside SwiftUI teardown is asking for trouble.

// SessionChatModel
func chatUnmounted(at viewport: SavedViewport?) {
    guard !isFollowingLatest else { chatViewport = nil; return }
    chatViewport = viewport
    restoringPlace = detachedReadingPlace   // what returnToChat already falls back to
}
```

View: `.background { model.transcriptScroll.marker(unmounting: model.chatUnmounted) }`.

Remount needs no new code: `restoringPlace` yields an `.item` continuity
target, the existing `.task(id: Restore)` materializes the saved target,
anchors to `deltaY`, and clears both fields. A target that left the loaded
list falls back to the passage, as #2473 already tests.

`SavedViewport` and `chatViewport` are unchanged: still one pending restore,
consumed on use.

## Constraints

- **Two windows, one Session.** One model backs both. If another scroll view
  of this model is still in a *different* window when one unmounts, skip the
  save entirely: arming `restoringPlace` would scroll the window still being
  read. A replacement in the *same* window does not block the save.
- **TUI path.** `enterTerminal` may call `enteredTerminal` synchronously inside
  `setMode`, before SwiftUI dismantles Chat, so the unmount save must not touch
  `tuiEntry`. `returnToChat` already clears it in a `defer`.
- **Stale viewport after a handoff wins.** When a newer handoff replaces
  `restoringPlace`, the restore task takes the non-`.item` branch and leaves
  `chatViewport` set. Clear it there so it cannot attach to a later restore.
  (Pre-existing for TUI; every unmount now reaches it.)
- Following latest saves nothing and returns to the tail.
- In memory only; an app restart restores the persisted passage, as today.

## Delete — do not maintain

- `SessionChatModel.saveChatViewport()` (public) and its call in
  `WorkSessionDeckStore.setMode(.tui)`. The dismantle covers TUI too. Its
  `tuiEntry = nil` goes with it.
- The two explicit `model.saveChatViewport()` calls in `SessionChatViewTests`
  (`findAndFocusReturnFromInsideAnExpandedDiff`,
  `terminalRoundTripRestoresTheExactChatOffset`): rewrite both to unmount
  through SwiftUI, which is what they claim to cover. `window.contentView = nil`
  does not dismantle synchronously, so it cannot stand in.

Must survive: `returnToChat`'s terminal-moved branches (jump to latest, match
terminal text) still override the armed place.

## Demo

Open a long Chat, expand a checkout diff, scroll into its middle. Switch to
another Work from the sidebar and back: the same diff line sits at the same
height. Repeat by swapping the pane's Session in the header switcher and back,
and with ⌘⇧G. Scroll to the tail, switch away and back: still on the tail.

## Verify

```bash
scripts/test_desktop.sh --filter SessionChatViewTests
```

- New: `unmountingChatRestoresTheExactOffset(arguments: [.removed, .reidentified])`
  — host `SessionChatView` under an `@Observable` flag, page up, record the
  clip origin, flip the flag (`if` / `.id`), expect `chatViewport != nil`
  before any remount, flip back, expect the origin within 0.5 pt. Fails at
  HEAD (first half proves the hook, second half the armed restore).
- New: at the tail, unmount → `chatViewport == nil`, remount shows the last row.
- New: two hosts of one model in two windows; unmounting one leaves the other's
  clip origin and `restoringPlace` untouched.
- Rewritten TUI and expanded-diff tests still pass.
- One `WorkPage`-level test through the Session switcher if the existing
  `CompanionFixture` can carry a transcript; otherwise the model-view tests
  stand and QA covers the host.

## Slices (riskiest first)

1. Failing SwiftUI-unmount test; marker dismantle → `chatUnmounted`; green.
2. Delete `saveChatViewport` and the deck call; move TUI tests onto real unmounts.
3. Two-window skip and handoff clear, each with its test.
4. Desktop QA walkthrough of the demo; screenshots.

About 60 production lines changed, net near zero; ~120 test lines.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed.
- **Hierarchy.** Unchanged. The only visible difference is where the
  transcript rests after a remount.
- **Surfaces and themes.** No new primitives or colors; nothing theme-dependent.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`
  and inspect the Chat PNGs in Loopflow Dark, Loopflow Light, and Terracotta to
  confirm nothing moved at rest. Static captures cannot show the restore; the
  tests above and the QA walkthrough carry that.

## Follow-ups (not this Task)

- Re-anchor to the same row when a pane resizes (zoom, split drag, window
  resize) — same `SavedViewport`, different trigger.
- Closing and reopening a Work window: models outlive the window; whether
  SwiftUI dismantles before the window is gone is untested.
