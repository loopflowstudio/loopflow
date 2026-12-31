# One owner for iPhone Notice inset and sizing

Task `549eba`. Follow-up from `519cb4` (PR #2479) ship-review d2 (f2). Indivisible change, one PR, `mobile` flow.

## Outcome & demo

Every iPhone Notice — on the Work list, on Work panels, inside `WorkPanelsView` sheets (files, diffs, review pages, headless Sessions), and inside the Waiting detail sheet — renders as one floating pill that hugs its content, wraps to three lines, and keeps `Spacing.md` (12 pt) clear of both screen edges. No iPhone host carries padding or `fixedSize` boilerplate, and Desktop Notice pixels stay unchanged.

**Who owns what after this change:** the host names the edge (its overlay alignment) and what it must clear (`HitTarget.touch` under the panel header). `NoticePresentation` owns side inset. `NoticeView.body` owns the air to the edge and the entrance, and both are still bottom-only (`.padding(.bottom, Spacing.xl)`, `.move(edge: .bottom)`): top-anchored hosts sit flush under their header. Any change to that air lands in `NoticeView.body`, never as host padding.

**Headless acceptance check:**
```bash
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/WorkActionsTests \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens
```
Passes the new `NoticeView` layout test (confirming `Spacing.md` horizontal inset and content-hugging height `< 844` on both short and wrapping Notices) and produces `notice-sheet-<theme>.png`, `notice-ready-sheet-<theme>.png`, `notice-long-title-<theme>.png`, `notice-long-diagnostic-<theme>.png`, and `mobile-review-*-<theme>.png` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` under `.lf/scratch/screenshots/ios/`.

## Noun inventory

Earlier Notice PRs (`#2476` `noticeName`, `#2479` 3-line iPhone wrap, `#2483` universal hold + Desktop inline `Spacing.xl` inset) showed that the three-host drift comes from one misplaced modifier: `NoticeView.body` carries Desktop's full-window fill frame while iOS `NoticePresentation` is a no-op. No new type or modifier is needed.

| Noun | Disposition | Notes |
|---|---|---|
| `NoticeView` (`swift/Loopflow/Services/Notice.swift`) | `survives` | Shared cross-platform overlay entry point: builds one pill for inline and window presentation, applies `NoticePresentation`, and owns the 6 s expiry `.task(id: center.posted)`. Loses the trailing Desktop-only `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)`. |
| `NoticePresentation` (`swift/Loopflow/Services/NoticePresentation.swift`) | `survives` | Single platform owner for presentation geometry. macOS owns the full-window bottom-aligned `.frame(...)`, inline `Spacing.xl` inset, and `NoticeWindowHost` child panel. iOS owns `.padding(.horizontal, Spacing.md)` (stops being a no-op; adds `import LoopflowDesign` to the iOS branch). |
| `NoticePill` & `NoticeLayout` (`Notice.swift`) | `survives` | Owns pill typography, 3-line wrap, action priority, `NoticeHold`, and intrinsic wrapping layout (`height: nil`). Unchanged. |
| `NoticeHold` (`NoticePresentation.swift`) | `survives` | Owns hover (macOS) and simultaneous touch-hold (iOS) expiry pause. Unchanged. |
| Host `.padding(.horizontal, Spacing.md)` & `.fixedSize(horizontal: false, vertical: true)` | `deleted` | Removed from `MobileDeckView`, `WorkPanelsView`, and `SessionChatTests.testMobileReviewScreens`. `fixedSize` only existed to undo the Desktop fill frame on iPhone. |
| `MobileReadyView.detailSheet(_:)` (`swift/LoopflowiOS/MobileReadyView.swift`) | `survives` | Extracts the existing `.sheet(item: $selected)` body (`NavigationStack` + Close toolbar + `.overlay(alignment: .bottom) { NoticeView(center: feed.notices) }`) as an internal helper beside `detail(_:)`, letting the Simulator test present the real sheet overlay without adding test-only production parameters. |
| Edge gap and entrance (`.padding(.bottom, Spacing.xl)`, `.move(edge: .bottom)` in `NoticeView.body`) | `survives` | Bottom-only: gives 20 pt of air on the Work list and Waiting detail sheet, 0 pt plus 20 pt of dead padding below on panels and panel sheets. Kept so deck pixels do not drift. |
| `NoticeView(center:, edge:)` parameter (concept-review alternative) | `deleted` (not added) | Would own gap and entrance per edge, but restates the edge the overlay alignment already names or brings the fill frame back to iPhone. |
| Shared `.notices(...)` host modifier (brief proposal) | `deleted` (not added) | A wrapper modifier would still allow bare `NoticeView` calls to regress; moving the inset into `NoticePresentation` makes bare `NoticeView(center:)` safe by construction. |

## Source of truth & affected surfaces

**Canonical owner:** `NoticeCenter` holds `event` / `conditions`; `NoticeView` + platform `NoticePresentation` own presentation geometry and inset on every host.

| Surface | Placement | Change |
|---|---|---|
| `swift/Loopflow/Services/Notice.swift` | Shared `NoticeView` | Remove trailing `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)`; update doc comment so it doesn't claim bottom-only. |
| `swift/Loopflow/Services/NoticePresentation.swift` | macOS + iOS `NoticePresentation` | Import `LoopflowDesign` in each platform branch. Move `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)` onto macOS `ZStack(alignment: .bottom)` (structurally identical view tree). Implement iOS `body` as `content.padding(.horizontal, Spacing.md)`. |
| `swift/LoopflowiOS/MobileDeckView.swift:81-86` | `.overlay(alignment: deck.resting == .list ? .bottom : .top)` | Keep edge alignment and `.padding(.top, deck.resting == .list ? 0 : HitTarget.touch)`; drop `.padding(.horizontal, Spacing.md)` and `.fixedSize(horizontal: false, vertical: true)`. |
| `swift/LoopflowiOS/WorkPanelsView.swift:146-149` | Sheet page `.overlay(alignment: .top)` | Drop `.fixedSize(horizontal: false, vertical: true)`; keep `.overlay(alignment: .top) { NoticeView(center: feed.notices) }`. |
| `swift/LoopflowiOS/MobileReadyView.swift:93-102` | Waiting detail sheet `.overlay(alignment: .bottom)` | Extract `detailSheet(_:)` and make overlay alignment explicit `.bottom` (previously relied on `NoticeView`'s full-sheet frame). |
| `swift/LoopflowMac/{Work/WorkWindowView,Repositories/RepositoriesWindowView,Views/SettingsWindow,Views/WorkMemoryView}.swift` | Desktop `.overlay(alignment: .bottom)` | Untouched; view tree and pixels stay identical. |
| `swift/LoopflowiOSTests/SessionChatTests.swift:686-691` | `testMobileReviewScreens` harness overlay | Drop `.padding(.horizontal, Spacing.md)` and `.fixedSize(horizontal: false, vertical: true)`; keep `.padding(.top, HitTarget.touch)`. |
| `swift/LoopflowiOSTests/WorkActionsTests.swift` | Layout test + sheet Notice captures | Add headless `NoticeView` layout test and real-host Simulator captures `notice-sheet-<theme>` and `notice-ready-sheet-<theme>`. |

**Absent & error states:**
- `center.current == nil`: `NoticeView.body` renders an empty `ZStack` (height 0, non-hit-testing) while `.task(id: center.posted)` remains mounted.
- Event expiry & hold: 6-second expiry timer in `NoticeView.body` and simultaneous touch-hold in `NoticeHold` stay unchanged.
- Notice with `machine` diagnostic + action button: wraps up to 3 lines each inside `390 - 2 * Spacing.md` (366 pt), keeping the action button at `layoutPriority(1)`.

## Visual Intent

- **Chrome budget.** No chrome added or removed. The Notice floats over content and reserves zero layout space; removing the fill frame on `MobileReadyView` eliminates the invisible full-sheet overlay frame.
- **Hierarchy.** Unchanged. Inside sheets, a wrapping Notice now reads as a distinct floating pill with 12 pt of sheet ground visible on both edges instead of an edge-to-edge strip competing with the sheet header.
- **Surfaces and themes.** Existing `NoticePill` tokens only: `.surfaceElement` ground, 1 pt `palette.border`, `CornerRadius.row`, `Typography.text`, `Spacing.md` horizontal inset, `Spacing.xl` bottom offset. No new colors, so all 24 bundled themes follow automatically.
- **Visual verification.** Inspect rendered iOS Simulator PNGs for `notice-sheet-*`, `notice-ready-sheet-*`, `notice-long-title-*`, `notice-long-diagnostic-*`, and `mobile-review-*` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`. Diff deck captures against a base-commit baseline (`scripts/diff_screenshots.py`) to confirm 0 pixel drift on the Work deck, and verify Desktop `work-notice-refusal` snapshots are unchanged.

## Boundaries & security

- **Layout bounds:** Verified at iPhone 390×844 pt (`DynamicTypeSize.large`). Both short (`"Saved"`) and three-line wrapping Notices (with and without `machine` diagnostic) must hug content height (`< 844`) and add exactly `2 * Spacing.md` horizontal inset around `NoticePill`'s fitted width at `390 - 2 * Spacing.md`.
- **Capture determinism:** Post the test Notice fresh per theme inside `capture`'s `interact` block (after `presentedViewController != nil` and `transitionCoordinator == nil`) so the 6-second expiry timer cannot fire mid-loop across themes.
- **Security and privacy:** Pure SwiftUI layout and test change; touches no auth, secrets, server endpoints, outbound data, or install paths. `lf security-review` is not needed.

## What goes

**Deleted in this change:**
- Trailing `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)` in `NoticeView.body` (`swift/Loopflow/Services/Notice.swift:150`).
- `.padding(.horizontal, Spacing.md)` and `.fixedSize(horizontal: false, vertical: true)` in `MobileDeckView.swift:84-85`.
- `.fixedSize(horizontal: false, vertical: true)` in `WorkPanelsView.swift:148`.
- `.padding(.horizontal, Spacing.md)` and `.fixedSize(horizontal: false, vertical: true)` in `SessionChatTests.swift:688-689`.

**Out of scope / unchanged on purpose:**
- Per-host edges (`MobileDeckView` bottom on list / top + `HitTarget.touch` on panels; `WorkPanelsView` sheets top flush under the sheet header divider; `MobileReadyView` detail sheet bottom) — inspect in `notice-sheet-*` and `notice-ready-sheet-*` captures before changing any vertical gap or edge.
- Sheets without a Notice host today (New Work, Machine connection, model switcher) and a pass-through `UIWindow` Notice host above all sheets.
- `docs/surfaces.md` (describes wrap and hold, not host insets).

## Passes

- Pass 1 · `4c9b71d1c7` moved the fill frame to Desktop and side inset to iOS in NoticePresentation, migrated all three hosts, corrected docs/view-ontology.md and added the fitted-size test and both sheet captures.
- Pass 2 · `4c9b71d1c7` passed 16 focused iOS tests, 42 Desktop design and palette tests, Swift boundary and repository checks. All 39 prior iOS PNGs and three Desktop work-notice-refusal PNGs matched `8cc1ba896a` byte for byte. Inspected the six new sheets, long Notices, Review and Desktop in all three themes.

## Review targets

None open. Concept review pass 1 at `3ba18d5116` found all four met: sheet Notices inset 12 pt and hugging with nothing truncated, Waiting detail sheet bottom-aligned through `detailSheet(_:)`, 0 of 39 prior iOS captures and the Desktop `work-notice-refusal` captures unchanged, no new Notice host. Page: `.lf/scratch/concept-review.html`.

## Deferred findings

For `ship-review`.

- **Top-anchored Notices are flush under their header.** In `notice-sheet-Loopflow-Light.png` the pill's top border sits on the sheet header divider and its shadow darkens the bottom of the header; Dark reads clean. Placement predates this Task. Kept flush so deck and review captures hold at 0 drift. Alternative: symmetric vertical padding and an edge-aware entrance in `NoticeView.body` (about ten lines, re-baselines `mobile-review-*` and panel captures, changes the `+ Spacing.xl` line in `testNoticeViewInsetsAndHugsContentOnPhone`). Never host padding.
- **Desktop hosts repeat `.overlay(alignment: .bottom)`** around a `NoticeView` that already fills and bottom-aligns. Harmless echo; no pixels at stake.
- **Hostless sheets** (New Work, Machine connection, model switcher) hide a Notice posted while up. No posting path exists today; a pass-through `UIWindow` host is a separate outcome.
- The Waiting capture does not exercise the row tap or Close button; both are unchanged code.
