# Hold non-diagnostic Notices and unify Desktop refusal line limit

Follow-up to PR #2479 (`519cb4`), which raised iPhone Notice text to three lines.
Earlier PRs (`#2468`, `#2472`, `#2476`, `#2479`) introduced and adjusted two
diagnostic-only forks (`if notice.machine != nil` in `NoticeHold`, and
`notice.machine == nil ? 1 : 2` on macOS). This change deletes both forks so
Desktop and iPhone share one Notice behavior. One PR on the `desktop` flow.

## Outcome & demo

- **Outcome:**
  1. Every event Notice pauses its 6-second expiry while hovered (Desktop) or
     touched (iPhone) and restarts a fresh 6 seconds on release — whether or
     not it carries a machine diagnostic.
  2. Desktop `NoticePill` wraps text up to 3 lines (`.lineLimit(3)`), matching
     iPhone, so refusal reasons at the end of
     `<Work title> couldn't be <verb>: <reason>` are not clipped at narrow
     window widths (840 pt Work window, 550 pt Work Memory window).
  3. Desktop's inline fallback (used before the floating child panel attaches
     and in offscreen captures) keeps `Spacing.xl` horizontal margins. The
     macOS `NoticePresentation` owns that inset beside `NoticeWindowHost`'s
     `bounds.width - Spacing.xl * 2` budget; `Notice.swift` gains no `#if`.
     Also, `NoticePill`'s action button shares `.layoutPriority(1)` on
     both platforms so 2–3 line Notices with actions ("Undo", "Open") wrap the
     message rather than truncating the button.
  4. `docs/surfaces.md` (the "Changes show at once" Notice paragraph) says any
     Notice stays while hovered on Desktop or touched on iPhone, wraps long
     messages up to three lines on both devices, and keeps Copy with the
     diagnostic.

### Updated docs

- `docs/surfaces.md` (updated in `write-docs`)
- **Interactive demo:** In a Desktop Work window at its 840 pt minimum width,
  complete an unticketed long-titled Task whose refusal exceeds 772 pt (for
  example, a parent with open children: `"<title> couldn't be completed: <id>
  has open children; pass --children rehome or --children abandon"`). The
  Notice wraps to 2 lines and shows the whole reason inside the 20 pt window
  margins. Rest the pointer on it: it stays past 6 seconds; move away: it
  leaves 6 seconds later. On iPhone, the same refusal stays up while touched.
- **Headless acceptance check:**
  - `scripts/test_desktop.sh --filter 'WorkPaletteTests|PendingChangesTests|DesignDisciplineTests|DesignRatchetTests'`
  - `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests`
  - `uv run python scripts/loopflow-dev.py screenshots` and `--catalog`, then
    inspect `desktop-work-notice-refusal-narrow-*.png`,
    `desktop-memory-save-sheet-*.png`, catalog `NoticePill`, and iOS
    `notice-*.png` in Loopflow Dark, Loopflow Light, and Terracotta.

## Probes & verified facts

1. **`NoticeView.inline` margin mismatch on macOS (`Notice.swift:163-172` vs
   `NoticePresentation.swift:117`).** In a live macOS window, `NoticeWindowHost`
   sets `pill.widthLimit = bounds.width - Spacing.xl * 2` (800 pt at an 840 pt
   window → 772 pt text room after `Spacing.lg` + `Spacing.md` pill padding).
   `NoticeView.inline` (rendered when `!hasWindow`, including every
   `OffscreenSnapshot` capture) only applied `.padding(.bottom, Spacing.xl)`
   with no horizontal padding (812 pt text room, flush against edges). Padding
   the fallback in the macOS `NoticePresentation.body`
   (`if !hasWindow { content.padding(.horizontal, Spacing.xl) }`) makes
   offscreen captures reproduce the live panel's 772 pt text budget and 20 pt
   side margins, with the inset owned in one file. A capture never renders the
   panel itself; `WorkPaletteTests.noticeSize` is the panel-path proof.
2. **Fixture Work naming (`WorkScopes.swift:6`, `WorkStore.swift:327`).**
   `WorkStore.triageFailure` calls `projection.title(for: .work(id))`, which
   returns `Work.displayName` (`shortName ?? title`). Every Work in
   `contract_work.json` / `WorkFixtureTransport` sets a short `short_name`, so
   the new Desktop refusal scene must clear `short_name` and set a realistic
   long `title` (64 chars) on the fixture Work, then fail `completeWork` via
   `WorkFixtureTransport.handleTriageWrites`.
3. **Refusal sentence length (`rust/loopflow-storage/src/sqlite/children.rs:659`).**
   CoreText measurement (Atkinson Hyperlegible Next 13 pt) against 772 pt text
   room at 840 pt width: a 64-char title + `"There are open children."` is
   659 pt (fits on 1 line), whereas the real Rust open-children refusal
   `"<id> has open children; pass --children rehome or --children abandon"` or
   `"Work is unavailable for this action."` (779 pt) / `"This file needs an
   active Workspace on Studio Mac."` (793 pt) clips on 1 line. Use a realistic
   > 772 pt refusal in the capture.
4. **Capture placement.** `writesDetailedTwoTimesPNGInEachTheme` checks PNG
   size and per-theme backgrounds on every run and cannot see a clipped
   sentence, so the new surface goes in `Surface.all` (rendered only by
   `loopflow-dev.py screenshots`), not `Surface.detailed`.
5. **Testability of `NoticeHold` without test-only production hooks.**
   - `ViewInspector 0.10.5` (`InteractionModifiers.swift:117`) has `callOnHover`
     commented out (`/* Not supported */`), so macOS cannot drive `.onHover`
     via ViewInspector. Deleting `if notice.machine != nil` leaves macOS
     `NoticeHold.body` as a single branchless line
     `content.onHover { center.setHeld($0, for: notice.id) }`; `PendingChangesTests`
     covers `NoticeCenter.setHeld` / `expire` for both plain and diagnostic
     Notices.
   - On iOS, `SimulatorCapture.swift` already mounts views into a real
     `UIWindow` (`withWindow` / `capture(..., interact:)`) and walks subviews
     with `firstView`. `WorkActionsTests` can host a plain `NoticePill`
     (`machine: nil`) in a `UIWindow` and assert a `NoticeTouchHoldRecognizer`
     is attached in the hosted view tree (and run
     `testHoldRestartsExpiryOnReleaseOrCancellation` over both `machine: nil`
     and `machine: "database is locked"`).

## Noun inventory

| Noun | Location | Fate | Distinct behavior / notes |
|---|---|---|---|
| `Notice` | `swift/Loopflow/Services/Notice.swift` | survives | Event/condition payload (`text`, optional `machine`, optional `action`); unchanged. |
| `NoticeCenter` | `swift/Loopflow/Services/Notice.swift` | survives | Owns single active `event`, `conditions`, `held`, `posted`, `setHeld(_:for:)`, `expire(_:)`. `setHeld` already ignores standing conditions (`guard event?.id == id`). |
| `NoticeView` | `swift/Loopflow/Services/Notice.swift` | survives | Hosts `NoticePresentation` and `inline` fallback; unchanged. |
| `NoticePill` | `swift/Loopflow/Services/Notice.swift` | survives | Shared floating pill; collapses line-limit fork to `.lineLimit(3)` and shares `.layoutPriority(1)` on the action button. |
| `NoticeLayout` | `swift/Loopflow/Services/Notice.swift` | survives | Proposes `widthLimit ?? proposal.width` and claims only intrinsic text size so short Notices stay compact. |
| `NoticeHold` | `swift/Loopflow/Services/NoticePresentation.swift` | survives | Holds active event Notice on hover (macOS) or touch (iOS); loses both `notice.machine != nil` guards. |
| `NoticeTouchHoldRecognizer` | `swift/Loopflow/Services/NoticePresentation.swift` | survives | 0-duration simultaneous iOS gesture recognizer that never cancels/delays Copy or action taps. |
| `NoticePresentation` / `NoticeWindowHost` | `swift/Loopflow/Services/NoticePresentation.swift` | survives | macOS non-activating child `NSPanel` sized from `hosting.intrinsicContentSize` (`widthLimit = bounds.width - Spacing.xl * 2`). Sole owner of the Desktop 20 pt inset: also pads the inline fallback. |
| `notice.machine != nil` hold guard | `swift/Loopflow/Services/NoticePresentation.swift` | deleted | Prevented plain 3-line refusals from pausing while hovered or touched. |
| `#if os(iOS)` / `notice.machine == nil ? 1 : 2` fork | `swift/Loopflow/Services/Notice.swift` | collapsed | Collapsed into one shared `.lineLimit(3)`. |
| `WorkStore.triageFailure(_:for:error:)` | `swift/LoopflowMac/Work/WorkStore.swift` | survives | Canonical Desktop refusal builder exercised by the new snapshot surface. |
| `desktop-work-notice-refusal` snapshot surface | `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` | survives (new test fixture, in `Surface.all`) | Narrow `840 × 560` Work window surface showing Desktop refusal wrapping across Dark, Light, and Terracotta; captured on request. |

No migration-only pieces. No SQL, storage, or wire DTO changes.

## Source of truth & affected surfaces

- **Canonical source:** `NoticeCenter` (`Notice.swift`) owns expiry and hold
  state; `NoticePill` (`Notice.swift`) owns text wrapping and action layout;
  `NoticeHold` (`NoticePresentation.swift`) owns hover/touch hold binding.
- **Consumers (all pick up the change automatically):**
  - Desktop: `WorkWindowView` (min 840 pt), `SettingsWindow` (min 760 pt),
    `RepositoriesWindowView` (min 720 pt), `WorkMemoryView` (min 550 pt),
    `DesignCatalogView`.
  - Mobile (iOS): `MobileDeckView`, `WorkPanelsView` (sheet),
    `MobileReadyView` (detail sheet).
- **Absent / edge states:**
  - `notice.machine == nil`: holds on hover/touch and wraps up to 3 lines;
    omits `MachineDiagnostic`.
  - `notice.kind == .condition`: `NoticeCenter.setHeld` ignores non-event IDs,
    so standing conditions are unaffected.
  - Dismissed/replaced while held: `.onDisappear` calls
    `center.setHeld(false, for: notice.id)`; `setHeld` ignores stale IDs.
  - Text longer than 3 lines: tail-truncated at line 3 (not expanded elsewhere).

## Visual Intent

- **Chrome budget.** None added or removed. `WindowHeader` and `PaneHeader` are
  untouched. `NoticePill` stays one floating pill 20 pt (`Spacing.xl`) above the
  window's bottom edge and inset 20 pt from the left/right edges on Desktop; it
  grows upward by at most two text lines (≈ 34 pt) and only when the sentence
  wraps.
- **Hierarchy.** Unchanged: the pill is the single transient float over the
  stage, and `Heading > Content > Control/Metadata` plus
  `sidebarFirstControl.minY == topRowStage.minY` stay untouched. With three
  lines the refusal reason (after the colon) stays readable instead of clipping;
  the action button stays vertically centered beside the text with
  `.layoutPriority(1)`.
- **Surfaces and themes.** Reuses `NoticePill` unchanged — `.surfaceElement`
  ground, `1 pt` `palette.border`, `CornerRadius.row`, `Typography.text`
  (Atkinson 13 pt), and `MachineDiagnostic` (Spline Sans Mono 12 pt, 3-line
  cap). No new colors, tokens, or primitives across all 24 bundled themes.
- **Visual verification.** Render real screenshots via
  `uv run python scripts/loopflow-dev.py screenshots`, `--catalog`, and
  `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests`.
  Inspect the new `desktop-work-notice-refusal-narrow-*.png` (`840 × 560` Work
  window with a > 772 pt `triageFailure` sentence), `desktop-memory-save-sheet-*.png`,
  the catalog `NoticePill` specimen, and iOS `notice-*.png` directly in
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta`: confirm the refusal
  reason is fully visible, the pill stays inside the 20 pt margins, nothing
  truncates before line 3, and short Notices keep their compact size.

## Boundaries & security

- **Bounds:** `NoticeCenter.eventLifetime` stays 6 seconds; both body text and
  `MachineDiagnostic` stay capped at 3 lines so a Notice cannot cover panes;
  `NoticeWindowHost` hides the panel when `bounds.width <= Spacing.xl * 2`,
  miniaturized, or when a sheet is attached.
- **Security:** Pure local UI presentation change. No auth, secrets, network,
  outbound data, or untrusted input handling changes; `lf security-review` is
  not needed.

## What goes

- Both `if notice.machine != nil` guards in `NoticeHold`
  (`swift/Loopflow/Services/NoticePresentation.swift`), including the iOS
  `if/else` body.
- The `#if os(iOS)` / `#else` line-limit fork (`notice.machine == nil ? 1 : 2`)
  and the iOS-only `#if` around `.layoutPriority(1)` in `NoticePill`
  (`swift/Loopflow/Services/Notice.swift`).
- `"diagnostic"` from hold test names in `PendingChangesTests` and
  `WorkActionsTests`, and the stale 2-line `full` fixture in
  `WorkPaletteTests.noticeSize`.
- **Exclusions:** Reasons longer than 3 lines still truncate; no expansion UI
  is added. iOS `NoticeView` padding stays untouched.

## Passes

1. **Desktop narrow refusal capture & inline margin alignment (riskiest first).**
   - In the macOS `NoticePresentation.body`
     (`swift/Loopflow/Services/NoticePresentation.swift`), pad the fallback:
     `if !hasWindow { content.padding(.horizontal, Spacing.xl) }`.
   - Add a `workNoticeRefusal` scene (`desktop-work-notice-refusal`, viewport
     `("narrow", 840, 560)`) to `Surface.all` in
     `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` that clears
     `short_name` and sets a realistic 64-char title on a fixture Work, fails
     `completeWork` via `handleTriageWrites` with a real refusal sentence
     exceeding 772 pt, invokes `WorkWindow.triage(.complete, works:)` (hitting
     `WorkStore.triageFailure`), and waits for the Notice AX text.
   - Capture before changing `lineLimit` to visually verify the 1-line clip at
     840 pt.
2. **Unify line limit and drop `NoticeHold` guards + tests.**
   - In `NoticePill` (`Notice.swift`): collapse `#if os(iOS)` to shared
     `.lineLimit(3)` and move `.layoutPriority(1)` out of `#if os(iOS)`.
   - In `NoticeHold` (`NoticePresentation.swift`): remove `if notice.machine != nil`
     on both macOS (`content.onHover { center.setHeld($0, for: notice.id) }`)
     and iOS (`content.gesture(self)`).
   - Update `WorkPaletteTests.noticeSize`: verify a long plain Notice at
     `widthLimit: 520` is taller than a short one, and 4 lines are no taller
     than 3 lines both with and without a diagnostic (updating `full` to 3 lines).
   - Rename `PendingChangesTests.diagnosticHoverRestartsExpiryOnlyForTheCurrentEvent`
     to `noticeHoldRestartsExpiryOnlyForTheCurrentEvent` and run it over both
     plain (`machine: nil`) and diagnostic Notices.
   - In `swift/LoopflowiOSTests/WorkActionsTests.swift`: rename the two
     `testDiagnosticHold…` tests, cover both plain and diagnostic Notices in
     release/cancellation, and add a test hosting a plain `NoticePill` in a
     `UIWindow` to assert a `NoticeTouchHoldRecognizer` is present in the view
     tree (failing if the `machine != nil` guard returns; if SwiftUI's
     `UIGestureRecognizerRepresentable` hides the recognizer from
     `UIView.gestureRecognizers`, verify via a live touch sequence in the test
     window rather than adding a test-only production hook).
   - Confirm the updated hold/wrapping paragraph in `docs/surfaces.md` (outcome 4) still matches what shipped.
3. **Full verification and screenshot inspection.**
   - Run `scripts/test_desktop.sh --filter 'WorkPaletteTests|PendingChangesTests|DesignDisciplineTests|DesignRatchetTests|OffscreenSnapshotHarnessTests'`.
   - Run `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests`.
   - Run `uv run python scripts/loopflow-dev.py screenshots` and `--catalog`;
     read and inspect every affected PNG across Loopflow Dark, Loopflow Light,
     and Terracotta.

## Deferred findings

From the plan-stage concept review (`.lf/scratch/concept-review.html`), for
`ship-review`:

- **Desktop shows a CLI-shaped refusal (separate outcome, small).**
  `LiveWorkTransport.completeWork` always sends `children: nil`, so completing
  a parent with open children from Desktop returns storage's
  `"<id> has open children; pass --children rehome or --children abandon"`.
  iPhone asks `TaskChildPolicy.question` first; nothing under
  `swift/LoopflowMac` does. This Task makes the sentence readable, not
  actionable. Read from code, not run.
- **`NoticeCenter.posted` also counts hold releases (note).** The name says
  less than the doc comment. No rename proposed.
- **Notice appearing under a resting pointer (note, for `qa`).** Any event now
  holds once the pointer moves inside the pill, including "Completed X · Undo".
  Try once in the Work window; no change proposed.
