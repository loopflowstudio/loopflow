# One owner for iPhone Notice placement

Task 549eba. Follow-up from 519cb4 (PR #2479) ship-review d2 (f2). Indivisible change, one PR, mobile flow.

## Direction (quoted from the brief)

> Give iPhone Notice placement one owner across MobileDeckView, WorkPanelsView sheets, and MobileReadyView so wrapping Notices in sheets always get Spacing.md side padding and fixedSize(horizontal: false, vertical: true) instead of running edge-to-edge. Add an iOS Simulator sheet Notice screenshot capture across Loopflow Dark, Loopflow Light, and Terracotta.

## What a person sees

A Notice on iPhone is the same object wherever it shows: a pill that hugs its text, wraps to three lines, and keeps 12 pt (`Spacing.md`) clear of both screen edges. Today that is only true on the Work deck. In a file, diff, review page or headless Session sheet, and in a Waiting detail sheet, a Notice long enough to wrap runs to both edges of the sheet.

## Observed at 8cc1ba896a

Four copies of the host recipe, three different:

| Host | Edge | Side inset | Sized to content |
|---|---|---|---|
| `MobileDeckView.swift:82` | bottom on list, top + `HitTarget.touch` on panels | `Spacing.md` | yes |
| `WorkPanelsView.swift:147` (sheet pages) | top | none | yes |
| `MobileReadyView.swift:101` (detail sheet) | bottom, by accident of `NoticeView`'s own frame | none | no, fills the sheet |
| `SessionChatTests.swift:686` | hand copy of the deck recipe | `Spacing.md` | yes |

Why hosts need a recipe at all: `NoticeView.body` (`Notice.swift:150`) ends in `.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)`. That frame is a Desktop fact ("the Notice at the bottom of a window"). On iPhone every host has to undo it with `fixedSize(horizontal: false, vertical: true)`, and the side inset lives outside too. The pill itself never stretches: `NoticeLayout` proposes `height: nil`.

Desktop already keeps its inset inside: macOS `NoticePresentation` pads inline content `Spacing.xl` (#2483). The iOS `NoticePresentation` (`NoticePresentation.swift:204`) is `content`, a modifier that does nothing.

## Design

Drop the precondition instead of sharing the guard. Placement facts that are the same everywhere move into the platform's `NoticePresentation`; hosts keep only what they alone know, which is the edge and any header to clear.

```swift
// Notice.swift — NoticeView.body loses its trailing .frame(...)
inline
    .modifier(NoticePresentation(pill: pill))
    .task(id: center.posted) { … }

// NoticePresentation.swift, macOS: the frame moves here, same view tree as today
ZStack(alignment: .bottom) { … }
    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)

// NoticePresentation.swift, iOS: stops being a no-op
func body(content: Content) -> some View { content.padding(.horizontal, Spacing.md) }
```

Hosts become plain overlays with nothing to forget:

```swift
// MobileDeckView
.overlay(alignment: deck.resting == .list ? .bottom : .top) {
    NoticeView(center: feed.notices).padding(.top, deck.resting == .list ? 0 : HitTarget.touch)
}
// WorkPanelsView sheet page
.overlay(alignment: .top) { NoticeView(center: feed.notices) }
// MobileReadyView detail sheet
.overlay(alignment: .bottom) { NoticeView(center: feed.notices) }
```

No new type, no new modifier, no `fixedSize` anywhere on iPhone. The brief asks for `fixedSize` on every host; this reaches the same pixels by removing the frame it existed to undo. Pixel equivalence on the deck: under `fixedSize` the max-height frame collapsed to the pill's ideal height and the max-width frame centered it; an overlay aligned `.top`/`.bottom` centers a hugging view the same way.

Unchanged on purpose: edges per host, the `Spacing.xl` gap under the pill, the pill flush under the sheet header divider (the deck panels sit flush under the Work header the same way), the move-from-bottom transition, all Desktop pixels.

## Visual Intent

- **Chrome budget.** No chrome added or removed. The Notice floats over content and reserves no layout space.
- **Hierarchy.** Unchanged. In a sheet the pill now reads as a floating object with stage showing on both sides, not a full-width bar competing with the sheet header.
- **Surfaces and themes.** Existing `NoticePill` only: `.surfaceElement` ground, 1 pt `palette.border`, `CornerRadius.row`, `Typography.text`, `Spacing.md` inset. No new colors, so all bundled themes follow.
- **Visual verification.** Simulator captures `notice-sheet-*` and `notice-ready-sheet-*` plus the existing `notice-long-title-*`, `notice-long-diagnostic-*` (deck must be pixel-unchanged) and `mobile-review-*`, each inspected in Loopflow Dark, Loopflow Light and Terracotta.

## Verify

Headless layout test (new, `WorkActionsTests`, beside `testNoticeBodyFitsThreeLinesWithOrWithoutDiagnostic`): post a Notice long enough to wrap, then at width 390

- `NoticeView` fitted height == `NoticePill` fitted height at width `390 − 2·Spacing.md` + `Spacing.xl`
- which is far below the proposed 844, so nothing fills.

It fails if the inset leaves `NoticePresentation` or the fill frame comes back.

Captures (new): through the real hosts, not a rebuilt overlay.

- `notice-sheet-<theme>`: `MobileDeckView` root, `workspace.sheet.present(.headlessSessions)` as `SessionChatTests:1941` does, post a three-line Notice with a `machine` diagnostic, wait for `presentedViewController` and a nil `transitionCoordinator` as `MobileWorkCreationTests:40` does.
- `notice-ready-sheet-<theme>`: the Waiting detail sheet. `selected` is private `@State`; tap the Waiting row through ViewInspector, or host `waiting.detail(entry)` under the same overlay only if the tap cannot be driven. Record which in the test.

```bash
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/WorkActionsTests -only-testing:LoopflowiOSTests/SessionChatTests
```

Expected: tests pass; PNGs under `.lf/scratch/screenshots/ios`; sheet pills show 12 pt of sheet ground on each side in all three themes; deck captures match a run taken at the base commit before the change.

Desktop: `uv run python scripts/loopflow-dev.py screenshots`, Notice captures unchanged.

## Delete — do not maintain

- `fixedSize(horizontal: false, vertical: true)` and `.padding(.horizontal, Spacing.md)` at `MobileDeckView.swift:84-85`, `WorkPanelsView.swift:148`.
- The hand-copied recipe at `SessionChatTests.swift:687-690`; it keeps only `.padding(.top, HitTarget.touch)`.
- The trailing frame in `NoticeView.body`.

Must survive: deck top clearance of `HitTarget.touch`, `NoticeHold`, the six-second `.task`, Desktop child-window presentation.

## Slices

1. Captures first, at the base commit: the two sheet captures show the edge-to-edge before, the deck captures give the baseline.
2. Move the frame and inset into `NoticePresentation`; strip the hosts and the test copy; add the layout test.
3. Re-capture, inspect every PNG in three themes, compare deck captures to the baseline.

About 30 production lines, 60 test lines. No docs change: `docs/surfaces.md` describes wrap and hold, not insets.

## Considered, not chosen

- **A shared host modifier** (`.notices(center, edge:, clearing:)`) wrapping overlay + padding + `fixedSize`. It names the recipe but a host can still write `NoticeView` bare and get the bug back; it would need a discipline test to hold.
- **One iPhone Notice window above every sheet**, as Desktop's child panel does. It would also reach sheets with no Notice host today (new Work, Machine connection, model switcher) and delete every host. Not here: the edge is per surface (bottom on the list, top where a composer sits), and a pass-through `UIWindow` over sheets is a larger change than this finding. Worth its own Task if Notices posted under those sheets turn out to go unseen.
