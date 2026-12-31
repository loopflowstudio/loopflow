# One owner for iPhone Notice inset and sizing

Task `549eba`. Follow-up from `519cb4` (PR #2479) ship-review d2 (f2). Indivisible change, one PR, `mobile` flow.

## Outcome & demo

Every iPhone Notice — on the Work list, on Work panels, inside `WorkPanelsView` sheets (files, diffs, review pages, headless Sessions), and inside the Waiting detail sheet — renders as one floating pill that hugs its content, wraps to three lines, and keeps `Spacing.md` (12 pt) clear of both screen edges. No iPhone host carries padding or `fixedSize` boilerplate, and Desktop Notice pixels stay unchanged.

**Who owns what after this change:** the host names the edge (its overlay alignment) and what it must clear (`HitTarget.touch` under the panel header). `NoticePresentation` owns side inset. `NoticeView.inline` owns the air to the edge and the entrance, and both are still bottom-only (`.padding(.bottom, Spacing.xl)`, `.move(edge: .bottom)`): top-anchored hosts sit flush under their header. Any change to that air lands in `NoticeView.inline`, never as host padding.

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
| `NoticeView` (`swift/Loopflow/Services/Notice.swift`) | `survives` | Shared cross-platform overlay entry point: renders `inline`, applies `NoticePresentation`, and owns the 6 s expiry `.task(id: center.posted)`. Loses the trailing Desktop-only `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)`. |
| `NoticePresentation` (`swift/Loopflow/Services/NoticePresentation.swift`) | `survives` | Single platform owner for presentation geometry. macOS owns the full-window bottom-aligned `.frame(...)`, inline `Spacing.xl` inset, and `NoticeWindowHost` child panel. iOS owns `.padding(.horizontal, Spacing.md)` (stops being a no-op; adds `import LoopflowDesign` to the iOS branch). |
| `NoticePill` & `NoticeLayout` (`Notice.swift`) | `survives` | Owns pill typography, 3-line wrap, action priority, `NoticeHold`, and intrinsic wrapping layout (`height: nil`). Unchanged. |
| `NoticeHold` (`NoticePresentation.swift`) | `survives` | Owns hover (macOS) and simultaneous touch-hold (iOS) expiry pause. Unchanged. |
| Host `.padding(.horizontal, Spacing.md)` & `.fixedSize(horizontal: false, vertical: true)` | `deleted` | Removed from `MobileDeckView`, `WorkPanelsView`, and `SessionChatTests.testMobileReviewScreens`. `fixedSize` only existed to undo the Desktop fill frame on iPhone. |
| `MobileReadyView.detailSheet(_:)` (`swift/LoopflowiOS/MobileReadyView.swift`) | `survives` | Extracts the existing `.sheet(item: $selected)` body (`NavigationStack` + Close toolbar + `.overlay(alignment: .bottom) { NoticeView(center: feed.notices) }`) as an internal helper beside `detail(_:)`, letting the Simulator test present the real sheet overlay without adding test-only production parameters. |
| Edge gap and entrance (`.padding(.bottom, Spacing.xl)`, `.move(edge: .bottom)` in `NoticeView.inline`) | `survives` | Bottom-only: gives 20 pt of air on the Work list and Waiting detail sheet, 0 pt plus 20 pt of dead padding below on panels and panel sheets. Kept so deck pixels do not drift; see `## Deferred findings` d1. |
| `NoticeView(center:, edge:)` parameter (concept-review alternative) | `deleted` (not added) | Would own gap and entrance per edge, but restates the edge the overlay alignment already names or brings the fill frame back to iPhone. |
| Shared `.notices(...)` host modifier (brief proposal) | `deleted` (not added) | A wrapper modifier would still allow bare `NoticeView` calls to regress; moving the inset into `NoticePresentation` makes bare `NoticeView(center:)` safe by construction. |

## Source of truth & affected surfaces

**Canonical owner:** `NoticeCenter` holds `event` / `conditions`; `NoticeView` + platform `NoticePresentation` own presentation geometry and inset on every host.

| Surface | Placement | Change |
|---|---|---|
| `swift/Loopflow/Services/Notice.swift` | Shared `NoticeView` | Remove trailing `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)`; update doc comment so it doesn't claim bottom-only. |
| `swift/Loopflow/Services/NoticePresentation.swift` | macOS + iOS `NoticePresentation` | Move `import LoopflowDesign` above `#if os(macOS)`. Move `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)` onto macOS `ZStack(alignment: .bottom)` (structurally identical view tree). Implement iOS `body` as `content.padding(.horizontal, Spacing.md)`. |
| `swift/LoopflowiOS/MobileDeckView.swift:81-86` | `.overlay(alignment: deck.resting == .list ? .bottom : .top)` | Keep edge alignment and `.padding(.top, deck.resting == .list ? 0 : HitTarget.touch)`; drop `.padding(.horizontal, Spacing.md)` and `.fixedSize(horizontal: false, vertical: true)`. |
| `swift/LoopflowiOS/WorkPanelsView.swift:146-149` | Sheet page `.overlay(alignment: .top)` | Drop `.fixedSize(horizontal: false, vertical: true)`; keep `.overlay(alignment: .top) { NoticeView(center: feed.notices) }`. |
| `swift/LoopflowiOS/MobileReadyView.swift:93-102` | Waiting detail sheet `.overlay(alignment: .bottom)` | Extract `detailSheet(_:)` and make overlay alignment explicit `.bottom` (previously relied on `NoticeView`'s full-sheet frame). |
| `swift/LoopflowMac/{Work/WorkWindowView,Repositories/RepositoriesWindowView,Views/SettingsWindow,Views/WorkMemoryView}.swift` | Desktop `.overlay(alignment: .bottom)` | Untouched; view tree and pixels stay identical. |
| `swift/LoopflowiOSTests/SessionChatTests.swift:686-691` | `testMobileReviewScreens` harness overlay | Drop `.padding(.horizontal, Spacing.md)` and `.fixedSize(horizontal: false, vertical: true)`; keep `.padding(.top, HitTarget.touch)`. |
| `swift/LoopflowiOSTests/WorkActionsTests.swift` | Layout test + sheet Notice captures | Add headless `NoticeView` layout test and real-host Simulator captures `notice-sheet-<theme>` and `notice-ready-sheet-<theme>`. |

**Absent & error states:**
- `center.current == nil`: `NoticeView.inline` renders an empty `ZStack` (height 0, non-hit-testing) while `.task(id: center.posted)` remains mounted.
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

### Pass 1 — Unify Notice geometry in `NoticePresentation` and add layout + sheet tests
1. Capture the base-commit Work deck baseline (`WorkActionsTests` + `testMobileReviewScreens`) into a scratch directory (e.g. `.lf/scratch/screenshots/ios-base/`) using `scripts/test_ios.py --screenshots --output .lf/scratch/screenshots/ios-base` so deck pixel equivalence can be diffed after the edit.
2. Edit `swift/Loopflow/Services/Notice.swift`, `swift/Loopflow/Services/NoticePresentation.swift`, `swift/LoopflowiOS/MobileDeckView.swift`, `swift/LoopflowiOS/WorkPanelsView.swift`, `swift/LoopflowiOS/MobileReadyView.swift`, and `swift/LoopflowiOSTests/SessionChatTests.swift` as mapped above.
3. Add two tests in `swift/LoopflowiOSTests/WorkActionsTests.swift`:
   - **Headless layout test** (`testNoticeViewInsetsAndHugsContentOnPhone`): at `CGSize(width: 390, height: 844)` and `.dynamicTypeSize(.large)`, verify for both a short Notice (`"Saved"`) and a wrapping three-line Notice (with and without `machine` diagnostic) that `NoticeView` fitted width equals `NoticePill` fitted width (measured at `390 - 2 * Spacing.md`) `+ 2 * Spacing.md` (`<= 390`) and fitted height equals `NoticePill` height `+ Spacing.xl` (`< 844`). This catches both a dropped inset (short Notice width shrinks by 24 pt) and a restored fill frame (width jumps to 390 / height to 844).
   - **Simulator sheet captures** (`testSheetNoticesInsetAcrossThemes`): across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, post a wrapping three-line Notice with a `machine` diagnostic and capture:
     - `notice-sheet-<theme>`: real `MobileDeckView` root with a selected Work and `workspace.sheet.present(.headlessSessions)` (waiting for `presentedViewController != nil` and `transitionCoordinator == nil`).
     - `notice-ready-sheet-<theme>`: real `.sheet(isPresented: .constant(true)) { waiting.detailSheet(entry) }` with a `Waiting` entry (waiting for `presentedViewController != nil` and `transitionCoordinator == nil`).

### Pass 2 — Verify pixels, discipline tests, and Desktop parity
1. Run `scripts/test_ios.py --screenshots` on `WorkActionsTests` and `SessionChatTests/testMobileReviewScreens`.
2. Diff deck captures against `.lf/scratch/screenshots/ios-base` with `uv run python scripts/diff_screenshots.py` (expect 0 diffs on `notice-*` deck captures and `mobile-review-*`).
3. Visually inspect every `notice-sheet-*`, `notice-ready-sheet-*`, `notice-long-title-*`, `notice-long-diagnostic-*`, and `mobile-review-*` PNG across Dark, Light, and Terracotta (confirming 12 pt clear sheet ground on both sides and checking flush-under-divider spacing in `notice-sheet-*` and bottom placement in `notice-ready-sheet-*`).
4. Run Desktop checks:
   - `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests|WorkPaletteTests'`
   - `uv run python scripts/loopflow-dev.py screenshots` (confirm `work-notice-refusal` is unchanged)
   - `uv run python scripts/check_swift_multiplatform_boundaries.py` and `uv run python scripts/check_repo_rules.py`.
5. Decide d1 from the `notice-sheet-*` captures: if the pill's border merges with the header divider, add the air in `NoticeView.inline` (symmetric vertical padding), update the layout test's expected height, and narrow the 0-diff expectation in step 2 to the Work list captures. Otherwise leave it flush.
6. Clean up temporary baseline screenshot directories before publishing.

## Deferred findings

From concept-review (plan pass, `.lf/scratch/concept-review.html`). None blocks `implement`.

- **d1 — Top-anchored Notices have no air and enter from below.** Panels and panel sheets sit flush under their header and slide up over content, because gap and entrance in `NoticeView.inline` are bottom-only. Pre-existing; this Task ships the first sheet captures that show it. Fix in the owner if the captures read wrong (Pass 2 step 5); otherwise carry to `ship-review` as a visual question. Alternative weighed and declined: an `edge:` parameter on `NoticeView`.
- **d2 — One Notice per app, one host per presentation layer.** A pass-through `UIWindow` host would replace all three iPhone hosts (Desktop already uses a child window). Separate outcome, days of work, not filed: no hostless sheet (New Work, Machine connection, model switcher) posts to `feed.notices` while up.
- **Note —** deck and sheet `NoticeView`s are mounted together on one `NoticeCenter`, so two expiry tasks run; `expire(_:)` is guarded by `posted`. Nothing to do.
