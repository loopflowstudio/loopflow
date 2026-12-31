# Top air and edge-aware entrance for top-anchored iPhone Notices (9c661d)

Follow-up to 549eba / PR #2488. Indivisible change, one PR, about 40 lines. No Wave placement beyond the Task's own (`flow`).

## Observations

Read from the code at `6390b986ee` and the PR #2488 captures in `/private/tmp/qa549/`.

- `NoticeView.body` (`swift/Loopflow/Services/Notice.swift:147`) hardcodes the bottom edge twice: `.padding(.bottom, Spacing.xl)` and `.transition(.move(edge: .bottom)…)`. It has no idea which edge its host anchored it to.
- Three iPhone hosts anchor it to the top:
  - `WorkPanelsView.swift:147` — sheet pages, directly under `MobileSheetContainerView`'s header `Divider()`.
  - `MobileDeckView.swift:82` — Work panels, pushed down `HitTarget.touch` (44 pt) to clear the panel header.
  - `SessionChatTests.swift:687` — a test stand-in for the Work panel host.
- In those hosts the pill's top border touches the divider (`notice-sheet-Loopflow-Light.png`: divider and pill top are the same line) and its shadow paints over the header. The 20 pt bottom padding is invisible but makes the overlay 20 pt taller than the pill, and the pill enters by sliding up from below, away from the edge it hangs from.
- The shadow is `radius: 8, y: 2`, so it reaches about 6 pt above the pill and 10 pt below.
- Bottom-anchored hosts (`MobileReadyView.swift:104`, the Work list in `MobileDeckView`, four Desktop windows) look right today.
- Desktop draws the pill in a child window placed `Spacing.xl` above the window bottom (`NoticePresentation.swift:126`); `NoticeView.body`'s padded pill shows only until that window attaches.
- Seen in every light capture, not named in the brief: the Notice text is ghosted. `.shadow` sits on an ungrouped view, so each `Text` casts its own shadow onto the pill's fill. This is an inference from the captures and the modifier order; it has not been tested.
- Full `.move(edge:)` travel is the pill's whole height (60–130 pt). From the top that means sliding across the header it is supposed to stay clear of; the overlay is not clipped.

## What to build

A Notice knows which edge it hangs from. It keeps air on that edge only, and enters and leaves through that air.

- **Top-anchored:** `Spacing.md` (12 pt) between the header divider and the pill, nothing below. 12 pt matches the side inset from #2488, so the pill sits evenly inside the corner it hangs in, and it is more than the 6 pt the shadow reaches upward, so the header stays clean.
- **Bottom-anchored:** `Spacing.xl` (20 pt) below, nothing above. Unchanged.
- **Entrance, both edges:** the pill fades in while travelling its own air distance away from the anchored edge (12 pt down from the top, 20 pt up from the bottom) and leaves the same way. It never crosses chrome. Reduce Motion still disables it.
- **Shadow:** flatten the pill before shadowing so the text is crisp.

## Data structure and key functions

One new stored property; `VerticalEdge` is the type, no new enum.

```swift
public struct NoticeView: View {
    let center: NoticeCenter
    let edge: VerticalEdge

    public init(center: NoticeCenter, edge: VerticalEdge = .bottom)
}
```

Body, replacing lines 151–154:

```swift
let air = edge == .top ? Spacing.md : Spacing.xl
pill
    .compositingGroup()
    .shadow(color: palette.shadow, radius: 8, y: 2)
    .padding(edge == .top ? .top : .bottom, air)
    .transition(.offset(y: edge == .top ? -air : air).combined(with: .opacity))
```

Call sites that change:

- `WorkPanelsView.swift:147` → `NoticeView(center: feed.notices, edge: .top)`.
- `MobileDeckView.swift:82` → compute `let edge: VerticalEdge = deck.resting == .list ? .bottom : .top` once and use it for the overlay alignment, the `edge:` argument, and the existing header-clearing padding.
- `SessionChatTests.swift:687` → `edge: .top`, so the `mobile-review-*` captures keep matching the real host.

The five bottom hosts keep `NoticeView(center:)`. Update the doc comment on `NoticeView` to say the host passes the edge it overlays on.

## Constraints

- No new host-side padding. Air lives in `NoticeView`, as the side inset does in `NoticePresentation`; the 44 pt header clearance in `MobileDeckView` stays where it is because it describes that host's header, not the Notice.
- Desktop passes nothing and is unchanged in its resting state: the child-window path ignores `NoticeView.body`'s padding and transition.
- `NoticePill`, `NoticeLayout`, `NoticePresentation`, `NoticeCenter` and the hold recognizer are untouched.
- No new tokens, colors or shapes.

## Visual Intent

- **Chrome budget.** Adds none. Removes 20 pt of invisible overlay height under top-anchored Notices and stops the Notice shadow from tinting the sheet header and the Work panel header.
- **Hierarchy.** Unchanged: the sheet or panel header stays the heading; the Notice floats under it as a separate object with a clear 12 pt gap instead of reading as a slab attached to the divider.
- **Surfaces and themes.** Reuses `NoticePill` as is (`.surfaceElement` ground, `palette.border`, `CornerRadius.row`, `palette.shadow`), `Spacing.md`, `Spacing.xl`. No palette-specific code, so all bundled themes follow.
- **Visual verification.** Simulator captures below, each PNG opened and inspected for Loopflow Dark, Loopflow Light and Terracotta.

## How to verify

Unit, headless:

```sh
uv run python scripts/test_ios.py \
  -only-testing:LoopflowiOSTests/WorkActionsTests/testNoticeViewInsetsAndHugsContentOnPhone
```

`testNoticeViewInsetsAndHugsContentOnPhone` loops both edges over its three Notices and expects:

- height = pill height + `Spacing.md` for `.top`, + `Spacing.xl` for `.bottom`;
- the padding is on the anchored edge and zero on the other (ViewInspector on the pill, as `testNoticeHoldRestartsExpiryOnReleaseOrCancellation` already does);
- width assertions as today.

Captures, headless:

```sh
uv run python scripts/test_ios.py --screenshots --output .lf/scratch/screenshots/head \
  -only-testing:LoopflowiOSTests/WorkActionsTests/testSheetNoticesInsetAcrossThemes \
  -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewScreens
uv run python scripts/diff_screenshots.py /private/tmp/qa549 .lf/scratch/screenshots/head --write .lf/scratch/diff
```

Expected:

- `notice-sheet-{Loopflow-Dark,Loopflow-Light,Terracotta}.png`: 12 pt (36 px at 3×) of sheet ground between the header divider and the pill; no shadow above the divider; Notice text without ghosting.
- `mobile-review-*-{theme}.png` where a Notice shows (`landing`): pill 12 pt lower than before.
- `notice-ready-sheet-*`: pill position identical; the only pixel change is crisper text. If `/private/tmp/qa549` is gone, capture a base from `origin/main` first with the same command.

Motion is not covered by settled-frame captures. QA checks it by eye on a booted Simulator, posting a Notice in a sheet and on the Work list (`xcrun simctl io booted recordVideo` if a record is wanted).

## Delete — do not maintain

- The unconditional `.padding(.bottom, Spacing.xl)` and `.move(edge: .bottom)` in `NoticeView.body`.
- The single-edge height assertion (`content.height + Spacing.xl`) in `testNoticeViewInsetsAndHugsContentOnPhone`.

Must survive: the `Spacing.md` side inset in the iOS `NoticePresentation`, content-hugging height, and the Desktop child-window placement.

## Slices

1. `NoticeView` edge, air, transition and shadow grouping, with the unit test. Riskiest part is `.compositingGroup()` next to the hold gesture and `.textSelection`; if selection or holding breaks, drop the grouping and file the ghosting separately.
2. Three call sites.
3. Captures across the three themes, inspected and diffed against the #2488 set.

## Not in this change

- The Work panel header can be taller than the fixed 44 pt clearance (two-line title, `On <machine>` label, checkout callout), and a Notice then overlaps it. Needs the header's measured height; separate Task if it shows up in practice.
- `palette.shadow` at radius 8 reads heavy on Loopflow Light. A token question across every float, not a Notice question.
