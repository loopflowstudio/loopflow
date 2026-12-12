# Loopflow Design

One design system for **Loopflow Desktop** (macOS 26), **Loopflow Mobile** (iOS 18), and the **Loopflow Website** (`website/static/style.css`; web editorial pages share the same voice, materials, and restraint without desktop pane geometry).

Pure visual tokens, bundled fonts, 24 built-in themes, frame geometry, and controls live in `swift/LoopflowDesign/` (zero imports of `Loopflow`, `LoopflowMobile`, `GhosttyKit`, or `Sparkle`). Domain adapters (`TaskRow`, `TaskWorkflowControls`, `StatusMark(status:)`) stay in `swift/Loopflow/Design/`. `DesignDisciplineTests.swift`, `WorkPaletteTests.swift`, `WindowFrameInvariantTests.swift`, `scripts/check_swift_multiplatform_boundaries.py`, and `scripts/check_repo_rules.py` enforce token, contrast, frame, and module-boundary hygiene.

## Example: framing a Desktop window

Views outside `swift/LoopflowDesign/` compose from the framed scaffold rather than hand-rolling title-bar spacers, floating notice strips, or bare panes on `desk`:

```swift
import LoopflowDesign

WindowScaffold(
    sidebarVisible: isSidebarVisible,
    header: WindowHeader(
        content: .runningHead(
            navigation: navigation,
            crumbs: crumbs,
            counts: counts,
            machineLabel: machineLabel,
            chip: healthChip
        ),
        onOpenCrumb: openCrumb
    )
) {
    WorkSidebarView(store: store)
} canvas: {
    Pane(id: .session, isFocused: focusedPane == .session) {
        PaneHeader(leading: .modes(sessionModes), trailing: sessionControls)
        sessionBody
    }
}
.measuredWindowMetrics()
```

**Result:** At both `1440×900` and `900×720`, the sidebar runs full-height while its first control (`Search ⌘K`) aligns on the exact horizontal line as every top-row framed pane (`sidebarFirstControl.minY == topRowStage.minY`). Zero vertical gap separates `WindowHeader` from the canvas, `6 pt` gutters stay pure `desk` with corner-registered seam ticks, and Machine disk or staleness notices appear in the trailing `Chip` (or window-wide stream errors in `.alert`) at the exact same header height without shifting panes.

## Visual principles

A terminal with a memory. The terminal pane is the product; everything around it gets out of the way.

- **The work is the picture.** Show a real terminal, Work, or command — never hand-drawn app mockups.
- **Quiet until it matters.** Healthy Sessions have no status chrome; spend color, weight, and motion only on what needs action.
- **Dense, then legible.** Tool density without truncation; drop a field rather than clipping three.
- **One idea per surface.** Words carry status first, color second; delete redundant labels.
- **Fast is part of the look.** Under 100 ms to respond; nothing animates that did not change.
- **Every state offers its next step.** ("Connect Linear", not "Linear unavailable".)
- **Agents work for the person, not the other way around.** Orient status, filters, and notifications primarily around Run state (`Waiting`, `Working`, `Stopped`, `Idle`) and attended/open state — not a Task Session's terminal program status, and not language that makes a person feel on call for agents.

## Material identity — warm materials, cold geometry

Editorial warmth and developer minimalism share one instrument by owning distinct layers:

1. **Materials are warm.** Cream paper (`#faf8f5`), warm charcoal (`#2b2d30`), fired terracotta (`#391e16`), and warm ink (`#2a2624` / `#f5f1ea`). Warmth lives in the substrate and costs zero decoration.
2. **Geometry is cold.** Radii `2 / 3 / 4 / 6 / 8`, `1 pt` hairlines, strict alignment, one `20 pt` control height per `PaneHeader` row, and zero decorative gradients or frosted glass blurs over reading surfaces.
3. **Typography follows the content kind.**

| Content | Bundled Typeface | Exact Uses |
|---|---|---|
| **Work title** | `Old Standard TT` (`OldStandardTT-Regular`) | Strictly the Work title in `Brief` (`26 pt`, ligatures off, `-3%` tracking, intrinsic multiline height, set in `emphasisInk`). Never `All Work`, `StateView`, empty states, errors, or product prompts such as `"What do you want?"`. |
| **Interface & counts** | `Atkinson Hyperlegible Next` (Regular `400` / SemiBold `600`) | Every Loopflow label, heading, state sentence, button, `StateView` title, and UI count. Numeric counts and aligned columns apply `.monospacedDigit()` (Atkinson defaults to proportional figures; `.monospacedDigit()` equalizes digit advances on both macOS and iOS). |
| **Machine bytes** | `Spline Sans Mono` (Regular `400` / Bold `700`) | Terminal-pasteable bytes only: paths, IDs, SHAs, commands, diffs, code, terminal cells, and verbatim machine errors. |

## Surfaces, borders, radii & lift

In Light themes, `stage` (`#fffdf9`) is lighter than both `desk` (`#efebe3`) and `surfaceMuted` (`#f3eee7`). Surfaces are defined by **role and direction from the stage**, never a fake monotonic shade ladder:

| Role | Token | Direction & Usage |
|---|---|---|
| **Desk** | `palette.desk` | Recedes behind everything: window ground, sidebar ground, `6 pt` gutters, and the Work window running head. |
| **Stage (focused)** | `palette.stage` | Active sheet: focused `Pane` with a `1 pt` border in `palette.paneFocusedBorder` (`stageEdge` normally; `borderActive` when `stage == desk`, as in `Contrast` dark, so focused framing never drops dimmer than unfocused `border`). Also iPhone list ground. |
| **Stage (unfocused)** | `palette.stageUnfocused` | 50% mix of `stage` toward `desk`, still framed with a `1 pt` `palette.border`. Every pane always has a frame; never draw bare text on `desk`. |
| **Well** | `surfaceMuted` (quiet), `surfaceElement` (hover/pressed), `codeWell` (5% ink) | Recessed into the stage: inputs, code blocks, sticky diff file headers, machine output. |
| **Float** | `surface` (dark) / `stage` (light) | Lifted above the stage: `PaletteShell`, `Popover`, `Sheet`, `NoticeView`. |

- **No shadows on panes.** Elevation between `desk`, `stageUnfocused`, and `stage` comes from ground contrast and a `1 pt` hairline.
- **One tight recipe for floats.** Floating layers use `1 pt borderStrong` plus a tight shadow (`y: 2, blur: 8`, `0.12` light / `0.22` dark). Wide ambient shadows are forbidden everywhere.
- **Shape scale (`CornerRadius`):** `row: 2`, `control: 3`, `container: 4` (including notices and callouts), `pane: 6` (interior pane seams and iOS 18 fallback; outer pane corners use macOS 26 / iOS 26 system concentric styling against `containerCornerInsets`), `floating: 8` (`Sheet`, `Popover`, `PaletteShell`). Never `Capsule()` in chrome.
- **Marks (`Mark`):** `hairline: 1`, `spine: 2`, `keycapBase: 2`, `dot: 6` (one status dot size across Desktop and Mobile).
- **Spines have two meanings:**
  - **Leading `2 pt`:** selected row (`selectionEdge`, softened in an unfocused pane) or a status condition (semantic tone).
  - **Bottom `2 pt`:** active mode inside `SegmentedSwitch` / mode bars.
  - **`FilterChip` carries no spine:** filter-on uses fill and border ring so filters never look identical to mode switches.

## Colour, contrast & bundled themes

Loopflow ships **24 built-in themes** across 12 light/dark families inside `swift/LoopflowDesign/Themes/Catalogue/`. Visual snapshot proofs cover `Loopflow Dark`, `Loopflow Light`, and `Terracotta`; automated contrast and button-ramp proofs run across all 24 built-in themes plus adversarial theme imports in `WorkPaletteTests`.

### Semantic hues (four, one job each)

| Tone | Meaning | Restraint |
|---|---|---|
| `warning` | Human decision needed (**Waiting**, checkpoints); also disk-warning severity on a Machine status `Chip` | Never used on healthy or idle rows |
| `failure` | Genuine Run failure / error, destructive verbs, diff deletions (`−`) | Never links; distinct from normal stopped-without-error |
| `success` | Landed / completed state, diff additions (`+`) | Never `"Undo"` notice actions (use neutral text ink) |
| `working` | Executing step indicator inside `Run` | **Never on sidebar or Work index rows.** Working rows carry a hollow `6 pt` neutral dot in `textSecondary` plus the word so amber Waiting stays the sole resting attention hue (with genuine failure as the only other semantic exception). |

### Colour invariants

- **≥ 4.5:1 for all readable text.** `text`, `textSecondary`, and `textTertiary` (including meaningful enabled placeholders) hold at least 4.5:1 WCAG contrast on every audited ground — `desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused`, and selected rows on both `stage` and `stageUnfocused` — across all 24 themes.
- **Monotonic neutral button ramp.** `LoopflowButtonStyle(.neutral)` steps strictly away from rest: `surface` (rest) → `surfaceMuted` (hover) → `surfaceElement` (pressed), verified for monotonic luminance distance across all 24 themes.
- **One accent control per active interaction scope.** `accent` + `accentText` (never hardcoded burgundy and white) marks at most one highest-consequence action in the active scope (a sheet covers its window as the active scope). When a checkpoint has no declared default option, render neutral ordered choices with no speculative accent.
- **Hue is never alone.** Waiting = filled amber dot + word; Stopped/failed = filled failure dot + word; Working = hollow neutral dot + word; Idle = blank mark column. Because several themes have tight warning-to-text or failure-to-link hue angles, shape and wording always accompany color.
- **Links.** Underlined primary text ink in neutral themes (accent ink where clearly separated from failure ink, as in Terracotta) so links never read as errors.
- **`loopflow-titlebar`.** Bundled theme files still declare `loopflow-titlebar` for theme compatibility, while the Work window draws its running head directly on `desk` rather than painting a title-bar band.

## Typography, grid & density

### Mac type ramp

| Step | Size | Face | Uses |
|---|---|---|---|
| `title` | 26 pt | `Old Standard TT` (`.serif(.title)`) | Work title in `Brief` only (`emphasisInk`, intrinsic multiline height, ligatures off, `-3%` tracking) |
| `lede` | 17 pt | `Atkinson 600` | Markdown H1, New Work prompt, `StateView` title |
| `heading` | 15 pt | `Atkinson 600` (`-1%` tracking) | Markdown H2, `Sheet` title |
| `text` | 13 pt | `Atkinson 400` (`600` in prose emphasis only; never on row selection) | Body prose (`1.5` leading, `66ch` measure), rows, body buttons |
| `mono` | 12 pt | `Spline Sans Mono 400` | Code, diffs, paths, SHAs, commands, verbatim machine errors |
| `meta` | 11 pt | `Atkinson 400` (`1.35` leading, `.monospacedDigit()` on counts) | `WindowHeader`, `PaneHeader`, chips, timestamps, header buttons, facts |

- **Monotonic hierarchy:** `Heading > Content > Control/Metadata` on every surface (`15 pt` semibold > `13 pt` body > `11–12 pt` controls and metadata on Mac).
- **Density invariance:** **Compact** (default) and **Comfortable** adjust strip heights, insets, row pitch, and control targets without changing type sizes, so Compact never inverts heading over prose. iOS follows Dynamic Type relative to Apple text styles and has no Compact/Comfortable toggle.
- **Minimum readable size:** ≥ 11 pt Desktop, ≥ 12 pt iPhone, ≥ 12 px Web.
- **Spacing grid:** 4 pt rhythm (`Spacing`: `2, 4, 8, 12, 16, 20, 24, 32`) with named exceptions for marks, gutters, headers, and type (`1, 2, 3, 6, 11, 13, 38`).
- **One left edge per pane:** `PaneHeader` leading content and pane body content align on `Pane.inset`.
- **One control height per header:** Controls inside `PaneHeader` (`32 pt` Compact / `38 pt` Comfortable) share a `20 pt` visual height (`24 pt` minimum hit target) with at most 3 trailing controls (`⋯` counted inside the budget). Body buttons stand `24 pt` Compact / `28 pt` Comfortable.
- **No weight shift on selection:** Row hover and selection keep regular weight so labels never jitter horizontally.

## Frame, signals & controls

Views outside `swift/LoopflowDesign/` compose from this closed set instead of hand-rolling window chrome, dividers, or stock SwiftUI controls:

### Frame (`swift/LoopflowDesign/Frame/`)

- **`WindowScaffold` & `WindowMetrics`:** Full-height sidebar beside the canvas column, zero vertical gap between `WindowHeader` and top-row panes, named `6 pt` gutter token, and corner-registered seam ticks (`HairlineDivider` and `DeskSeamTicks` stay `internal` to `LoopflowDesign`). `WindowMetrics` is a non-optional environment value measuring `topInset` (with a `32 pt` unattached floor so borderless/fullscreen/detached views never collapse), `leadingControlsMaxX` from the window's zoom button, `bottomTrailingCornerRadius`, and `isMergedTitleBar`. Mac roots attach `.measuredWindowMetrics()`; offscreen snapshots inject `.detachedFixture` (`32 / 69 / 16`, merged).
- **`WindowHeader`:** Data-typed canvas running head at exact `metrics.topInset` height. Supports `.runningHead` (collapsed-sidebar toggle clearing `leadingControlsMaxX + Spacing.sm`, Back/Forward, left-dropping crumb trail, Atkinson `.monospacedDigit()` waiting/working counts, Machine label, optional trailing `Chip`) and `.alert`. `.alert` replaces **only the crumb slot** at the same height so navigation, counts, Machine label, and any Machine `Chip` stay visible.
- **`Pane` & `PaneHeader`:** `Pane` owns stage fill (`stage` / `stageUnfocused`), clip, `1 pt` border, focus transition, and `FrameAnchorKey` (`Anchor<CGRect>` in `WindowScaffoldSpace`). `PaneHeader` owns the single header bar per pane (`.label` or `.modes` leading slot, shared `Pane.inset`, max 3 trailing controls including `⋯`).
- **Splits (`SplitAxis`, `SplitSizing`, `SplitDivider`, `RatioSplit`):** Gutter-aligned split seams reading the single `6 pt` gutter token.

### Signals (`swift/LoopflowDesign/Signals/`)

Signals render inside the declared slot of the smallest scope containing their cause — never as floating strips between `WindowHeader` and the canvas:

- **Window stream failure:** `WindowHeader.alert` (one-line truncated message with full text in popover; Retry only when the store can restart the ended stream).
- **Machine health / freshness:** Trailing `Chip` in `WindowHeader` (`Disk low · N`, `Cached · N`, `Unreachable · N`) opening a popover with each Machine's name, verbatim sentence, and `as of` evidence.
- **Pane / empty / failed body:** `StateView` (left-aligned `Atkinson` `lede` title, one sentence, selectable verbatim mono error bytes when present, concrete next-step buttons — no serif, no centered icon over title).
- **Status marks:** `StatusMark` / `StatusDot` (`6 pt`, paired with words).

### Controls (`swift/LoopflowDesign/Controls/`)

- **`Chip` vs `FilterChip`:** `Chip` is a signal (tone, label, optional tap); `FilterChip` is a toggle control (monochrome fill + border ring, no bottom spine, tabular count).
- **Buttons (`LoopflowButtonStyle`):** `.neutral` (default, monotonic `surface → surfaceMuted → surfaceElement`), `.quiet` (subtle toolbar, inline, and footer actions — never raw `.borderless` text), `.accent` (at most one per active scope), `.success`, `.destructive`.
- **Keycaps (`Keycap`, `KeycapButton`):** Shortcut badges (`⌘K`, `⌥Tab`, `1`, `↩`) and clickable keycap actions with `1 pt` border and `2 pt` base — never plain underlined text, and never numeral keycaps on touch surfaces.
- **Switches, menus & inputs (`SegmentedSwitch`, `DropdownMenu`, `InputField`):** Single-ring inline switches with `2 pt` bottom selection line; neutral dropdown triggers (never stock `.menuStyle(.borderlessButton)` accent dropdowns); borderless input wells with `1 pt` border and focus ring (never `.roundedBorder`).
- **Rows & headings (`SidebarRow`, `SectionHeading`):** `24 pt` Compact / `32 pt` Comfortable rows with whisper selection fill and `2 pt` leading spine; quiet section headings.

## Motion, haptics & copy

| Interaction | Motion | Notes |
|---|---|---|
| Hover, press, disclosure | `100 ms` ease-out | Exits at `0.75×` (`75 ms`). |
| Stage focus lift, mode cross-fade | `160 ms` ease-in-out | Exits at `120 ms`. Never animates frame or terminal geometry. |
| Keyboard-initiated navigation | Instant (`0 ms`) | `⌘K`, `⌃Tab`, pane/mode focus, Next Waiting respond immediately. |
| Popover / Palette entrance | `120 ms` ease-out (`0.98 → 1.0` scale) | Sheets never bounce. |
| Split seams & pane frames | Never animate geometry | Instant snap; color/opacity animate only. |
| Loading indicator | Silent for `180 ms` | Avoids flash on fast local reads. |

- **Haptics:** On Mac, play `MacHaptics.seamSnap` (`.alignment`) only when a dragged split seam hits a snap point — never on routine pane focus changes. `Reduce Motion` zeroes all animations and Mac haptics.
- **Copy:** Sentence case everywhere; buttons name explicit result verbs (`Land`, `Open in Files`, `Abandon Work`), never `"OK"` or nouns (`"Page"`). State sentences originate in Rust on the wire and travel verbatim to clients. Ellipsis (`…`) has no leading space (`Waking Machine…`).
- **Error anatomy:** Loopflow's sentence explaining what failed, verbatim selectable mono machine error bytes when available, and a concrete next-step action.

## Visual Intent

For a Swift UI change, use `.lf/flows/desktop.yaml` or `.lf/flows/mobile.yaml` (never plain `code`) and record four choices in the plan before implementation:

- **Chrome budget.** Give the canvas column one measured `WindowHeader` (`metrics.topInset`, zero gap to top-row panes) and allow at most one `PaneHeader` per pane (`32 pt` Compact / `38 pt` Comfortable; ≤ 38 pt, max 3 trailing controls). Keep the resting 2-row composer in `72–76 pt` and unmount it under TUI. Name the chrome the change folds or removes.
- **Hierarchy.** Say what dominates in a one-second squint, verify monotonic `Heading > Content > Control/Metadata` and top-edge alignment (`sidebarFirstControl.minY == topRowStage.minY`), and say what collapses or recedes by default.
- **Surfaces and themes.** Name the reused `LoopflowDesign` primitives. Keep panes on a single stage level, reserve green for ready-to-merge and completed states, and keep healthy, idle, and Working index rows neutral across all 24 bundled themes.
- **Visual verification.** Render real screenshots (`uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` for Desktop and shared views, plus Simulator captures for iPhone screens) and inspect every affected PNG directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing. Never publish a Swift UI PR without inspecting rendered screenshots.

## What we avoid

- Hardcoded OS title-bar heights (`28`), traffic-light offsets (`76`), or corner radii (`12`) instead of measured `WindowMetrics`.
- Floating status or freshness strips inserted between `WindowHeader` and the top row of panes.
- Unframed panes or bare text placed directly on `desk`.
- Small tracked uppercase labels/kickers (only acronyms use caps).
- Monospace for prose, titles, links, captions, UI counts, or buttons.
- Serif on `All Work`, `StateView`, empty states, errors, or product prompts.
- Colored leading-edge stripes on rows without status, or tinted Working dots in the Work index.
- Hand-built HTML/SVG drawings of the product or "coming soon" over a drawing.
- Duplicate components doing the same job across platforms.
- Perpetual animations/pulsing dots (only the running Graph node animates, and stops under Reduce Motion).
- Em-dash cadence (max one per chrome surface); Unicode glyphs (`⚠`, `✓`, `✗`, `↗`) where SF Symbols or words belong.
- Purple/blue gradients, neon glow, decorative blur/glass, cards inside cards, border + wide shadow on one surface, `Capsule()` chrome, or identical icon-card grids.
