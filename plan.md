# Move `WorkListRow` and `WorkListRowStatus` into `LoopflowMobile`

Follow-up from f6bf66 (PR #2450, merged at `62df58f2ea`) ship-review f1, choice 1a.

## Outcome & demo

`WorkListRow` and `WorkListRowStatus` move from the `Loopflow` target to `LoopflowMobile` so `LoopflowMac` stops compiling and shipping phone-only list row views. Nothing visible changes on Desktop or Mobile; the phone's Work list renders pixel-for-pixel the same.

**Headless acceptance check** (run with `LF_*` unset and `< /dev/null`):

```bash
test -z "$(rg -l 'WorkListRow' swift/Loopflow swift/LoopflowMac)" \
  && swift build --build-tests --package-path swift \
  && swift test --skip-build --package-path swift \
       --filter 'WorkPaletteTests|MobileAgentsTests|DesignRatchetTests|DesignDisciplineTests' \
  && uv run python scripts/check_swift_multiplatform_boundaries.py \
  && uv run python scripts/check_repo_rules.py
```

And on the iOS Simulator:

```bash
uv run python scripts/test_ios.py \
  -only-testing:LoopflowiOSTests/WorkFeedTests/testWorkListRowShowsWhatTheMachineSaysOfIt
```

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `swift/Loopflow/Design/WorkListRow.swift` | `deleted` | Moved via `git mv` out of `Loopflow`; no re-export, `typealias`, or `@_exported import`. |
| `swift/LoopflowMobile/Design/WorkListRow.swift` | `survives` | Same file under `LoopflowMobile`'s domain-adapter `Design/` folder (mirroring `Loopflow/Design/` and `LoopflowMac/Design/`), plus `import Loopflow` for `WorkExecution`. |
| `WorkListRow` | `survives` | Phone Work-list row view (`LoopflowMobile.WorkListRow`); public API, layout, tokens, and accessibility IDs unchanged. |
| `WorkListRowStatus` | `survives` | Phone row status projection (`.execution`, `.pending`, `.unavailable`) bridging `WorkExecution` and local pending/offline states into `WorkListRow`. |
| `MobileWorkRow.status` | `survives` | Same-module property in `swift/LoopflowMobile/MobileWorkList.swift` computing `WorkListRowStatus?`. |
| `WorkExecution.statusMark` | `survives` | Stays in `swift/Loopflow/Design/WorkExecution+StatusMark.swift`; Desktop's sidebar, outliner, detail, and agents drawer call it directly. |
| `WorkListRowStatus.mark` | `survives` | Read by `swift/LoopflowiOS/AgentsGrid.swift` (`StatusDot(status?.mark ?? .none)`); the row view itself reads only `tone`. |
| `swift/LoopflowMobile/Design/` | `survives` | New one-file folder. `/Design/` is what both `DesignRatchetTests` and `DesignDisciplineTests` read as "domain adapter"; the row keeps that category at its new owner instead of raising a zero baseline. |
| `OffscreenSnapshotHarnessTests.Scene.workListRows` label | `collapsed` | Free-text manifest label updated from `"Loopflow.WorkListRow + Loopflow.StateView"` to `"LoopflowMobile.WorkListRow + LoopflowDesign.StateView"` to match actual owning modules. |

No migration-only pieces or compatibility shims.

## Source of truth & affected surfaces

- **Canonical owner:** `swift/LoopflowMobile/Design/WorkListRow.swift` (`public enum WorkListRowStatus`, `public struct WorkListRow`).
- **Module graph (unchanged):**
  - `LoopflowMac` depends on `Loopflow` and `LoopflowDesign` only — drops `WorkListRow` automatically.
  - `LoopflowMobile` already depends on `Loopflow` and `LoopflowDesign` in `swift/Package.swift` and `swift/project.yml` (recursive source discovery via `path: "LoopflowMobile"` and `sources: [LoopflowMobile]`).
  - `LoopflowTests`, `LoopflowiOS`, and `LoopflowiOSTests` already depend on `LoopflowMobile`.
  - Every `Loopflow` symbol `WorkListRow.swift` reads (`WorkExecution`, `WorkExecution.statusWord`, `WorkExecution.sentence`, `WorkExecution.statusMark`) is already `public`.
- **Consumers:**
  - `swift/LoopflowMobile/MobileWorkList.swift` — same module now; no edit needed.
  - `swift/LoopflowiOS/WorkListView.swift` — already imports `LoopflowMobile`; no edit needed.
  - `swift/LoopflowTests/MobileAgentsTests.swift` and `swift/LoopflowiOSTests/WorkFeedTests.swift` — already `@testable import LoopflowMobile`; no edit needed.
  - `swift/LoopflowTests/WorkPaletteTests.swift` — add `import LoopflowMobile` (plain import verifies `public` visibility across the module boundary).
  - `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` — add `import LoopflowMobile` and update the `.workListRows` scene label.
- **Static checks & docs:**
  - `swift/LoopflowTests/DesignDisciplineTests.swift` — add `"LoopflowMobile"` to eight directory lists:
    - the six rules the row was under in `Loopflow` (`noLeadingEdgeStripes`, `everyFontComesFromTheRamp`, `everyMeasureIsNamed`, `noStockBorderedButtons`, `noRetiredFrameParts`, `serifStaysOnReadingPagesAndPlaceTitles`), so it loses no check;
    - the two phone rules (`workUsesSharedControls`, `thePhoneUsesTheSharedButtonStateViewAndSteps`), because a phone-only view now answers to the phone's rules wherever it is filed (concept review; probed at `62df58f2ea`: zero matches in `swift/LoopflowMobile/` and in `WorkListRow.swift`).
    - Retitle the `@Test` names that enumerate targets (`noStockBorderedButtons`, `thePhoneUsesTheSharedButtonStateViewAndSteps`) so they do not claim a narrower scope than they scan.
  - `swift/LoopflowTests/DesignRatchetTests.swift` — already scans `LoopflowMobile` while skipping `Design/` subfolders; `design_ratchet_baseline.json` stays untouched at all zeros for `LoopflowMobile`.
  - `DESIGN.md` (line 5), `swift/README.md` (line 4), and `swift/LoopflowiOS/README.md` (line 18) — updated in place to note that shared domain adapters stay in `swift/Loopflow/Design/` and phone-only domain adapters (`WorkListRow`) live in `swift/LoopflowMobile/Design/`.
- **Absent & error states (unchanged):** `WorkListRowStatus(execution)` returns `nil` when `execution.statusWord == nil` (idle/ended Work renders without a status label); `.unavailable(reason)` renders `"Unavailable"` with the server/cache reason; `.pending(_, reason:)` renders the secondary reason line when present.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed; no header, pane, or composer is touched.
- **Hierarchy.** Unchanged: title leads in `Typography.text` (`Typography.textStrong` on parent rows with `openCount`), metadata (identifier, status word, `Auto`, context) recedes in `Typography.meta` secondary ink.
- **Surfaces and themes.** Same `LoopflowDesign` primitives (`Typography`, `Spacing`, `HitTarget.control`, `palette.selectionFill`, `WorkTone.ink`); status word keeps its tone ink while healthy/idle rows stay neutral across all 24 bundled themes.
- **Visual verification.**
  1. Offscreen snapshots: `uv run python scripts/loopflow-dev.py screenshots`, then inspect `.lf/scratch/screenshots/mobile/work-list-rows*` in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` — expected pixel-identical to base `62df58f2ea`.
  2. iOS Simulator capture: `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests/testPendingPauseAcrossThemes`, then inspect `work-pausing-Loopflow Light.png`, `work-pausing-Loopflow Dark.png`, and `work-pausing-Terracotta.png` in `.lf/scratch/screenshots/` to confirm `LoopflowiOS` links and renders `WorkListRow` cleanly.

## Boundaries & security

- **Security and privacy:** No change to auth, secrets, network transport, persistence, or untrusted input; `lf security-review` is not needed.
- **Module boundaries:**
  - `LoopflowMac` must never gain a `LoopflowMobile` dependency.
  - `swift/LoopflowMobile/` is in `SHARED_PREFIXES` of `scripts/check_swift_multiplatform_boundaries.py`; `WorkListRow.swift` uses only `Loopflow`, `LoopflowDesign`, and `SwiftUI` (zero platform-only imports, zero `#if` blocks).
  - `scripts/macos_inputs.py` and `scripts/test.py` already include `swift/LoopflowMobile/` in `IOS_INPUTS` and `_SWIFT_TEST_INPUTS`, so CI runs both `swift` and `ios` suites automatically.

## What goes

- **Deleted path:** `swift/Loopflow/Design/WorkListRow.swift` (moved via `git mv` with no compatibility alias).
- **Exclusions (leave untouched):**
  - `swift/Loopflow/Design/WorkExecution+StatusMark.swift` (shared with `LoopflowMac`).
  - `swift/Package.swift`, `swift/project.yml`, `swift/ios.yml`, `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`.
  - Fictional sample strings mentioning `"WorkListRow.swift"` / `"WorkListRowStatusTests"` inside `OffscreenSnapshotHarnessTests.swift` chat/diff fixtures (lines 1004, 1093, 1155, 1275).

## Passes

Single indivisible pass:

1. `git mv swift/Loopflow/Design/WorkListRow.swift swift/LoopflowMobile/Design/WorkListRow.swift` and add `import Loopflow` at the top of the file.
2. Add `import LoopflowMobile` to `swift/LoopflowTests/WorkPaletteTests.swift` and `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift`; update the `.workListRows` scene label in `OffscreenSnapshotHarnessTests.swift`.
3. Add `"LoopflowMobile"` to the eight directory lists in `swift/LoopflowTests/DesignDisciplineTests.swift` (six inherited rules plus the two phone rules) and retitle the two `@Test` names that enumerate targets.
4. Verify the domain-adapter location notes already updated in `DESIGN.md`, `swift/README.md`, and `swift/LoopflowiOS/README.md` still match the final file layout.
5. Run the headless acceptance checks, offscreen screenshots, and Simulator `WorkFeedTests` + `SessionChatTests/testPendingPauseAcrossThemes` captures, and inspect the rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Deferred findings

For `ship-review`; none blocks this move.

- **Three row nouns.** `LoopflowDesign.WorkRow` (Desktop outliner row view), `LoopflowMobile.MobileWorkRow` (phone row data) and `LoopflowMobile.WorkListRow` (phone row view). After the move the last two share a module and differ by one word. A rename (for example the view becoming `MobileWorkRowView`, or the data becoming the unprefixed noun) is a separate outcome: about 40 call sites across `LoopflowMobile`, `LoopflowiOS` and three test files, plus accessibility-ID and snapshot names to keep stable.
- **"Which targets hold views" is spelled eight times** in `DesignDisciplineTests.swift`, each list slightly different; this move edits all eight. One named list per audience (shared, Desktop, phone) would make the next target move a one-line change. Separate outcome, test-only, small.
- **`LoopflowMobile` gains its first `import SwiftUI`.** Until now the module held phone state and no views (two files import `LoopflowDesign` for value types only). Note, not a finding: the alternative owner, `LoopflowiOS`, is not in `swift/Package.swift`, so the macOS snapshot harness and `WorkPaletteTests` could not reach the row there.
- **`WorkListRowStatus` could sit at the target root beside `MobileWorkRow`** (it is data and has zero ratchet matches) with only the view under `Design/`. Kept as one file so `git mv` carries history and the status vocabulary stays next to the one view that draws it.
