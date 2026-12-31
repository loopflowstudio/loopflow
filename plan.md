# Hold every Notice while it is being read; three lines on Desktop too

Follow-up to PR #2479 (519cb4), which raised iPhone Notice text to three lines.
Indivisible change, one PR, `desktop` flow.

## Problem

A refusal Notice lives six seconds. Two things still cut the reading short:

1. **The pause only works when there is a diagnostic.** Hovering (Desktop) or
   touching (iPhone) a Notice pauses its expiry only if it carries machine
   text. The pause was built so the diagnostic could be copied; a three-line
   refusal with no diagnostic is just as long to read and vanishes under the
   finger.
2. **Desktop shows one line.** A Notice without a diagnostic is capped at one
   line on macOS (two with one). The refusal sentence is
   `<Work title> couldn't be <verb>: <reason>` — the reason comes last, so it is
   what gets truncated.

## Observations

- Measured (CoreText, Atkinson Hyperlegible Next 13 pt, the Notice font): at the
  Work window's minimum width of 840 pt the text gets 840 − 2·20 (margins) −
  16 − 12 (pill padding) = **772 pt**. Real sentences that exceed it:
  - this Task's title + "This file needs an active Workspace on Studio Mac." → 793 pt
  - its parent's title + "Work is unavailable for this action." → 779 pt
  - a 64-character title + "There are open children." → 659 pt (fits)
  So one line clips for ordinary long titles with a medium reason, at minimum
  width. The Work Memory window (min 550 pt → 482 pt of text) clips far sooner.
  This is arithmetic, not a render; the capture below confirms it.
- `NoticeLayout` claims only the width the text uses, so short Notices do not
  change size when the cap rises.
- `NoticeCenter.setHeld` already ignores anything but the current event, so
  standing conditions are unaffected by a wider hold.
- The iPhone recognizer already recognises simultaneously and does not cancel
  touches, so the action button ("Undo", "Open") keeps working on Notices that
  newly get the hold — it already does on diagnostic ones.
- The existing iOS hold test calls `NoticeHold.changed` directly, so it passes
  whether or not the gesture is attached. It does not protect this change.

## What to build

**Hold.** `NoticeHold` in `swift/Loopflow/Services/NoticePresentation.swift`
loses both `notice.machine != nil` checks:

```swift
// macOS
content.onHover { center.setHeld($0, for: notice.id) }
// iOS
content.gesture(self)
```

No new predicate replaces the guard: every event Notice pauses while hovered or
touched and gets a fresh six seconds on release.

**Line limit.** In `NoticePill` (`swift/Loopflow/Services/Notice.swift`) the
`#if os(iOS)` around the text collapses to one shared `.lineLimit(3)`. The
macOS-only `notice.machine == nil ? 1 : 2` goes. The diagnostic keeps its own
three-line cap.

No data structure, wire, or token changes.

## Visual Intent

- **Chrome budget.** None added or removed. The Notice stays one floating pill
  20 pt above the window's bottom edge; it grows upward by at most two text
  lines (≈ 34 pt) and only when the sentence needs them.
- **Hierarchy.** Unchanged: the pill is the single transient element over the
  stage. With three lines the reason (the part after the colon) is what becomes
  readable; the action button stays vertically centred beside the text.
- **Surfaces and themes.** Reuses `NoticePill` as is — `.surfaceElement` ground,
  1 pt border, `CornerRadius.row`, `Typography.text`. No colour, no new
  primitive.
- **Visual verification.** New Desktop capture of a Work window at 840 pt width
  showing a refused completion whose sentence exceeds 772 pt, in Loopflow Dark,
  Loopflow Light and Terracotta; plus the catalog `NoticePill` specimen.
  Inspect: reason fully visible, pill inside the window margins, nothing
  truncated before line three. iPhone `notice-*` captures from #2479 re-run
  unchanged.

## Demo

Desktop: in a Work window at minimum width, complete a long-titled Task that
has open children. The Notice wraps to two lines and shows the whole reason.
Rest the pointer on it: it stays past six seconds. Move away: it leaves six
seconds later. iPhone: same refusal, finger down on the Notice keeps it.

## Verify

- `scripts/test_desktop.sh --filter WorkPaletteTests` — `noticeSize` rewritten:
  a long plain Notice at `widthLimit: 520` is taller than a short one; four
  lines are no taller than three, with and without a diagnostic. (Today's
  `wrapped.height == full.height` uses a two-line `full` and fails once text
  can reach three; `full` becomes three lines.)
- `scripts/test_desktop.sh --filter PendingChangesTests` —
  `diagnosticHoverRestartsExpiryOnlyForTheCurrentEvent` renamed and run over
  Notices with and without a diagnostic.
- iOS `WorkActionsTests`: rename the two `testDiagnosticHold…` tests; add one
  that hosts a `NoticePill` for a plain Notice and finds a
  `NoticeTouchHoldRecognizer` in the hosted view tree. This is the test that
  fails if the guard returns.
- `uv run python scripts/loopflow-dev.py screenshots` and `--catalog`; read the
  PNGs named in Visual Intent.

## Slices (riskiest first)

1. **Desktop capture of the clip.** Add a harness surface (group `desktop`,
   Work window, viewport 840 × 560) that posts
   `store.triageFailure("completed", …)` for a long-titled fixture Work. Capture
   before the limit change to see the truncation, after to see the wrap.
2. **Line limit** + `noticeSize`.
3. **Hold** + the three tests.
4. Screenshots across the three themes.

## Risks

- **Finding the recognizer in a test.** Where SwiftUI attaches a
  `UIGestureRecognizerRepresentable` in the UIKit tree is not something this
  design verified. If it is not reachable from the hosting view, fall back to a
  Simulator touch on the plain Notice; do not reintroduce a testable predicate
  just to have something to assert.
- **Desktop hover on the child panel.** Hover already reaches diagnostic
  Notices through the non-activating panel; the plain path uses the same view,
  but confirm once in a running app since offscreen captures render inline, not
  in the panel.
- **Panel height.** The panel sizes from `intrinsicContentSize`; a taller pill
  should need nothing, and the capture will show if it does.

## Delete — do not maintain

- Both `notice.machine != nil` branches in `NoticeHold`, including the iOS
  `if/else` body.
- The `#if os(iOS)` / `#else` line-limit fork in `NoticePill`.
- "diagnostic" in the hold tests' names and the two-line `full` fixture in
  `noticeSize`.

Survives: `NoticeTouchHoldRecognizer` and its touch-sharing settings, the
diagnostic's own three-line cap and Copy, `setHeld`'s current-event check.

## Not in this change

A reason longer than three lines is still truncated and shown nowhere else.
