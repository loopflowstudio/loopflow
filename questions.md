# Open questions

## Assumed (reversible)

- **`LoopflowMobile/Design/WorkListRow.swift`, not the target root.** The brief says
  "into swift/LoopflowMobile/ beside MobileWorkRow". At the root, `DesignRatchetTests`
  would count the row's 1 `.buttonStyle(.plain)`, 1 `Rectangle()` and 7 `palette.`
  references against a `LoopflowMobile` baseline that is all zeros. A `Design/` subfolder
  keeps the same exemption the file had under `Loopflow/Design/` and leaves the baseline
  alone. The alternative is the root plus raising three baseline numbers — one `git mv`
  and a fixture edit away if preferred.
- **Snapshot scene label** becomes `LoopflowMobile.WorkListRow + LoopflowDesign.StateView`.
  The old label called `StateView` a `Loopflow` type; it is in `LoopflowDesign`. Free text,
  no reader depends on it.
