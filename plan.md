# Unify Mobile TaskDiffView onto DiffSurface and palette.diffLine (Task 0415fa)

Follow-up from 51ca78 (PR #2397) ship-review f2 (choice 2a). Indivisible Swift UI change, one small PR (~-80 / +40 lines), running on the `mobile` flow.

## Outcome & demo

Mobile's `TaskDiffView` (`swift/LoopflowiOS/TaskWorkspaceView.swift:843`) renders through `LoopflowDesign.DiffSurface` and `LoopflowPalette.diffLine` instead of hand-styled `PatchLine` rows. On iPhone, opening a file diff from Changes or a chat/terminal file link shows aligned old/new line numbers, `+`/`−` markers, word-level change fills, muted `textSecondary` hunk headers on `codeWell`, selectable/copyable text (`.textSelection(.enabled)`), and target-line highlight + centering (`selectionFill`). Desktop's `WorkChangesView` behavior is unchanged.

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter 'SessionLinksTests|WorkCompanionTests|WorkPaletteTests|DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/check_swift_multiplatform_boundaries.py && uv run python scripts/check_repo_rules.py
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/SessionChatTests/testTranscriptFileLinksOpenADiffOrTheWholeFile \
  -only-testing:LoopflowiOSTests/SessionTerminalTests/testTerminalLinkNoticeAndFileSheet \
  -only-testing:LoopflowiOSTests/MachineThemeTests/testTaskDiffViewRendersDiffSurfaceAcrossThemes
```
Then directly inspect the exported PNGs in `.lf/scratch/screenshots/` across `Loopflow Light`, `Loopflow Dark`, and `Terracotta` (both `terminal-diff-*.png` for line-42 target centering and the mixed hunk/word-diff/truncation captures).

## Noun inventory

| Noun | Location | Disposition | Role / reason |
|---|---|---|---|
| `PatchLine` (`Kind`, `parse`) | `swift/Loopflow/Models/TaskWorkspace.swift:177-205` | **deleted** | Only `TaskDiffView` and one unit test used it; superseded by `ReviewDiff.parse` + `ReviewFile.rows`. |
| `TaskDiffView` `@Environment(\.theme)` & row `switch` | `swift/LoopflowiOS/TaskWorkspaceView.swift:850, 875-888` | **deleted** | Replaced by `DiffSurface` + `InlineCallout` reading `@Environment(\.palette)` internally. |
| `DiffSurface` & `DiffSurface.Row` | `swift/LoopflowDesign/Data/DiffSurface.swift` | **survives** | Shared two-axis unified-diff view; gains `selected: Set<Int> = []`, `inset: CGFloat = 0` (row-level horizontal padding inside the full-bleed `ScrollView` and `.background(paint.fill)`), and `select: ((Int) -> Void)? = nil` (omits `.onTapGesture` for read-only callers). |
| `LoopflowPalette.diffLine` | `swift/LoopflowDesign/Data/DiffSurface.swift:108` | **survives** | Single source of truth for diff markers, line/word tints, `codeWell` hunks, `selectionFill` cursor, and gutter inks. |
| `ReviewDiff` & `ReviewFile.rows` | `swift/Loopflow/Models/DiffPatch.swift`, `swift/Loopflow/Design/DiffSurface+Review.swift` | **survives** | Canonical unified-diff parser (CRLF stripping, word-level spans, `\ No newline` filtering) and `[DiffSurface.Row]` projection. |
| `TaskDiffSnapshot` & `RegistryQuery.workDiff` | `swift/Loopflow/Models/TaskWorkspace.swift`, `swift/Loopflow/Services/RegistryQuery.swift` | **survives** | Unchanged wire DTO and RPC backed by Rust `task_diff` / `diff_snapshot` (always emits `diff --git` headers via `PINNED_PATCH_FLAGS`). |
| `TaskDiffView` & `TaskDiffView.Patch` | `swift/LoopflowiOS/TaskWorkspaceView.swift:843` | **survives** | Mobile sheet view; `Patch` reshaped to `(rows: [DiffSurface.Row], maximum: Int, target: Int?, binary: Bool, truncated: Bool)`, computed off `@MainActor`. |
| `CodeScroll` | `swift/LoopflowiOS/TaskWorkspaceView.swift:749` | **survives (for now)** | Still used by `TaskFileView`; dropped from `TaskDiffView` (`DiffSurface` owns its own two-axis scroll and `ScrollViewReader`). Candidate for deletion in a separate follow-up unifying `TaskFileView` onto `CodeSurface`. |
| `CompanionPatch` | `swift/LoopflowMac/Work/WorkChangesView.swift:23` | **survives** | Desktop-only model adding hunk stepping (`n`/`p`), whole-file source jumps (`source(at:)`), and `ReviewComments` note anchoring (`anchor(at:)`, `contains(_:)`, `selected(by:)`). Distinct Desktop behavior justifies survival. |
| `ChatTurnDiffCard` / `ChatTurnDiffFile` | `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift` | **survives** | Inline wrapped diff card inside Chat (no nested two-axis scroll, 1,000-UTF-16-unit line cap, inline per-line note editors); already uses `ReviewDiff` + `ReviewFile.rows` + `palette.diffLine`. Distinct inline behavior justifies survival. |

**Migration-only pieces:** none (no schema, wire DTO, or storage changes).

## Design

### 1. Optional tap handler, defaults, and row-level horizontal inset on `DiffSurface`

In `swift/LoopflowDesign/Data/DiffSurface.swift`, make `select` optional, default `cursor` / `selected`, and add row-level horizontal `inset: CGFloat = 0`:

```swift
let cursor: Int?
let selected: Set<Int>
let inset: CGFloat
let select: ((Int) -> Void)?

public init(rows: [Row], maximum: Int, cursor: Int? = nil, selected: Set<Int> = [],
            inset: CGFloat = 0, select: ((Int) -> Void)? = nil) { ... }
```

- **Read-only rows (`select == nil`):** In `body`, attach `.contentShape(Rectangle()).onTapGesture { select(index) }` only when `select != nil`. On iPhone, a row tap would move `cursor` and trigger `scrollTo(... anchor: UnitPoint(x: 0, y: 0.5))` under the finger, and an enclosing tap gesture competes with native long-press text selection. Defaulting `selected: Set<Int> = []` removes ceremonial empty sets on read-only callers.
- **Row-level horizontal `inset`:** Apply `.padding(.horizontal, inset)` inside `line(at:metrics:width:)` after `.fixedSize()` and before `.overlay { GeometryReader ... }` (`LineWidth`), `.frame(minWidth: width, alignment: .leading)`, and `.background(paint.fill)`. Because `DiffSurface` owns its two-axis `ScrollView`, padding outside `DiffSurface` would clip horizontal scrolling `16 pt` inside the iPhone screen edges and stop row fills (`codeWell`, `diffAdded`, `diffRemoved`, `selectionFill`) short of the sheet edges. Row-level `inset: Spacing.md` keeps the `ScrollView` and row fills full-bleed edge-to-edge, aligns gutters and hunk headers with `MobileSheetContainerView`'s header left edge, and preserves `Spacing.md` trailing breathing room when scrolled to the end of a long line.
- **Desktop unchanged:** `WorkChangesView`, `DesignCatalogView`, and `WorkCompanionTests` keep passing trailing closures with default `inset: 0` and zero behavior or layout change.
- **O(1) gutter sizing:** Keep `maximum: Int` as an explicit parameter so callers precompute it off the main thread and `DiffSurface.body` stays $O(1)$ (`CodeMetrics(maximum:)`).

### 2. Unify `TaskDiffView` onto `DiffSurface`

In `swift/LoopflowiOS/TaskWorkspaceView.swift`:
- Drop `@Environment(\.theme)` from `TaskDiffView`.
- Reshape `TaskDiffView.Patch`:
  ```swift
  private struct Patch: Sendable {
      let rows: [DiffSurface.Row]
      let maximum: Int
      let target: Int?
      let binary: Bool
      let truncated: Bool
  }
  ```
- Parse off `@MainActor` inside `load()` (matching `WorkChangesView` and `ChatTurnDiffCard`):
  ```swift
  let snapshot = try await client.query.workDiff(work: WorkId(task.id), path: path, machine: machine)
  guard !Task.isCancelled else { return }
  let parsed = await Task.detached {
      let file = snapshot.binary ? nil : ReviewDiff.parse(snapshot.patch).files.first
      let binary = snapshot.binary || file?.status == .binary
      let rows = binary ? [] : (file?.rows ?? [])
      let target = line.flatMap { number in rows.firstIndex { $0.new == number } }
      let maximum = rows.reduce(0) { max($0, $1.old ?? 0, $1.new ?? 0) }
      return Patch(rows: rows, maximum: maximum, target: target, binary: binary, truncated: snapshot.truncated)
  }.value
  guard !Task.isCancelled else { return }
  if let line, parsed.target == nil {
      sheet.replace(.diff(path: path, line: line), with: .file(path: path, line: line))
      return
  }
  diff = .value(parsed)
  ```
- Render `.value(let diff)`:
  ```swift
  case .value(let diff) where diff.binary:
      StateView("Binary file")
  case .value(let diff):
      VStack(alignment: .leading, spacing: Spacing.sm) {
          if diff.truncated {
              InlineCallout("The rest of this diff is too long to show.", tone: .stopped)
                  .padding([.horizontal, .top], Spacing.md)
          }
          if diff.rows.isEmpty {
              StateView("No text changes")
          } else {
              DiffSurface(rows: diff.rows, maximum: diff.maximum, cursor: diff.target, inset: Spacing.md)
          }
      }
  ```

## Source of truth & affected surfaces

- **Canonical source:** `RegistryQuery.workDiff` → `TaskDiffSnapshot` (Rust `diff_snapshot` / `patch_snapshot`, emitting `git diff --find-renames --no-color --no-ext-diff --src-prefix=a/ --dst-prefix=b/` and `git diff --no-index` for untracked files so every non-empty patch begins with `diff --git`).
- **Consumers of `DiffSurface`:**
  - Desktop `WorkChangesView` (`swift/LoopflowMac/Work/WorkChangesView.swift:183`) — unchanged (`select` closure provided).
  - Mobile `TaskDiffView` (`swift/LoopflowiOS/TaskWorkspaceView.swift:843`) — read-only (`select: nil`), reached from `TaskChangesView`, `SessionFileReferenceView`, and `MobileSheetContainerView` Back navigation.
  - `DesignCatalogView` and `WorkCompanionTests` — unchanged.
- **Absent / error states in `TaskDiffView`:**
  - `.loading` → `ProgressView()` on `.ground(\.stage)`.
  - `.failed(message)` → `StateView("Couldn’t load", sentence: message)` + accent `"Try again"` button.
  - `binary` (`snapshot.binary || file?.status == .binary`) → `StateView("Binary file")` (or `.file` fallback if a `line` link was tapped, matching prior behavior).
  - `rows.isEmpty` (mode-only change or empty patch with `line == nil`) → `StateView("No text changes")`, matching Desktop `WorkChangesView`.
  - `line != nil && target == nil` → `sheet.replace(.diff(path: path, line: line), with: .file(path: path, line: line))`.
  - `truncated` → `InlineCallout("The rest of this diff is too long to show.", tone: .stopped)` above `DiffSurface` (`tone: .stopped` keeps `textSecondary` ink rather than `.failure` red, honoring `DESIGN.md`'s rule against failure ink on diffs).

## Boundaries & security

- **Payload & CPU bounds:** Rust `patch_snapshot` caps `patch` at `MAX_FILE_BYTES` (1 MiB) and sets `truncated = true`. `ReviewDiff.parse` caps word-diff LCS at `160_000` token pairs per changed line pair and move-detection LCS at `250_000` line pairs. Parsing inside `Task.detached` keeps `@MainActor` free on iPhone; `DiffSurface` uses `LazyVStack` with precomputed $O(1)$ `CodeMetrics`.
- **Cancellation:** `Task.isCancelled` is checked after both the `workDiff` fetch and the detached parse so dismissed sheets never write stale state.
- **Security and privacy:** No changes to auth, secrets, outbound data, Tailscale/mobile transport, or wire DTOs. `lf security-review` is not needed.

## Visual Intent

- **Chrome budget:** `TaskDiffView` lives inside `MobileSheetContainerView` (one sheet header with filename, `"Whole file"`, and Close). No new chrome is added; `TaskDiffView`'s `@Environment(\.theme)` and hand-styled `PatchLine` rows are deleted. Truncation (when set) uses one `InlineCallout(..., tone: .stopped)` inset by `Spacing.md`.
- **Hierarchy:** Code in `Typography.mono` (`palette.text`) dominates in a one-second squint; dual line-number gutters (`CodeMetrics`), `+`/`−` markers, and hunk headers recede into `palette.textSecondary`. A linked target line opens centered with `palette.selectionFill`. Zero extra cards, borders, or left accent bars.
- **Surfaces and themes:** Composes strictly from `LoopflowDesign` (`DiffSurface`, `HighlightedText`, `CodeMetrics`, `StateView`, `InlineCallout`, `.ground(\.stage)`). All line/word/hunk/cursor fills come from `palette.diffLine`, verified at ≥ 4.5:1 across all 24 built-in themes by `WorkPaletteTests`. Row-level `DiffSurface(..., inset: Spacing.md)` aligns the gutter and hunk headers with `MobileSheetContainerView`'s header left edge (`Spacing.md`) and `InlineCallout` while keeping the `ScrollView` and row fills full-bleed edge-to-edge (Desktop keeps default `inset: 0`).
- **Visual verification:** Capture and directly inspect Simulator PNGs across `Loopflow Light`, `Loopflow Dark`, and `Terracotta` covering both `SessionTerminalTests/testTerminalLinkNoticeAndFileSheet` (`terminal-diff-*.png`, line-42 target centering) and a dedicated `MachineThemeTests/testTaskDiffViewRendersDiffSurfaceAcrossThemes` capture (hunk header, context, removed/added lines with word highlights, cursor, and truncation callout).

## What goes

- `PatchLine` (`swift/Loopflow/Models/TaskWorkspace.swift:176-205`) — deleted.
- `SessionLinksTests.diffRowsFollowNewLineNumbersAcrossHunks` (`swift/LoopflowTests/SessionLinksTests.swift:18-38`) — deleted and replaced with a test pinning `ReviewDiff.parse(...).files.first?.rows` across two hunks, `\ No newline at end of file`, CRLF stripping, and word-level change spans (with a `diff --git` header).
- `TaskDiffView`'s `@Environment(\.theme)`, `CodeScroll` usage, and manual row `switch` (`swift/LoopflowiOS/TaskWorkspaceView.swift:843-917`) — deleted.
- `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`: lower `LoopflowiOS.paletteReference` from `45` to `41` (4 `theme.palette.*` references removed from `TaskDiffView`).
- **Exclusions:** `CodeScroll` remains for `TaskFileView`; `CompanionPatch` stays Desktop-only; `ChatTurnDiffCard` stays as-is (inline wrapped diff); Mobile line notes / row tap remain out of scope (`select: nil`).

## Passes

1. **Unify `DiffSurface` & `TaskDiffView`, delete `PatchLine`, update tests & ratchet.**
   - Update `DiffSurface.init` with `cursor: Int? = nil`, `selected: Set<Int> = []`, `inset: CGFloat = 0`, and `select: ((Int) -> Void)? = nil`; omit `.contentShape` + `.onTapGesture` when `select == nil`, and apply `.padding(.horizontal, inset)` inside `line(at:metrics:width:)` after `.fixedSize()` and before `LineWidth` measurement, `.frame(minWidth: width, alignment: .leading)`, and `.background(paint.fill)`.
   - Rewrite `TaskDiffView` onto `ReviewDiff.parse` (in `Task.detached`) + `DiffSurface(rows: diff.rows, maximum: diff.maximum, cursor: diff.target, inset: Spacing.md)` + `InlineCallout(..., tone: .stopped)` + `StateView("No text changes")` / `StateView("Binary file")`.
   - Delete `PatchLine` from `TaskWorkspace.swift`.
   - Replace `SessionLinksTests.diffRowsFollowNewLineNumbersAcrossHunks` with `ReviewDiff.parse(...).files.first?.rows` coverage (multi-hunk `new` numbers, `\ No newline`, CRLF, word spans) and verify `DiffSurface` with `select: nil` and `inset` in `WorkCompanionTests` (or `SessionLinksTests`).
   - Update `LoopflowiOS.paletteReference` (`45` → `41`) in `design_ratchet_baseline.json`.
   - Verify with `scripts/test_desktop.sh --filter 'SessionLinksTests|WorkCompanionTests|WorkPaletteTests|DesignDisciplineTests|DesignRatchetTests'` and `scripts/check_swift_multiplatform_boundaries.py` + `scripts/check_repo_rules.py`.

2. **Simulator tests & rendered screenshot inspection.**
   - Add `testTaskDiffViewRendersDiffSurfaceAcrossThemes` in `swift/LoopflowiOSTests/MachineThemeTests.swift` rendering `TaskDiffView` with a hunk header, context, removed/added word-diff lines, cursor line, long line verifying horizontal scroll, and truncated `InlineCallout` across `Loopflow Light`, `Loopflow Dark`, and `Terracotta`.
   - Run `uv run python scripts/test_ios.py --screenshots` for the new test, `SessionChatTests/testTranscriptFileLinksOpenADiffOrTheWholeFile`, and `SessionTerminalTests/testTerminalLinkNoticeAndFileSheet`.
   - Inspect every PNG in `.lf/scratch/screenshots/` across all three themes; check full-bleed row fills, `Spacing.md` gutter alignment with the sheet header, word highlights, muted hunk header on `codeWell`, cursor centering on line 42, and callout spacing; refine if needed and re-capture.

## Documentation

- `DESIGN.md` — updated the `DiffSurface` reference under **Data** with read-only usage (`select: nil`), row-level horizontal `inset:`, off-main-actor `maximum` precomputation, and `cursor` centering.
- No user-facing guide changes in `docs/surfaces.md` or `swift/LoopflowDesign/Themes/README.md`: Mobile diff sheet navigation/links are unchanged, and `Themes/README.md` already describes `palette.diffLine` fills across Changes and Chat.

## Deferred findings

- **Desktop & Chat diff truncation tone mismatch (separate outcome, tiny cost):** `WorkChangesView.swift:179` calls `InlineCallout("The patch is truncated.")` without `tone:`, defaulting to `.failure` red ink (violating `DESIGN.md`'s rule against failure ink on diffs), and `ChatTurnDiffCard.swift:82` uses `palette.warning` with `"Patch preview is truncated"`. Align both onto `tone: .stopped` and consistent wording in a separate Desktop/shared UI pass with Desktop screenshot verification.
- **Mobile `TaskFileView` + `CodeScroll` duplicate `LoopflowDesign.CodeSurface` (separate outcome, small cost):** `TaskFileView` (`swift/LoopflowiOS/TaskWorkspaceView.swift:769-841`) still renders whole files through private `CodeScroll`, raw `Text(verbatim:)`, `@Environment(\.theme)`, and `.ground(\.surfaceMuted)` instead of `LoopflowDesign.CodeSurface` (line numbers, syntax highlighting, `selectionFill` centered target line, `.textSelection(.enabled)`). Unifying `TaskFileView` onto `CodeSurface` in a separate `mobile`-flow Task deletes `CodeScroll` and removes another raw `palette` reference.
- **Note (speculative) — pure rename / mode-only empty state:** Pure renames (`similarity index 100%`) and mode-only diffs have `file.rows.isEmpty` and render `StateView("No text changes")` (matching Desktop `WorkChangesView`). Naming the old path (`Renamed from …`) can wait unless pure renames show up regularly in Mobile Changes review.
