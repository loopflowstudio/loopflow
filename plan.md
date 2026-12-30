# Move WorkListRow and WorkListRowStatus into LoopflowMobile

Follow-up from f6bf66 (PR #2450, merged as 62df58f2ea) ship-review f1, choice 1a.

## What to build

`WorkListRow` and `WorkListRowStatus` are phone-only: every production caller is
`swift/LoopflowiOS/WorkListView.swift` or `swift/LoopflowMobile/MobileWorkList.swift`
(`MobileWorkRow.status`). They sit in the `Loopflow` target, so `LoopflowMac` compiles
and ships them without calling them. Move the file, unchanged, to the `LoopflowMobile`
target. Nothing a person sees changes; the phone's Work list renders the same pixels.

An **indivisible change**: one `git mv`, three import/label edits, two doc lines, one PR.

## Observations (checked at 62df58f2ea)

- `LoopflowMac` depends on `Loopflow` + `LoopflowDesign` only (`Package.swift`,
  `project.yml`); no file under `swift/LoopflowMac/` names either type.
- `LoopflowMobile` depends on `Loopflow` + `LoopflowDesign`; `LoopflowTests` and
  `LoopflowiOSTests` both depend on `LoopflowMobile`. No manifest edits needed —
  SwiftPM and xcodegen (`sources: [LoopflowMobile]`) both recurse.
- Everything the file reaches is already `public` across the module line:
  `WorkExecution.statusWord` / `.sentence`, `WorkExecution.statusMark`
  (`Loopflow/Design/WorkExecution+StatusMark.swift`), `StatusDot.Mark`, `WorkTone.ink(in:)`,
  `Spacing`, `Typography`, `HitTarget`, `\.palette`.
- `DesignRatchetTests` counts `.buttonStyle(.plain)`, shape constructors and `palette.`
  references per target, skipping any path with a `Design` component. `LoopflowMobile`'s
  baseline is all zeros. The row has 1 plain button style, 1 `Rectangle()`, 7 `palette.`
  references — at the target root it would raise three zeros.
- `DesignDisciplineTests` exempts `relative.contains("/Design/")` the same way; none of
  its rules scan `LoopflowMobile` today, so the row is unaffected either way.

## Data structures

No type changes. `WorkListRowStatus` and `WorkListRow` keep their names, cases,
initializers and `public` access; only the owning module changes
(`Loopflow.WorkListRow` → `LoopflowMobile.WorkListRow`).

## The change

1. `git mv swift/Loopflow/Design/WorkListRow.swift swift/LoopflowMobile/Design/WorkListRow.swift`,
   adding `import Loopflow` (for `WorkExecution`) above the existing `LoopflowDesign` /
   `SwiftUI` imports. `LoopflowMobile/Design/` is new: the phone target's domain-adapter
   folder, mirroring `Loopflow/Design/`, so the ratchet's existing "outside Design/" scope
   covers it and the baseline stays at zero.
2. `swift/LoopflowTests/WorkPaletteTests.swift`: add `@testable import LoopflowMobile`
   (two tests build `WorkListRow`).
3. `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift`: add `import LoopflowMobile`;
   relabel the scene `"LoopflowMobile.WorkListRow + LoopflowDesign.StateView"` (the label
   is free text in the snapshot manifest; `StateView` has lived in `LoopflowDesign`
   all along).
4. `DESIGN.md` line 5: domain adapters live in a target's `Design/` folder —
   `swift/Loopflow/Design/` (the controls in `TaskWorkflowControls.swift`) for both apps,
   `swift/LoopflowMobile/Design/` (`WorkListRow`) for the phone.
   `swift/README.md` line 4: same split, one clause.

Untouched and already correct: `MobileWorkList.swift` (same module now),
`LoopflowiOS/WorkListView.swift`, `MobileAgentsTests.swift`, `WorkFeedTests.swift`
(all import `LoopflowMobile`). `WorkExecution+StatusMark.swift` stays in `Loopflow/Design/` —
Desktop's sidebar, outliner, detail and agents drawer call `statusMark`.

## Delete — do not maintain

- `swift/Loopflow/Design/WorkListRow.swift` at its old path: no re-export, no
  `typealias`, no `@_exported import`. Survives: the file's contents, byte-for-byte
  apart from the added import.

## Constraints

- No `Package.swift` / `project.yml` / `ios.yml` dependency edits; `LoopflowMac` must not
  gain a `LoopflowMobile` dependency.
- `design_ratchet_baseline.json` is not edited.
- No visual change; any pixel difference in `mobile/work-list-rows` is a bug.

## Visual Intent

- **Chrome budget.** None added, folded or removed; no header, pane or composer is touched.
- **Hierarchy.** Unchanged: title leads in `Typography.text`, the meta line
  (identifier, status word, Auto, context) recedes in `Typography.meta` secondary ink.
- **Surfaces and themes.** Same `LoopflowDesign` primitives (`Typography`, `Spacing`,
  `HitTarget.control`, `palette.selectionFill`, `WorkTone.ink`); status word keeps its
  tone ink, healthy/idle rows stay neutral across all bundled themes.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`, then open
  `.lf/scratch/screenshots/mobile/work-list-rows*` in `Loopflow Dark`, `Loopflow Light`
  and `Terracotta` and compare against a capture taken at the base commit — expected
  identical. A Simulator capture of the phone Work list confirms the iOS build links.

## How to verify

Run with `LF_*` unset and `< /dev/null`, one Cargo/Swift build at a time.

- `swift build --build-tests --package-path swift` — compiles; proves Desktop builds
  without the row and the macOS test target finds it through `LoopflowMobile`.
- `swift test --skip-build --package-path swift --filter 'WorkPaletteTests|MobileAgentsTests|DesignRatchetTests|DesignDisciplineTests'`
  — pass, ratchet baseline untouched.
- `grep -rn WorkListRow swift/Loopflow swift/LoopflowMac` — no output.
- `uv run python scripts/check_swift_multiplatform_boundaries.py && uv run python scripts/check_repo_rules.py` — clean.
- `uv run python scripts/test_ios.py` (or the iOS suite `scripts/test.py --list` names) —
  `WorkFeedTests.testWorkListRowShowsWhatTheMachineSaysOfIt` passes.
- Screenshots as under Visual Intent.

## Slices

1. Move + import, build tests (the only step that can fail in a surprising way).
2. Test imports and snapshot label; focused Swift tests.
3. Docs lines; screenshots; iOS build.

## Placement

Child of LOO-1270 in the `flow` Wave, as filed. No follow-ups.
