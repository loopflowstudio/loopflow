# Top air and edge-aware entrance for top-anchored iPhone Notices (9c661d)

Follow-up to 549eba / PR #2488 (`6390b986ee`). Single coherent PR (~50 lines across 6 Swift files), run on `mobile` flow.

## Outcome & demo

Top-anchored iPhone Notices (Work panel sheets in `WorkPanelsView` and Work panels in `MobileDeckView`) float `Spacing.md` (12 pt) below the header divider/clearance with zero dead bottom padding, enter and leave by gliding their own air distance away from the anchored edge (12 pt down from top, 20 pt up from bottom) without crossing header chrome, and render crisp text without inner border/text shadow ghosting. Bottom-anchored iPhone Notices and Desktop Notices keep their resting placement unchanged. A host names the edge once: `NoticeView` fills its host and anchors itself, so an iPhone host writes `.overlay { NoticeView(center:, edge:) }` with no `alignment:` to keep in step.

Headless acceptance check:

```sh
uv run python scripts/test_ios.py \
  -only-testing:LoopflowiOSTests/WorkActionsTests/testNoticeViewAnchorsToItsEdgeOnPhone
uv run python scripts/test_ios.py --screenshots --output .lf/scratch/screenshots/head \
  -only-testing:LoopflowiOSTests/WorkActionsTests/testSheetNoticesInsetAcrossThemes \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens
uv run python scripts/diff_screenshots.py /private/tmp/qa549 .lf/scratch/screenshots/head --write .lf/scratch/diff
scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests|WorkPaletteTests'
```

## Probe findings

Verified from `6390b986ee` and `/private/tmp/qa549/` captures:

- **Hardcoded bottom edge:** `NoticeView.body` (`swift/Loopflow/Services/Notice.swift:147-155`) applies `.padding(.bottom, Spacing.xl)` and `.transition(.move(edge: .bottom).combined(with: .opacity))` unconditionally, regardless of overlay alignment.
- **Measured upward shadow reach on `notice-sheet-Loopflow-Light.png` (1170×2532, 3×):** the sheet divider and pill top share `y = 318 px` (`106.0 pt`). Because `loopflow-shadow = #000000` (opaque in `PaletteDefinition`) at `radius: 8, y: 2`, heavy darkness (`rgb(155)`–`rgb(232)`) spans the first ~9 pt above the pill, tapering to `rgb(244, 244, 244)` (~4% tint) at 12 pt (`y = 282 px`) and pure white `(255, 255, 255)` at 18 pt (`y = 264 px`). Adding `Spacing.md` (12 pt) top air matches the 12 pt horizontal inset from #2488 and clears the dark shadow body from the header divider.
- **Ghosted text and inner border vignette:** `Notice.swift:152` is the only `.shadow(` in `swift/`. Without `.compositingGroup()`, SwiftUI shadows `NoticePill`'s background fill, `Text` children, and `strokeBorder` independently — producing blurred drop shadows behind the text and a dark inner vignette inside all four pill edges (visible in `notice-sheet-Loopflow-Light.png`, `notice-ready-sheet-Loopflow-Light.png`, and `mobile-review-landing-Loopflow-Light.png`). `LoopflowPalette` intentionally does not expose `surfaceElement` as a `Color` (ground painting stays closed behind `.ground(_:in:)`), so `.compositingGroup()` immediately before `.shadow(...)` is the right mechanism to flatten the pill silhouette without bypassing `Ground`.
- **Full-height `.move(edge:)` hazard:** `.move(edge: .top)` translates the pill by its full height (60–130 pt) through an unclipped overlay, sliding directly across the sheet/panel header. Using `.offset(y: edge == .top ? -air : air).combined(with: .opacity)` travels only the air gap (12 pt from top, 20 pt from bottom) so the pill never crosses header chrome.
- **Two layout contracts today (concept-review):** on macOS `NoticePresentation` already wraps the Notice in `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)`, so the four Desktop hosts' `.overlay(alignment: .bottom)` argument does nothing. On iPhone `NoticeView` hugs its pill and the host's `alignment:` is the only placement. #2488's flush-top Notice came from that split: hosts chose `.top`, `NoticeView` assumed bottom. An `edge` argument beside the host's `alignment:` would keep two statements that must agree, with a default that reproduces the bug when forgotten.
- **No capture renders the deck's own top Notice:** `mobile-review-*` captures come from a harness in `SessionChatTests.swift:685-689` that restates `MobileDeckView`'s overlay by hand; `notice-sheet-*` goes through the real `MobileDeckView` but shows only `WorkPanelsView`'s sheet overlay. `MobileDeckView.swift:82-85` is the one call site with a computed edge and is rendered by nothing.
- **macOS isolation:** `NoticePresentation` on macOS (`NoticePresentation.swift:20-26, 126-143`) hides `NoticeView.body`'s inline pill once `hasWindow` becomes true and renders `NoticePill` directly inside a child `NSPanel` (`panel.hasShadow = true`, `y = anchor.minY + Spacing.xl`). Defaulting `edge: VerticalEdge = .bottom` leaves all four Desktop windows unchanged in resting state and improves pre-window/offscreen inline text crispness.

## Noun inventory

| Noun | Disposition | Role / reason |
|---|---|---|
| `NoticeView` | survives | Shared floating Notice overlay (`swift/Loopflow/Services/Notice.swift`): owns expiry timer, the anchored edge, vertical air, shadow grouping, and entrance. Gains `edge: VerticalEdge = .bottom` and fills its host's height, aligned to that edge. |
| `VerticalEdge` | survives (SwiftUI stdlib) | Standard `.top` / `.bottom` type for `NoticeView.edge`; no custom edge enum introduced. |
| `NoticePill` | survives (unchanged) | Content layout, 3-line wrapping, `.ground(.surfaceElement, in: shape)`, `strokeBorder`, and `NoticeHold`. |
| `NoticePresentation` | survives (unchanged) | Platform wrapper: iOS `Spacing.md` horizontal inset; macOS child `NSPanel` host. |
| `NoticeCenter` / `Notice` / `NoticeHold` / `NoticeLayout` | survives (unchanged) | Event/condition queue, touch-hold expiry pause, intrinsic width-capped layout. |
| Unconditional `.padding(.bottom, Spacing.xl)` & `.move(edge: .bottom)` | deleted | Replaced by `edge`-keyed padding (`Spacing.md` top / `Spacing.xl` bottom) and `.offset(y: edge == .top ? -air : air)`. |
| iPhone hosts' `.overlay(alignment:)` argument | deleted (iPhone) | Collapsed into `NoticeView.edge` (concept-review). `WorkPanelsView`, `MobileDeckView`, `MobileReadyView`, and the Review capture harness write plain `.overlay { … }`. The four Desktop hosts keep their inert `alignment: .bottom` (see Deferred findings). |
| Host-side `.notices(_:edge:)` modifier | not added | A new noun that still needs a side door for `MobileDeckView`'s 44 pt header clearance. Self-anchoring gives the same single statement with no new name and composes with outer `.padding`. |
| `MobileDeckView` `HitTarget.touch` header clearance | survives | The deck overlay spans the panel header; the clearance is the deck's knowledge of that header, not the Notice's. Stays as `.padding(.top, …)` outside `NoticeView`. |

No migration-only pieces.

## Source of truth & affected surfaces

Canonical API: `NoticeView.init(center: NoticeCenter, edge: VerticalEdge = .bottom)` in `swift/Loopflow/Services/Notice.swift`.

```swift
public struct NoticeView: View {
    let center: NoticeCenter
    let edge: VerticalEdge
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public init(center: NoticeCenter, edge: VerticalEdge = .bottom) {
        self.center = center
        self.edge = edge
    }
```

Body change (replacing lines 150–155):

```swift
let air = edge == .top ? Spacing.md : Spacing.xl
ZStack {
    if let pill {
        pill
            .compositingGroup()
            .shadow(color: palette.shadow, radius: 8, y: 2)
            .padding(edge == .top ? .top : .bottom, air)
            .transition(.offset(y: edge == .top ? -air : air).combined(with: .opacity))
    }
}
.animation(…)                          // unchanged
.modifier(NoticePresentation(pill: pill)) // unchanged
.frame(maxHeight: .infinity, alignment: edge == .top ? .top : .bottom)
```

The trailing `.frame` is the anchoring: `NoticeView` takes its host's height and places the pill at `edge`. On macOS it wraps `NoticePresentation`'s existing fill-and-align-bottom frame and changes nothing. Width still hugs on iPhone. The empty area has no content shape, so touches pass to the host.

Replace `NoticeView`'s doc comment ("On iPhone the host chooses the overlay edge.") with: the host overlays it and names the edge; the Notice anchors itself there.

Every consumer across the repository:

| Surface | File | Edge | Change |
|---|---|---|---|
| iOS Work panel sheets | `swift/LoopflowiOS/WorkPanelsView.swift:147` | `.top` | `.overlay { NoticeView(center: feed.notices, edge: .top) }` |
| iOS Work deck (list / chat / companion) | `swift/LoopflowiOS/MobileDeckView.swift:82-84` | `.list ? .bottom : .top` | `.overlay { NoticeView(center: feed.notices, edge: onList ? .bottom : .top).padding(.top, onList ? 0 : HitTarget.touch) }` with `let onList = deck.resting == .list`; no `alignment:` |
| iOS Review capture harness | `swift/LoopflowiOSTests/SessionChatTests.swift:687` | `.top` | `.overlay { NoticeView(center: feed.notices, edge: .top).padding(.top, HitTarget.touch) }` so `mobile-review-*` captures match `MobileDeckView` |
| iOS Notice layout unit test | `swift/LoopflowiOSTests/WorkActionsTests.swift:94-111` | `.top` & `.bottom` | Rename to `testNoticeViewAnchorsToItsEdgeOnPhone`. Loop both edges over all 3 Notices in a 390×844 host: width still equals `content.width + 2 * Spacing.md` from `sizeThatFits`; the pill sits `air` from the named edge (top: `minY == Spacing.md`; bottom: `maxY == 844 − Spacing.xl`) and its height equals `content.height` |
| iOS Waiting detail sheet | `swift/LoopflowiOS/MobileReadyView.swift:104` | `.bottom` (default) | `.overlay { NoticeView(center: feed.notices) }`; drop `alignment: .bottom` |
| iOS deck panel capture | `swift/LoopflowiOSTests/WorkActionsTests.swift` `testSheetNoticesInsetAcrossThemes` | `.top` | Before `workspace.sheet.present(.headlessSessions)`, capture `panels` with the same Notice posted as `notice-panel-<theme>`: the only render of `MobileDeckView`'s own top overlay |
| macOS Work / Repositories / Memory / Settings windows | `WorkWindowView.swift:34`, `RepositoriesWindowView.swift:31`, `WorkMemoryView.swift:111`, `SettingsWindow.swift:83` | `.bottom` (default) | Unchanged |
| Direct `NoticePill` callers | `DesignCatalogView.swift`, `WorkPaletteTests.swift`, `WorkActionsTests.swift` | n/a | Unchanged |
| Surface docs | `docs/view-ontology.md:168` | n/a | Already states Work panels & sheets float below header, Work list & Waiting sheet float at bottom |

Absent/empty states: when `center.current == nil`, `ZStack` contains no pill and occupies zero height on both edges. Reduce Motion (`accessibilityReduceMotion == true`) sets `.animation(nil, ...)` so insertion/removal is instant on both edges.

## Visual Intent

- **Chrome budget.** Adds no chrome. Removes 20 pt of dead overlay height below top-anchored Notices and prevents the Notice shadow from darkening the sheet header and Work panel header.
- **Hierarchy.** Unchanged: the sheet or panel header stays the primary heading; the Notice floats cleanly below it with a 12 pt gap (matching the 12 pt side insets) so it reads as a distinct floating layer rather than a slab fused to the header divider.
- **Surfaces and themes.** Reuses `NoticePill` unchanged (`.surfaceElement` ground, `palette.border`, `CornerRadius.row`, `palette.shadow`), `Spacing.md`, and `Spacing.xl`. Zero palette-specific branches; all 24 bundled themes follow automatically.
- **Visual verification.** Render real iOS Simulator captures across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (`notice-sheet-*`, `notice-ready-sheet-*`, `mobile-review-{landing,page,retained}-*`), diff against `/private/tmp/qa549` (or a fresh `origin/main` capture if `/private/tmp/qa549` is absent), and open every affected PNG directly before publishing:
  - `notice-sheet-{Loopflow-Dark,Loopflow-Light,Terracotta}.png`: 12 pt (36 px at 3×) of sheet ground between header divider and pill; header clean above the divider; crisp text and clean inner border without ghosting.
  - `mobile-review-{landing,page,retained}-{Loopflow-Dark,Loopflow-Light,Terracotta}.png`: pill sits 12 pt lower below the panel header clearance; crisp text.
  - `notice-panel-{Loopflow-Dark,Loopflow-Light,Terracotta}.png` (new, no baseline): pill 12 pt below the 44 pt Work panel header, header unshadowed, nothing at the bottom.
  - `notice-ready-sheet-{Loopflow-Dark,Loopflow-Light,Terracotta}.png`: pill position unchanged; only change is crisper text / cleaner inner border.

## Boundaries & security

- **Layout & accessibility bounds:** Notice text and diagnostic each remain capped at 3 lines; horizontal width remains bounded by `phone.width` with `2 * Spacing.md` inset; Reduce Motion continues to zero entrance/exit motion.
- **Gesture & selection boundary:** `.compositingGroup()` sits outside `NoticePill` (which hosts `NoticeHold` via `UIGestureRecognizerRepresentable` and `.textSelection(.enabled)` on `MachineDiagnostic`). Verify touch-hold (`testNoticeHoldRestartsExpiryOnReleaseOrCancellation`) and Simulator selection/copy during QA; if `.compositingGroup()` interferes with either, drop `.compositingGroup()` and file text ghosting separately.
- **Motion verification limit:** settled-frame captures do not verify animation travel; `mobile-qa` verifies top and bottom entrance motion on a booted Simulator (sheet Notice + Work list Notice).
- **Security and privacy:** `lf security-review` is not needed. This change touches only local SwiftUI view padding, compositing, and transition modifiers with no auth, secrets, network/outbound data, or untrusted input handling.

## What goes

Deleted in this change:

- Unconditional `.padding(.bottom, Spacing.xl)` and `.transition(.move(edge: .bottom).combined(with: .opacity))` in `swift/Loopflow/Services/Notice.swift`.
- Single-edge height-only assertion (`content.height + Spacing.xl`) and the name `testNoticeViewInsetsAndHugsContentOnPhone` (`swift/LoopflowiOSTests/WorkActionsTests.swift`); `NoticeView` no longer hugs vertically.
- `alignment:` on the three iPhone Notice overlays and the Review capture harness.

Explicit exclusions (not in this change):

- Work panel headers taller than `HitTarget.touch` (44 pt) — e.g. two-line title, `On <machine>` label, or checkout callout — still require measured header height; separate Task if observed in practice.
- `palette.shadow` opacity (`#000000` at radius 8 reading heavy on `Loopflow Light`) — shared token question across all floats, not a Notice-specific change.
- `NoticePill` corner radius (`CornerRadius.row`) and desktop `NSPanel` placement — out of scope.

## Passes

Single end-to-end pass (land whole in one PR):

1. **Implement `NoticeView` + unit test + call sites + Simulator visual verification.**
   - Update `NoticeView` (`swift/Loopflow/Services/Notice.swift`) with `edge: VerticalEdge = .bottom`, `air` (`Spacing.md` / `Spacing.xl`), `.compositingGroup()` before `.shadow(...)`, edge-specific `.padding(...)`, `.offset(y: edge == .top ? -air : air).combined(with: .opacity)`, and the trailing `.frame(maxHeight: .infinity, alignment:)`.
   - Replace `testNoticeViewInsetsAndHugsContentOnPhone` with `testNoticeViewAnchorsToItsEdgeOnPhone` (`swift/LoopflowiOSTests/WorkActionsTests.swift`): both edges, all three Notices, width from `sizeThatFits`, pill frame measured inside a 390×844 host (hosted window plus the `notice` accessibility element or ViewInspector, whichever the suite already has).
   - Drop `alignment:` and pass the edge at `WorkPanelsView.swift:147`, `MobileDeckView.swift:82-85`, `MobileReadyView.swift:104`, and `SessionChatTests.swift:685-689`.
   - Add the `notice-panel-<theme>` capture to `testSheetNoticesInsetAcrossThemes`.
   - Run the unit test, Desktop design/Notice checks (`DesignDisciplineTests`, `DesignRatchetTests`, `WorkPaletteTests`), and 3-theme Simulator captures + `diff_screenshots.py`, inspecting every changed PNG.

## Review targets

Set by the plan-stage concept-review; the built review checks each against code and captures.

1. No iPhone Notice overlay passes `alignment:`; `grep -n 'overlay(alignment' swift/LoopflowiOS swift/LoopflowiOSTests | grep -B1 -A2 NoticeView` finds none, and each host names its edge at most once.
2. `NoticeView(center:)` with no edge, hosted in a 390×844 view, puts the pill 20 pt above the bottom; with `edge: .top`, 12 pt below the top with nothing reserved below it. `testNoticeViewAnchorsToItsEdgeOnPhone` asserts both.
3. `notice-panel-<theme>.png` exists for all three themes and shows the real `MobileDeckView` panel Notice 12 pt below the header.
4. `notice-ready-sheet-*` and the Work list Notice diff against `/private/tmp/qa549` only in text and border crispness, not position.
5. With a Notice showing, a tap on the host outside the pill still lands (a Work list row under a bottom Notice; the sheet body under a top Notice).

## Deferred findings

For `ship-review`. None blocks this change.

- **Desktop hosts' `alignment: .bottom` is inert.** `WorkWindowView.swift:34`, `RepositoriesWindowView.swift:31`, `WorkMemoryView.swift:111`, `SettingsWindow.swift:83` pass an alignment `NoticePresentation` already overrides. Deleting four arguments is a no-op, left out so a `mobile` change does not touch Desktop views. Separate outcome, ~4 lines on the `desktop` flow.
- **`edge: .top` means nothing on Desktop.** The `NSPanel` sits at `anchor.minY + Spacing.xl` whatever the edge, so the API admits a Desktop state it cannot render. No Desktop host asks for it. Note only; closing it means teaching the panel a top position (new behavior) or making `edge` iPhone-only.
- **Bottom air is written twice.** `Spacing.xl` in `NoticeView`'s padding and again in `NoticePresentation.swift:126` for the panel. Pre-existing; they agree today.
- **The 44 pt header clearance is a guess about `WorkPanelsView.panelHeader`.** It lives in `MobileDeckView` and is hand-copied in the Review harness. The owner that knows the header's real height is `WorkPanelsView`; moving the Notice overlay under `panelHeader` there would delete the clearance and the taller-header exclusion together, at the cost of deciding which sliding panel carries it. Separate outcome, already excluded above.
- **A showing Notice jumps edges when the deck leaves the list.** Complete a Work on the list, open another within the four-second lifetime: the same pill moves from bottom to top without animation, since the animation keys on Notice id. Pre-existing. Note.
- **Bottom entrance shortens from full pill height to 20 pt** on the Work list, Waiting sheet, and Desktop's pre-window fallback (questions.md 2). Motion is unverified until `qa` on a booted Simulator.
