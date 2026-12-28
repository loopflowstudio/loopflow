# Open questions — theme text-selection on pages and Mobile

Assumptions taken headless; each is reversible.

1. **Pages use a tint, not the solid fill.** The Task says "::selection using
   textSelectionFill and textSelectionInk". A solid Loopflow Light fill is
   1.01:1 on added diff rows and 1.14:1 in code wells, so the plan writes the
   fill as `rgba(ink, a)` that lands on the solid fill over `surface`. Simpler
   alternative: solid fill everywhere, accept invisible selections on tinted
   rows in light. Not taken.

2. **Is Loopflow Light's `#e5e5e2` meant to be that quiet?** It is the only
   bundled theme under 1.46:1 on its own muted and element surfaces, and Desktop
   has the same collision on code wells and diff lines. Darkening the
   handwritten value, or checking the fill against `surface-muted` too, would
   fix Desktop and make question 1 moot. Left alone: handwritten value.

3. **Mobile caret follows the selection tint.** Solving the tint from the fill
   honors a personal `loopflow-text-selection-fill` (the README's `#dce7f2`
   example) but makes the caret and handles that hue (Loopflow Light: a mid
   grey near `#7d7d6e`; warm themes: a peach). Alternative: `tint = text`,
   neutral caret, explicit fill hues ignored on Mobile.

4. **Unverified iOS facts** (slice 1 measures them): the highlight alpha UIKit
   applies to `tintColor` (assumed ≈ 0.2, constant); iOS WebKit ignoring
   `::selection` and drawing from `WKWebView.tintColor`; whether SwiftUI
   `Text.textSelection(.enabled)` shows a range highlight on iOS at all.

5. **Flow.** This Run is on `desktop`. The Mobile slice needs Simulator
   captures, which the `mobile` flow owns. Either split Mobile into its own
   Task on `mobile`, or run the captures by hand here.
