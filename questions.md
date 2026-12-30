# Open questions

## Assumed (reversible)

- **`LoopflowMobile/Design/WorkListRow.swift`, not the target root.** The brief says
  "into swift/LoopflowMobile/ beside MobileWorkRow". At the root, `DesignRatchetTests`
  would count the row's 1 `.buttonStyle(.plain)`, 1 `Rectangle()` and 7 `palette.`
  references against a `LoopflowMobile` baseline that is all zeros. A `Design/` subfolder
  keeps the same exemption the file had under `Loopflow/Design/`, mirrors
  `Loopflow/Design/` and `LoopflowMac/Design/`, and leaves the baseline alone. The
  alternative is the target root plus raising three baseline numbers — one `git mv` and
  a fixture edit away if preferred.
- **Extend `DesignDisciplineTests` view rules to `LoopflowMobile`.** Previously
  `LoopflowMobile` had no SwiftUI views, so six view-discipline rules scanned
  `Loopflow` and `LoopflowiOS` but not `LoopflowMobile`. Adding `"LoopflowMobile"` to
  those directory lists keeps `WorkListRow.swift` under the same static checks it had
  before (existing `LoopflowMobile` files have zero matches). Easily reverted in one file
  if `LoopflowMobile` is meant to stay outside those rules.
- **Snapshot scene label** becomes `LoopflowMobile.WorkListRow + LoopflowDesign.StateView`.
  The old label called `StateView` a `Loopflow` type; it lives in `LoopflowDesign`. Free
  text in the snapshot manifest, no reader depends on it.
- **Phone discipline rules follow the row (concept review).** Besides the six rules the
  row already answered to, `workUsesSharedControls` and
  `thePhoneUsesTheSharedButtonStateViewAndSteps` also scan `LoopflowMobile`. Zero matches
  today, so it costs nothing; drop the two extra list entries if `LoopflowMobile` should
  answer only to the shared rules.
- **Use scoped public imports in WorkPaletteTests.** The tests already import Loopflow.
  Importing the row and status by name from LoopflowMobile makes the existing row tests
  fail to compile if either type moves back to Loopflow. The snapshot harness uses a
  regular module import.
- **Reuse the existing target list where it matches.** Rename inputTargets to viewTargets
  for the four checks that now scan exactly the same directories. Keep narrower rules
  explicit, including the measure check that excludes LoopflowiOS.
