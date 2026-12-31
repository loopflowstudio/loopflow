# Save Chat viewport across panel switches and unmounts

Task `eb3867`, follow-up to `7cd87d` (PR #2473). Indivisible change, one PR, Desktop only.

## Outcome & demo

Scrolling up in a Chat (into messages or an expanded checkout diff), leaving it via any unmount—Work switch (sidebar, history, `⌘K` palette), pane Session switcher, `"Open beside"` displacement, or `⌘⇧G` to TUI—and coming back lands on the exact same line at the exact same pixel offset. Leaving while following the latest message still returns to the tail.

**Interactive demo:** Open a long Chat, expand a checkout diff, scroll into its middle. Switch to another Work from the sidebar and back: the same diff line sits at the same height. Repeat via the pane header Session switcher and `⌘⇧G`. Scroll to the tail, switch away and back: still on the tail.

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter 'SessionChatViewTests|SessionTranscriptStoreTests.switchingWorkOrSession'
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

## Implementation after compression

- The stack and rows use `TranscriptScroll.Marker` with a weak model reference
  on the AppKit view. Only the stack has no row target. It calls
  `prepareChatRestore(in:)` on dismantle using the outgoing scroll view.
  The mobile marker remains an empty view.
- `SessionChatModel.pendingRestore` holds the reading key and optional pixel
  offset together. A pending restore wins over the temporary tail layout.
  A different handoff key replaces the pair. TUI return uses the same path
  without a scroll view when it has no new destination.
- Another window on the same model skips capture to avoid moving the reader
  there. Loss of the saved row falls back to the passage. Following latest
  has no detached place to restore.
- No changes to storage, schema, wire types, or host navigation. Pane resize,
  window close, and mobile pixel capture remain separate work.

## Passes

1–3. Built and verified in `63a69b14a1`. The outgoing scroll view supplies the only viewport measurement. Without the pending-restore guard, rapid navigation replaced row 44 at 20 pt with row 60 at 16 pt. Both Work history and Session switching passed through a real offscreen WorkWindowView with a fixture read restart. All 103 focused checks passed (`.lf/scratch/viewport-final.log`), as did Swift platform boundaries. Inspected `.lf/scratch/screenshots/desktop-chat-narrow-*.png` across all three themes. Expanded diff and TUI return were exercised headlessly, with native interactive walkthrough left to review. Guide already updated in `75ae9e92ca`.

4. Compression removed the unmount callback and coordinator, unified pending restore state, and reduced the test mount to one optional identity. All 10 focused tests passed across 3 suites (`.lf/scratch/compress-tests.log`).

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. `WindowHeader`, `PaneHeader` (≤ 38 pt, ≤ 3 trailing controls), and resting `72–76 pt` `Composer` (unmounted under TUI) are unchanged.
- **Hierarchy.** Unchanged (`Heading > Content > Control/Metadata`, `sidebarFirstControl.minY == topRowStage.minY`). The only visible change is that the transcript rests at the exact previous line after remounting.
- **Surfaces and themes.** No new `LoopflowDesign` primitives, surfaces, or colors; neutral across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect the rendered Chat PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm nothing shifted at rest; behavioral restore is verified by `SessionChatViewTests` and the Desktop walkthrough.

## Review targets

None open. Built concept review pass 1 (`.lf/scratch/concept-review.html`) at `dbc7a48725`: pending restore is one value, the scroll bridge owns leaving, and the focused suites pass. Native interactive walkthrough is left to a person.

## Deferred findings

From concept review (`.lf/scratch/concept-review.html`). None blocks the outcome; `ship-review` decides each.

- **Teardown capture depends on undocumented SwiftUI ordering.** Rows stay attached during `dismantleNSView`, but nothing documents it. Alternative: capture at scroll idle and after paging keys, with no teardown hook, which would also cover `⌘W` but goes stale when layout moves the clip without a scroll. Kept as built; failure mode is passage-level restore. The `if` and `.id` unmount tests are the tripwire.
- **Two answers to "mounted elsewhere".** `hasOtherWindow(excluding:)` reads marker windows; `SessionTranscriptStore.hosts` already counts hosts. Not merged: the model does not know its store, and `onDisappear` vs `dismantleNSView` order is unprobed. The window-scoped check relies on `WorkPanes.open` never holding one Session twice. Same gap, older than this branch: `returnToChat` in one window arms the shared restore with no window check, so a second window on that Chat jumps to the last reported row. Separate outcome, about a day.
- **`⌘W` and reopen lands on the tail while detached.** Arming the restore on mount (unmount only records pixels) would give passage-level restore after window close and make a failed capture harmless. The shared view also mounts on iOS, so that path needs its own check. Separate outcome.
