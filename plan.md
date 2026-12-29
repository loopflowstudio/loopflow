# Every painted ground publishes itself

Task `9aaf72`. Indivisible single-PR change: the tightened rule, the optional-token `.ground` API, the 14 site rewrites, and the lowered `DesignRatchetTests` baseline land together because tests fail until every site is fixed and the baseline matches.

## Outcome & demo

Every single-line `.background(...)` call across `LoopflowDesign`, `Loopflow`, `LoopflowMac`, `LoopflowMobile`, `LoopflowiOS`, and `LoopflowTests/DesignCatalog` that paints any of the eight ground tokens (`desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused`, `codeWell`) — including ternaries, `theme.palette.*`, and `Shape.fill(palette.*)` — is rejected by `DesignDisciplineTests.surfacesPublishTheirGround` and instead paints through `.ground(_:)` / `.ground(_:in:)` or `.codeWell(in:)` so `@Environment(\.ground)` always matches the painted surface without breaking SwiftUI view identity on conditional toggles.

Headless acceptance check:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests|WorkPaletteTests' < /dev/null
```

Expected: all three suites pass (0 matches of `groundPaint`, down from 14 at base `fb860e4bac`). The rule checks the `.background(` spelling only; the paints listed under Exclusions still escape it. As a mutation check, temporarily reverting `swift/LoopflowDesign/Data/RowChrome.swift:54` to `.background(raised ? palette.stageUnfocused : .clear)` and re-running fails `surfacesPublishTheirGround` with `LoopflowDesign/Data/RowChrome.swift:54: use .ground or .codeWell() to publish the background`.

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
|---|---|---|
| Narrow `.background(\s*(?:theme\.)?palette.<5 tokens>)` regex in `surfacesPublishTheirGround` | **deleted** | Replaced outright; never kept beside the broader pattern. |
| `DesignDisciplineTests.groundPaint` (`static let`) | **survives** (reshaped) | Single regex matching any ground token inside `.background(` on a line, lifted to a `private static` constant so `detectsGroundPaint` exercises it directly on escaped and allowed spellings. |
| `View.ground(_:)` and `View.ground(_:in:)` | **survives** (reshaped) | Existing parameter type widens from `KeyPath<PaletteDefinition, ThemeRGB>` to optional `KeyPath<PaletteDefinition, ThemeRGB>?`; Swift promotes non-optional key paths automatically, so no new modifier name is introduced. |
| `SurfaceGround<S>` | **survives** (reshaped) | Stores optional `token`; applies `transformEnvironment(\.paintedGround)` (writes only when `token` is non-`nil`) + `.background(ground?.color ?? .clear)` so toggling `nil` ↔ non-`nil` never tears down SwiftUI view identity. |
| `EnvironmentValues.paintedGround` | **survives** (visibility `private` → `fileprivate`) | Keeps `nil` fallback to `palette.definition.stage` intact when `.ground(nil)` wraps a subtree that later overrides `\.palette`. |
| `EnvironmentValues.ground` | **survives** (unchanged) | Remains `public internal(set)` so app targets publish grounds only through `.ground` and `.codeWell`. |
| `design_ratchet_baseline.json` (`paletteReference`) | **survives** (lowered) | Drops `Loopflow` `shapeConstructor` `50 → 49` (`NoticePill` reuses one shape) and `paletteReference` `133 → 127` (`-6`) and `LoopflowiOS`: `73 → 68` (`-5`) as direct `palette.<ground>` paints move to key paths. |
| `WorkPaletteTests` `GroundProbe` | **survives** (reused) | Existing probe reused for `.ground(nil)` passthrough, identity preservation across focus/token toggles, and `RowChrome(raised:)` coverage. |
| `LoopflowPalette` ground `Color` accessors (`palette.stage`, etc.) | **survives** (unchanged) | Still required by `.listRowBackground`, `NSColor`, and non-background reads outside this Task. |

No migration-only nouns.

## Source of truth & affected surfaces

- **Canonical ground token set:** the seven opaque text-checked grounds in `PaletteDefinition.readabilityErrors` (`desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused`, documented at `DESIGN.md:103`) plus `codeWell`.
- **Canonical publishing API:** `swift/LoopflowDesign/Tokens/Ground.swift`.
  - When `token` is non-`nil`: paints `palette.definition[keyPath: token].color` (unshaped or `in: shape`) and publishes that `ThemeRGB` as `\.paintedGround` (exposed via `\.ground`).
  - When `token` is `nil`: paints `.clear` and forwards the existing `\.paintedGround` unchanged (still `nil` if no ancestor painted a ground, preserving `palette.definition.stage` fallback even across nested `\.palette` overrides).
  - Structural identity: `if let shape` is invariant per call site (`.ground(_:)` vs `.ground(_:in:)`); `token` does **not** use an `if let` branch, preventing SwiftUI `_ConditionalContent` teardown when `stageFocused` (`ChatComposerView.swift:73`) or `offset == index` (`ChatReadingControls.swift:160`) toggles. (Verified with `swiftc -typecheck` that `@Entry fileprivate var paintedGround` and optional key-path ternaries compile cleanly.)
- **Canonical lint rule:** `DesignDisciplineTests.groundPaint` in `swift/LoopflowTests/DesignDisciplineTests.swift`:
  ```swift
  static let groundPaint = #"\.background\s*\(.*\bpalette\.(?:desk|background|surface|surfaceMuted|surfaceElement|stage|stageUnfocused|codeWell)\b"#
  ```
  Line-wide `.*` (rather than `[^)\n]*`) is required so forms with earlier `)` calls — e.g. `RoundedRectangle(...).fill(palette.surfaceElement)` or `flag ? helper(x) : palette.stage` — are caught.
- **Affected production sites (all 14 matches across `inputTargets`, verified at `fb860e4bac`; 0 multiline `.background(...)` misses):**

  | # | File | Current | Replacement |
  |---|---|---|---|
  | 1 | `Loopflow/Views/Chat/ChatComposerView.swift:73` | `.background(stageFocused ? palette.stage : Color.clear)` | `.ground(stageFocused ? \.stage : nil)` |
  | 2 | `LoopflowDesign/Data/RepositoryCard.swift:45` | `.background(hovered ? palette.surfaceMuted : palette.stage, in: shape)` | `.ground(hovered ? \.surfaceMuted : \.stage, in: shape)` |
  | 3 | `LoopflowDesign/Data/RowChrome.swift:54` | `.background(raised ? palette.stageUnfocused : .clear)` | `.ground(raised ? \.stageUnfocused : nil)` |
  | 4 | `Loopflow/Views/Chat/ChatComposerInputMac.swift:171` | `.background(index == selectedCandidate ? palette.surfaceMuted : palette.surface, in: ...)` | `.ground(index == selectedCandidate ? \.surfaceMuted : \.surface, in: ...)` |
  | 5 | `LoopflowDesign/Signals/Chip.swift:33` | `.background(quiet ? palette.surface : tone.fill(in: palette), in: shape)` | `.background(tone.fill(in: palette), in: shape)` + `.ground(quiet ? \.surface : nil, in: shape)` (`quiet` is `tone == .neutral`, whose fill is `.clear`) |
  | 6 | `Loopflow/Views/Chat/ChatReadingControls.swift:160` | `.background(offset == index ? palette.surfaceMuted : .clear, in: ...)` | `.ground(offset == index ? \.surfaceMuted : nil, in: ...)` |
  | 7 | `LoopflowDesign/Controls/MonogramTile.swift:14` | `.background(palette.surfaceElement, in: ...)` | `.ground(\.surfaceElement, in: ...)` |
  | 8 | `Loopflow/Services/Notice.swift:190` | `.background(RoundedRectangle(...).fill(palette.surfaceElement))` | `.ground(\.surfaceElement, in: RoundedRectangle(...))` |
  | 9 | `Loopflow/Views/Chat/SessionChatView.swift:636` | `.background(palette.surfaceMuted)` | `.ground(\.surfaceMuted)` |
  | 10 | `LoopflowiOS/MobileDeckView.swift:287` | `.background(theme.palette.surfaceMuted)` | `.ground(\.surfaceMuted)` |
  | 11 | `LoopflowiOS/MobileReadyView.swift:80` | `.background(palette.surfaceMuted)` | `.ground(\.surfaceMuted)` |
  | 12 | `LoopflowiOS/SessionChatContainerView.swift:32` | `.background(palette.surfaceMuted)` | `.ground(\.surfaceMuted)` |
  | 13 | `LoopflowiOS/SessionChatContainerView.swift:93` | `.background(palette.surfaceMuted)` | `.ground(\.surfaceMuted)` |
  | 14 | `LoopflowiOS/TaskWorkspaceView.swift:820` | `.background(theme.palette.surfaceMuted)` | `.ground(\.surfaceMuted)` |

- **Affected tests & docs:**
  - `swift/LoopflowTests/DesignDisciplineTests.swift`: lift `groundPaint` and add a parameterized test pinning escaped forms (`flag ? palette.stage : Color.clear`, `flag ? .clear : palette.stageUnfocused`, `RoundedRectangle(cornerRadius: 2).fill(palette.surfaceElement)`, `theme.palette.surfaceMuted`) and allowed forms (`palette.selectionFill`, `palette.stageEdge`, `ground.color`, `.foregroundStyle(palette.stage)`).
  - `swift/LoopflowTests/WorkPaletteTests.swift`: using `GroundProbe`, test `.ground(nil)` preserves an outer `.ground(\.background)`, `.ground(nil)` preserves `nil` fallback across an inner `.environment(\.palette, ...)` switch, and `RowChrome(raised:)` publishes `stageUnfocused` when raised and inherited ground when unraised.
  - `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`: lower `Loopflow/paletteReference` (`133 → 127`) and `LoopflowiOS/paletteReference` (`73 → 68`).
  - `DESIGN.md:69` (updated in `write-docs`): lists all seven grounds plus `codeWell`, documents `.ground(_:)` optional-token conditional usage, and states that `surfacesPublishTheirGround` rejects single-line `.background(` calls referencing them while not seeing `.listRowBackground`, `.background { }` closures, multi-line arguments, or helpers that return a color.

## Boundaries & security

- **Identity & focus safety:** Avoiding `if let token` branching in `SurfaceGround` guarantees `ChatComposerView.stageSection` and `ChatReadingControls` keep their SwiftUI view identity when `stageFocused` or selection toggles.
- **Paint equivalence:** All 14 rewrites paint the exact same `Color` and `Shape`; `Chip.swift:33` paints `tone.fill(in: palette)` over the published `surface`, relying on `WorkTone.fill(in:)` returning `.clear` for `.neutral` (`WorkTone.swift:23`, the only tone for which `quiet` is true). None of the 14 sites wraps an `InputField`, `MobileListSearch`, or `.codeWell()`, so no selection tint changes visually.
- **Rule false-positive boundary:** Line-wide `.*` flags a second modifier on the same line as `.background(` if that later modifier mentions a ground token; zero occurrences exist today, and a line break resolves any future case.
- **Security & privacy:** Pure SwiftUI styling and static-lint test change. No auth, secrets, credentials, network/outbound data, or untrusted input handling changes; `lf security-review` is not needed.

## Visual Intent

- **Chrome budget.** None added, folded, or removed. `WindowHeader`, `PaneHeader`, and resting `Composer` geometry stay untouched.
- **Hierarchy.** Unchanged; no pixel should move. Monotonic `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` stay intact.
- **Surfaces and themes.** Reuses `.ground(_:)` / `.ground(_:in:)` from `swift/LoopflowDesign/Tokens/Ground.swift` with no new tokens or primitives; keeps panes on a single stage level and healthy/idle/Working rows neutral across all 24 themes.
- **Visual verification.** Render `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` and inspect affected PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (`RepositoryCard`, raised/unraised `RowChrome`, `Chip`, `MonogramTile`, `ChatComposerView`). Expect pixel-identical output against `origin/main`; any visual diff is a regression in the rewrite. The 5 `LoopflowiOS` sites are leaf banners and a highlighted source line with no nested ground readers; CI `ios` builds and tests them.

## What goes

- **Deleted / lowered in this PR:**
  - Narrow 5-token, prefix-anchored regex in `DesignDisciplineTests.surfacesPublishTheirGround`.
  - 11 `palette.<token>` references removed from `Loopflow` (6) and `LoopflowiOS` (5), reflected in `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`.
- **Exclusions (not in this change):**
  - `.listRowBackground(palette.<ground>)` (22 `LoopflowiOS` sites, including rows that may host `InputField` / `MobileListSearch` — can change Mobile selection tints and belongs on the `mobile` flow with Simulator screenshots).
  - Ground returned through a helper: `LoopflowiOS/TaskWorkspaceView.swift:886` paints `.background(tint(row.kind))` and `tint(.hunk)` returns `theme.palette.surface` (`:923`). Invisible to a line regex; moves with the `.listRowBackground` sites.
  - Brace-closure / non-`.background(` fills (`MarkdownBlocks.swift:257` negative-inset `.background { RoundedRectangle(...).fill(palette.codeWell).padding(.leading, -Spacing.xs) }` and `SettingRow.swift:61` toggle track `.fill`).
  - Removing ground `Color` accessors from `LoopflowPalette` (blocked until `.listRowBackground` and remaining non-background callers are migrated).
  - Removing `ChatComposerView.swift:73`'s Desktop paint branch (kept paint-identical here).

## Implementation

Passes 1–2 completed in `a535135cd7` with docs in `5947a2220d`. The 14 violations fell to zero, restoring RowChrome alone triggered the rule, and all 28 focused tests passed. The separate Desktop notice host needs its presenting palette. All 86 catalog captures and 256 of 261 Desktop captures matched exactly. Three theme error captures show temporary paths, and both Agents captures sampled the Brief focus animation, which settled at #25272A. See `.lf/scratch/screenshots/manifest.json` and `.lf/scratch/screenshots/catalog/index.html`. iOS compilation and tests remain with CI. Compression landed in `171592ee1f`; the built concept review re-ran the three focused suites at that commit (28 tests pass, `.lf/scratch/ground-review.log`) and found the code matches this plan.

## Deferred findings

For `ship-review`. Concept reviews of the plan and of the built code at `171592ee1f` found nothing that blocks; no `## Review targets` are open.

- **Structural end state (separate outcome, about a day on the `mobile` flow).** The rule checks a spelling, not a paint. Make the eight ground `Color` accessors on `LoopflowPalette` internal to `LoopflowDesign`, add `.listRowGround(_:)`, move the 22 `.listRowBackground` sites, `TaskWorkspaceView.swift:886`/`:923`, and `MarkdownBlocks.swift:257`, give the four `NSColor`/`UIColor` bridge reads a home, then delete `surfacesPublishTheirGround`. Not filed; the review page carries a file button.
- **Challenged constraint, kept: eight tokens and 14 sites.** Smaller alternative: add only `stageUnfocused` plus the line-wide match (5 sites, no `LoopflowiOS` file). Rejected because `RepositoryCard.swift:45` would publish `\.surfaceMuted` through `.ground` while `.background(palette.surfaceMuted)` stayed legal elsewhere.
- **Two-file coupling in `Chip` (note).** A neutral chip's paint is correct only while `WorkTone.neutral.fill(in:)` is `.clear`; changing that fill would tint quiet chips over `surface`. Catalog captures would show it; no test names it.
- **`NoticePill` sets `\.palette` itself** because the Desktop notice panel is a separate `NSHostingView` (`NoticePresentation.swift`). Any future separately hosted view that calls `.ground` needs the same; `noticeGround` pins this one.
- **Notes:** a tinted `Chip` publishes no composite (nothing inside reads the ground); the eight token names live in the rule, `PaletteDefinition.readabilityErrors`, and `DESIGN.md:103`.
