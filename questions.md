# Open questions — theme text-selection on pages and Mobile

Assumptions taken headless; each is reversible.

1. **Pages use a tint, not the solid fill.** The Task says `::selection` using
   `textSelectionFill` and `textSelectionInk`. A solid Loopflow Light fill
   (`#e5e5e2`) is 1.01:1 on added diff rows and 1.14:1 in code wells, so the
   plan writes `--lf-text-selection-fill` as `rgba(ink, a)` solved over
   `surface` (`0.116` Light, `0.213` Dark). Simpler alternative: solid fill
   everywhere, accepting near-invisible selections on tinted rows in Light.
   Not taken.

2. **Is Loopflow Light's `#e5e5e2` meant to be that quiet?** It is the only
   bundled theme under 1.46:1 on its own muted and element surfaces, and
   Desktop has the same collision on code wells and diff lines. Left alone so
   handwritten theme values do not move in this Task.

3. **Mobile caret follows `textSelectionTint`.** Solving the tint from
   `textSelectionFill` at UIKit's measured alpha (`0.20` light / `0.35` dark)
   honors explicit fills (e.g., `#dce7f2` → `#5087be`) and lands at 0/255
   error on Loopflow Light, Loopflow Dark, Terracotta, and all 12 dark themes,
   at the cost of tinting the caret and handles with the same hue (Loopflow
   Light `#7D7D6E`, Loopflow Dark `#A4A6A9`, Terracotta `#C49281`).
   Alternative: `tint = text`, neutral caret, explicit fill hues ignored on
   Mobile. Not taken.

4. **Resolved by iOS 26.5 Simulator probe (2026-12-28):**
   - UIKit highlight alpha is **0.20 in light** and **0.35 in dark** (not a
     single constant) for both `UITextView` and `UITextField`.
   - iOS `WKWebView` **ignores CSS `::selection`** and paints from
     `WKWebView.tintColor` at UIKit's alpha.
   - SwiftUI `Text.textSelection(.enabled)` on iOS draws no range highlight.
   - SwiftUI `.tint(...)` on `TextField` / `TextEditor` cleanly overrides
     ancestor `.tint(...)`, so `MobileNewTaskView` and `MachineConnectionView`
     keep their view-level `.tint(theme.palette.accentInk)` for toolbar and
     navigation controls.

5. **Flow.** This Run is on `desktop`. Mobile Simulator tests and captures
   will run via `uv run python scripts/test_ios.py` in this checkout so both
   Review page and Mobile visuals are inspected before publishing.

6. **A Review page on Mobile takes the page theme's selection, not the Machine
   theme's.** The page ground is Loopflow Light/Dark on every client, so
   `MobileReviewPage`'s web view tint is solved against that ground. With
   Terracotta on the phone, a page selection is Loopflow Dark grey
   `(90, 92, 95)`, the same as in a browser or Desktop, while the Chat composer
   beside it is Terracotta `(111, 75, 64)`. Alternative: Machine theme tint on
   the page, which composites to `(101, 85, 81)` and matches neither. Not taken.


7. Solve the Mobile tint against the base role under each input (surface by default, stage for the composer and model filter, background for the page, surface for New Work inside BorderedSurface). Leave secondary well tints relative to surface so selection retains a visible step as it does in page CSS.

8. Use extended sRGB on Review pages only. The compiled document's tint in dark appearance is slightly above white, which the Simulator verified reaches the authored fill. Native inputs keep clamping to ensure personal theme selections cannot produce out-of-gamut carets.

9. During compression, keep the UIKit and WebKit blending paths separate. Restrict the Review tint helper to the document's color scheme. The composer capture uses layoutIfNeeded() in place of a timed wait. The live switch and all six selection screenshots passed inspection on the disposable Simulator.
