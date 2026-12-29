# Unify Mobile TaskFileView onto CodeSurface

Indivisible single-PR change replacing Mobile's private `CodeScroll` and raw `Text` renderer in `swift/LoopflowiOS/TaskWorkspaceView.swift` with the shared `LoopflowDesign.CodeSurface`, and aligning `CodeSurface` with its sibling `DiffSurface` (`inset: CGFloat = 0`, shared internal horizontal-width scroll helper, per-row `Spacing.xxs` vertical rhythm, explicit `palette.text` ink, and trailing-newline line counting).

## Outcome & demo

Mobile `TaskFileView` renders source files with `LoopflowDesign.CodeSurface(source:path:line:inset: Spacing.md)`: monospaced line-number gutter aligned with the sheet header, lazy per-line syntax highlighting mapped to `LoopflowPalette`, full-width edge-to-edge `selectionFill` centered on the cited line, top-left alignment for short files, horizontal scrolling to the widest laid-out line, per-line text selection, accurate line counts without a phantom line after a trailing newline, cancellation-safe retry, and `StateView("This file is empty")` for empty text files. Desktop `WorkSourceView` and `DesignCatalogView` keep default `inset: 0` so already-padded panes no longer double-indent `CodeSurface` relative to `DiffSurface`.

**Concrete headless acceptance check:**
```bash
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/MachineThemeTests/testTaskFileViewRendersCodeSurfaceAcrossThemes
```
This boots a disposable iPhone Simulator, renders `TaskFileView` inside `MobileSheetContainerView` across `Loopflow Light`, `Loopflow Dark`, `Terracotta`, and `Terracotta Light` (long Swift file opened at a cited line with a line wider than the viewport, short file, and empty file), verifies `selectionFill` pixels over `stage` and horizontal scroll width, and exports PNGs to `.lf/scratch/screenshots/` for direct visual inspection.

**Interactive Simulator walkthrough:**
1. Open a Task → **Files** and tap a `.swift` or `.rs` file (or open **Changes**, tap a changed file, and tap **Whole file** in the sheet header; or tap a chat `path:line` reference whose line is outside the diff).
2. Confirm numbered lines (with no phantom blank line at EOF after a trailing `\n`), syntax coloring, gutter alignment matching `TaskDiffView`, full-width `selectionFill` centered on the cited line, top-left alignment on short files, horizontal scroll on long lines, `"This file is empty"` on a 0-byte file, and Copy on long-pressing a line.

## Noun inventory

| Noun | Disposition | Details |
|---|---|---|
| `CodeScroll` (`swift/LoopflowiOS/TaskWorkspaceView.swift`) | `deleted` | Mobile-only two-axis top-left scroll and `scrollTo` wrapper replaced by `CodeSurface` (which shares `LoopflowDesign`'s internal line-scroll helper with `DiffSurface`). |
| `TaskFileView.source(_:)` | `deleted` | Raw `Text(verbatim:)` + `.ground(\.surfaceMuted)` highlight renderer replaced by `CodeSurface(source:path:line:inset:)`. |
| `TaskFileView.around(_:in:)` | `deleted` | 3-part string splitter only used to highlight one line with `.surfaceMuted`. |
| `TaskFileView.@Environment(\.theme)` | `deleted` | Only read `theme.palette.text` for `source(_:)`; lowers `LoopflowiOS/paletteReference` ratchet from `41` to `40`. |
| `CodeLineScroll` (internal, `swift/LoopflowDesign/Data/`) | `added` | Internal `LoopflowDesign` scroll-and-measure container owning the `GeometryReader`, `LineWidth` `PreferenceKey`, `ScrollViewReader`, two-axis `ScrollView`, `.defaultScrollAnchor(.topLeading, for: .alignment)`, and centered `scrollTo` once for both `CodeSurface` and `DiffSurface`. Not part of the public API. |
| `CodeSurface` (`swift/LoopflowDesign/Data/CodeSurface.swift`) | `survives` | Shared read-only source snapshot surface across Desktop and Mobile. Gains `inset: CGFloat = 0` (matching `DiffSurface`), explicit `.foregroundStyle(palette.text)`, per-row `.padding(.vertical, Spacing.xxs)`, full-width row stretching via `CodeLineScroll`, and single-trailing-newline stripping so POSIX files don't show a phantom line. |
| `DiffSurface` (`swift/LoopflowDesign/Data/DiffSurface.swift`) | `survives` | Shared selectable diff hunk surface across Desktop and Mobile; adopts `CodeLineScroll` so its horizontal width measurement and two-axis scroll contract stay in lockstep with `CodeSurface` (no public API or behavior change). |
| `CodeMetrics` / `CodeSyntaxHighlighter` (`swift/LoopflowDesign/Data/`) | `survives` | $O(1)$ monospaced gutter sizing and lazy regex syntax coloring shared by `CodeSurface` and `DiffSurface`. |
| `TaskFileView` (`swift/LoopflowiOS/TaskWorkspaceView.swift`) | `survives` | Single Mobile `TaskFileSnapshot` loader and router for both `.file(path:line:)` and `.reviewPage(path:fragment:)`. Aligns state precedence (`file.state != .text` first, nil → `"No readable text"`, empty → `"This file is empty"`) and `.task(id: attempt)` retry cancellation with Desktop `WorkSourceView`. |
| `TaskFileSnapshot` / `TaskFileState` (`swift/Loopflow/Models/TaskWorkspace.swift`) | `survives` | Canonical wire DTO and state titles (`binary`, `missing`, `truncated`, `unsupported_encoding`). |
| `MobileReviewPage` | `survives` | Compiled HTML review page presentation when `TaskFileView.review != nil` and content is non-empty. |
| `StateView` | `survives` | Shared empty/error/non-text body surface (`"Couldn’t load"`, `"This file is empty"`, `"No readable text"`, `file.state.title`). |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical read:** `workspace.file.read` via `RemoteMobileClient.file(task:path:maxBytes:)` → `TaskFileSnapshot` (unchanged wire contract).
- **Affected consumers:**
  - **Mobile** (`swift/LoopflowiOS/TaskWorkspaceView.swift`): `TaskFileView` opened from `MobileSheetStack.Page.file(path:line:)` (Files tree, Changes sheet `"Whole file"`, chat `SessionFileReferenceView` / `TaskDiffView` line fallback, and `loopflow://` deep links) and `.reviewPage(path:fragment:)`. Passes `inset: Spacing.md` to `CodeSurface`, matching `TaskDiffView`'s `DiffSurface(..., inset: Spacing.md)`.
  - **Desktop** (`swift/LoopflowMac/Work/WorkFilesView.swift` via `WorkSourceView`, also used by `WorkChangesView`) and **Design Catalog** (`swift/LoopflowTests/DesignCatalog/DesignCatalogView.swift`): keep default `CodeSurface(source:path:line:)` (`inset: 0`), dropping accidental double-padding inside already-padded panes and gaining explicit `palette.text` ink, full-width `selectionFill`, accurate EOF line counts, and reliable horizontal scroll width when line 1 is short.
  - **Docs** (`DESIGN.md` — updated): documents `CodeSurface` alongside `DiffSurface`, including `inset: CGFloat = 0` (`0` inside padded Desktop panes, `Spacing.md` on read-only Mobile sheets), `palette.text` ink, single-trailing-newline stripping, full-width `selectionFill`, and per-line text selection.
- **Absent / error states in `TaskFileView` (aligned with Desktop `WorkSourceView`):**
  - `.loading` → `ProgressView()`
  - `.failed(message)` → `StateView("Couldn’t load", sentence: message)` with accent `"Try again"` button (`attempt += 1`, resetting `file = .loading` and cancelling automatically on sheet dismissal via `.task(id: attempt)`)
  - `.value(file)` where `file.state != .text` → `StateView(file.state.title)` (`"Binary file"`, `"File no longer exists"`, `"File exceeds 1 MB · preview unavailable"`, `"Unsupported text encoding"`)
  - `.value(file)` where `file.content == nil` → `StateView("No readable text")`
  - `.value(file)` where `file.content == ""` → `StateView("This file is empty")` (matches Desktop `WorkSourceView`, and avoids mounting an empty `WKWebView` for a 0-byte review page)
  - `.value(file)` where `file.content` is non-empty and `review != nil` → `MobileReviewPage` (unchanged)
  - `.value(file)` where `file.content` is non-empty text and `review == nil` → `CodeSurface(source: content, path: path, line: line, inset: Spacing.md)`

## Boundaries & security

- **Scale & latency:** Server caps `workspace.file.read` at 1 MiB (larger files return `state: .truncated`, `content: nil`). `CodeSurface` strips at most one trailing newline and splits lines once in `init`, renders lazily per visible row in `LazyVStack`, disables regex syntax highlighting above `1_048_576` UTF-8 bytes, and skips per-line regex above `2_000` UTF-8 bytes. Horizontal scroll width tracks the widest laid-out row via `CodeLineScroll`'s `LineWidth` preference (same limit as `DiffSurface`: very wide offscreen lines expand scroll width as they scroll into view).
- **Recovery:** `.task(id: attempt)` cancels both initial loads and retries when the sheet dismisses; `load()` sets `file = .loading` before fetching and skips state writes when `Task.isCancelled`.
- **Security and privacy:** No `lf security-review` needed. Pure read-only SwiftUI rendering change; touches no auth, secrets, wire DTOs, Tailscale/mobile server transport, outbound data, or untrusted parser boundaries.

## What goes

**Deleted / updated in this change:**
- `swift/LoopflowiOS/TaskWorkspaceView.swift`: delete `private struct CodeScroll`, its doc comment, `TaskFileView.source(_:)`, `TaskFileView.around(_:in:)`, and `@Environment(\.theme) private var theme` on `TaskFileView`.
- `swift/LoopflowDesign/Data/DiffSurface.swift`: remove private `LineWidth` / scroll scaffold in favor of the shared internal `CodeLineScroll` used by both `CodeSurface` and `DiffSurface`.
- `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`: lower `LoopflowiOS.paletteReference` from `41` to `40`.

**Exclusions (out of scope):**
- The other two `@Environment(\.theme)` reads in `TaskWorkspaceView.swift` (`TaskWorkspaceView`, `TaskChangesView`) and `.ground(\.surfaceMuted)` uses in other Mobile views.
- Whole-file copy toolbar button (CodeSurface's per-line `.textSelection(.enabled)` matches Desktop; a `"Copy file"` action would be a separate Task).
- `TaskFileSnapshot.recoveries` callouts and historical `revision:` reads on Mobile (neither exists on `MobileSheetStack.Page.file` or `RemoteMobileClient.file`).
- Changing `TaskDiffView`'s retry from `Task { await load() }` to `.task(id: attempt)` (separate minor cleanup).

## Visual Intent

- **Chrome budget:** Keep the existing `MobileSheetContainerView` header (Back when pushed, filename title, Close) unchanged — zero new header buttons, toolbars, or chrome. Fold away Mobile's bespoke `CodeScroll` wrapper and raw `.surfaceMuted` highlight box.
- **Hierarchy:** Source code dominates immediately at `Typography.mono` (`Spline Sans Mono`) in `palette.text`; line numbers recede in `palette.textSecondary` aligned on `.firstTextBaseline` with $O(1)$ `CodeMetrics` gutter width; syntax tokens use `palette.textSecondary` (comments), `palette.emphasisInk` (strings/numbers), and `palette.linkInk` (keywords/tags). Each row takes `Spacing.xxs` vertical padding (matching `DiffSurface`) so a full-width `palette.selectionFill` band on the cited line breathes cleanly with nothing else emphasized. Empty and non-text states fall back to left-aligned `StateView` (`Atkinson` `lede`, zero serif).
- **Surfaces and themes:** Reuse `LoopflowDesign.CodeSurface` and `StateView` on `TaskFileView`'s `.ground(\.stage)` with zero cards, borders, or leading stripes. Mobile sheets pass `inset: Spacing.md` (aligning the gutter with the sheet header and `TaskDiffView`, with `Spacing.md` vertical inset on the stack so line 1 clears the header divider while `selectionFill` bleeds edge-to-edge). Desktop panes keep `inset: 0` so `CodeSurface` aligns flush with `DiffSurface`, `WorkFilesView`, and `DesignCatalogView` headers.
- **Visual verification:** Capture and directly inspect rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (plus `Terracotta Light`):
  - iPhone Simulator captures via `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/MachineThemeTests/testTaskFileViewRendersCodeSurfaceAcrossThemes` covering a long file opened at a cited line (with a wide line), a short file, and an empty file.
  - Desktop Design Catalog captures via `uv run python scripts/loopflow-dev.py screenshots --catalog` to verify `CodeSurface` flush alignment and `DiffSurface` parity on Desktop panes.

## Passes

### Pass 1 (complete end-to-end change)
1. **Unify `CodeSurface` and `DiffSurface` scroll/inset contract** (`swift/LoopflowDesign/Data/CodeMetrics.swift` or sibling internal file, `CodeSurface.swift`, `DiffSurface.swift`, `DESIGN.md`):
   - Extract internal `CodeLineScroll` owning `GeometryReader`, `LineWidth` `PreferenceKey`, `ScrollViewReader`, `ScrollView([.vertical, .horizontal])`, `LazyVStack`, `.defaultScrollAnchor(.topLeading, for: .alignment)`, centered `scrollTo(target, anchor: UnitPoint(x: 0, y: 0.5))`, and row width measurement + full-width stretching. Keep every padding/spacing measure named (`Spacing.*` or `inset`, zero numeric literals to satisfy `DesignDisciplineTests.everyMeasureIsNamed`).
   - Update `CodeSurface` to accept `inset: CGFloat = 0` (`public init(source: String, path: String, line: Int?, inset: CGFloat = 0)`), drop at most one trailing newline before splitting lines (`source.last?.isNewline == true ? source.dropLast() : source[...]`), set `.foregroundStyle(palette.text)` on `syntax.text(...)`, apply `.padding(.vertical, Spacing.xxs)` per row, `.padding(.horizontal, inset)` inside each row's fill, and `.padding(.vertical, inset)` on the stack.
   - Re-express `DiffSurface`'s scroll scaffold through `CodeLineScroll` with identical public API and behavior.
   - `DESIGN.md` already updated in `write-docs` to document `CodeSurface` alongside `DiffSurface`.
2. **Unify `TaskFileView` and delete `CodeScroll`** (`swift/LoopflowiOS/TaskWorkspaceView.swift`):
   - Remove `private struct CodeScroll`, `TaskFileView.source(_:)`, `TaskFileView.around(_:in:)`, and `TaskFileView`'s `@Environment(\.theme) private var theme`.
   - Align state dispatch with `WorkSourceView`: check `file.state != .text` first, then nil (`"No readable text"`), empty (`"This file is empty"`), `review != nil` (`MobileReviewPage`), and non-empty text (`CodeSurface(source: content, path: path, line: line, inset: Spacing.md)`).
   - Drive loading and `"Try again"` through `@State private var attempt = 0` + `.task(id: attempt) { await load() }` with `file = .loading` and `guard !Task.isCancelled` checks in `load()`.
3. **Update ratchet baseline & add tests**:
   - Lower `LoopflowiOS.paletteReference` from `41` to `40` in `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`.
   - Add a focused shared test in `swift/LoopflowTests/WorkCompanionTests.swift` verifying `CodeSurface` drops one trailing newline (no phantom line number on `"a\nb\n"`, preserves `"\n"` and `"a\n\n"`), applies `palette.text` + `selectionFill`, and measures horizontal scroll width past a short line 1 (mirroring the existing `DiffSurface` test).
   - Add `HeldServer.showFile(_:content:)` in `swift/LoopflowiOSTests/TaskFeedTests.swift` and `testTaskFileViewRendersCodeSurfaceAcrossThemes()` in `swift/LoopflowiOSTests/MachineThemeTests.swift` (mirroring `testTaskDiffViewRendersDiffSurfaceAcrossThemes`) covering long file + cited line + horizontal overflow, short file, and empty file across `Loopflow Light`, `Loopflow Dark`, `Terracotta`, and `Terracotta Light`.
4. **Verify**:
   - `rg -n "CodeScroll" swift` returns empty.
   - `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests|MobileSheetStackTests|MobileRemoteTaskWorkspaceTests|WorkCompanionTests'` passes.
   - `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/MachineThemeTests/testTaskFileViewRendersCodeSurfaceAcrossThemes -only-testing:LoopflowiOSTests/SessionChatTests/testTranscriptFileLinksOpenADiffOrTheWholeFile -only-testing:LoopflowiOSTests/SessionChatTests/testWorkFileAddressRoutesToTheRequestedLine` passes.
   - `uv run python scripts/loopflow-dev.py screenshots --catalog` passes and inspect both Simulator and catalog PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Deferred findings

- **`TaskDiffView` retry lifecycle** (*separate outcome*, trivial cost): `TaskDiffView` still triggers `"Try again"` via an unstructured `Task { await load() }` without resetting `diff = .loading`. Left untouched here to keep this diff focused on `TaskFileView` and `CodeSurface`; convert to `.task(id: attempt)` when next touching `TaskDiffView`.
- **Mobile `TaskFileSnapshot.recoveries` and historical `revision:` reads** (*separate outcome*, small cost): Desktop `WorkSourceView` renders `snapshot.recoveries.filter(\.changed)` callouts and accepts an optional `revision: String?` (for opening deleted/old-side files from a diff). Mobile `MobileSheetStack.Page.file` and `RemoteMobileClient.file` only read the current checkout and omit `recoveries`. Intentional scope boundary; add only if Mobile diffs gain old-side file jumps or checkout-recovery UX.
- **Whole-file `"Copy file"` sheet action** (*separate outcome*, small cost): `CodeSurface` provides per-line `.textSelection(.enabled)` matching Desktop; add a toolbar copy action only if phone users need full-file copy.
- **Notes (non-blocking trade-offs):**
  - `LazyVStack` + `LineWidth` measures laid-out rows only, so an offscreen wide line expands horizontal scroll width when scrolled into view (same trade-off as `DiffSurface`).
  - `TaskFileView` stays the single snapshot loader for both `.file` and `.reviewPage` (~35 lines total once `CodeScroll`/`source(_:)`/`around(_:in:)` are deleted); splitting it would duplicate the loader for no behavior gain.
  - `CodeSurface.init` splits lines synchronously once on snapshot load (not during scroll); keep it simple unless profiling shows frame drops near the 1 MiB cap.
