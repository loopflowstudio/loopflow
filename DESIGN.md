# Loopflow Design

One design system for **Loopflow Desktop** (macOS 26), **Loopflow Mobile** (iOS 18), and the **Loopflow Website** (`website/static/style.css`; web editorial pages share the same voice, materials, and restraint without desktop pane geometry).

Pure visual tokens, bundled fonts, 24 built-in themes, frame geometry, and controls live in `swift/LoopflowDesign/` (zero imports of `Loopflow`, `LoopflowMobile`, `GhosttyKit`, or `Sparkle`). Domain adapters (`TaskRow`, the controls in `TaskWorkflowControls.swift`, and `StatusMark(status:)`) stay in `swift/Loopflow/Design/`. `DesignDisciplineTests.swift`, `WorkPaletteTests.swift`, `WindowFrameInvariantTests.swift`, `scripts/check_swift_multiplatform_boundaries.py`, and `scripts/check_repo_rules.py` enforce token, contrast, frame, and module-boundary hygiene.

## Framing a Desktop window

```swift
import LoopflowDesign

WindowScaffold(
    sidebarVisible: !store.preferences.sidebarCollapsed,
    header: WorkTopBarView(store: store)
) {
    WorkSidebarView(store: store)
} canvas: {
    Pane(isFocused: detailFocused) {
        VStack(alignment: .leading, spacing: 0) {
            PaneHeader(label: "Brief", focused: detailFocused) { briefActions }
            briefBody
        }
    }
}
.measuredWindowMetrics()
```

At both tested window sizes (1440×900 and 900×720), the sidebar search field starts level with the top row of panes. A Machine warning appears in the running head and preserves that alignment.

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
| **Editorial title** | `Old Standard TT` (`OldStandardTT-Regular`) | Strictly standalone/full-canvas editorial views (`26 pt`, ligatures off, `-3%` tracking, intrinsic multiline height, set in `emphasisInk`). In a docked right-hand Companion/`Brief` pane beside a Session, keep the Work title quiet (`15–17 pt` semibold `Atkinson` in primary `text` ink so it does not pull visual dominance away from the Session). Never narrow right-hand companion panes, `All Work`, `StateView`, empty states, errors, or product prompts such as `"What do you want?"`. |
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
| **Float** | `surface` (dark) / `stage` (light) | Popovers, sheets, and `NoticeView` sit above the stage. |

- **No shadows on panes.** Elevation between `desk`, `stageUnfocused`, and `stage` comes from ground contrast and a `1 pt` hairline.
- **One tight recipe for floats.** Floating layers use `1 pt borderStrong` plus a tight shadow (`y: 2, blur: 8`, `0.12` light / `0.22` dark). Wide ambient shadows are forbidden everywhere.
- **Shape scale (`CornerRadius`):** `row: 2`, `control: 3`, `container: 4` (including notices and callouts), `pane: 6` (interior pane seams and iOS 18 fallback; outer pane corners use macOS 26 / iOS 26 system concentric styling against `containerCornerInsets`), `floating: 8` for sheets and popovers. Never `Capsule()` in chrome.
- **Marks (`Mark`):** `hairline: 1`, `spine: 2`, `keycapBase: 2`.
- **No leading-edge stripes.** Selection is a rounded `selectionFill` plus crisp ink (as in Finder, Things, Linear, Zed); status is carried by tone ink or a dot. A vertical bar on the left edge of a row, card, callout, checkpoint, quote or turn is forbidden, whatever it is called. `DesignDisciplineTests` rejects them.
- **Bottom `2 pt` line:** the only remaining `spine`, marking the active mode in `SegmentedSwitch` / mode bars. `FilterChip` carries none: filter-on uses fill and border ring.
- **No decorative chips.** Tables, cards and sidebars carry hierarchy with typography, alignment and whitespace. `Chip` is for a signal that a person must read (tone + label), never ornament.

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
| `title` | 26 pt | `Old Standard TT` (`.serif(.title)`) | Standalone/full-canvas editorial views only (`emphasisInk`, intrinsic multiline height, ligatures off, `-3%` tracking); docked right-hand Companion/`Brief` panes beside a Session use `lede`/`heading` (`15–17 pt` `Atkinson 600` in primary `text` ink) |
| `lede` | 17 pt | `Atkinson 600` | Markdown H1, New Work prompt, `StateView` title |
| `heading` | 15 pt | `Atkinson 600` (`-1%` tracking) | Markdown H2, sheet title |
| `text` | 13 pt | `Atkinson 400` (`600` in prose emphasis only; never on row selection) | Body prose (`1.5` leading, `66ch` measure), rows, body buttons |
| `mono` | 12 pt | `Spline Sans Mono 400` | Code, diffs, paths, SHAs, commands, verbatim machine errors |
| `meta` | 11 pt | `Atkinson 400` (`1.35` leading, `.monospacedDigit()` on counts) | `WindowHeader`, `PaneHeader`, chips, timestamps, header buttons, facts |

- **Monotonic hierarchy:** `Heading > Content > Control/Metadata` on every surface (`15 pt` semibold > `13 pt` body > `11–12 pt` controls and metadata on Mac).
- **Density invariance:** **Compact** (default) and **Comfortable** adjust strip heights, insets, row pitch, and control targets without changing type sizes, so Compact never inverts heading over prose. iOS follows Dynamic Type relative to Apple text styles and has no Compact/Comfortable toggle.
- **Minimum readable size:** ≥ 11 pt Desktop, ≥ 12 pt iPhone, ≥ 12 px Web.
- **Spacing grid:** 4 pt rhythm (`Spacing`: `2, 4, 8, 12, 16, 20, 24, 32`) with named exceptions for marks, gutters, headers, and type (`1, 2, 3, 6, 11, 13, 38`).
- **One left edge per pane:** `PaneHeader` leading content and pane body content align on `Spacing.paneInset`.
- **One control height per header:** Controls inside `PaneHeader` (`32 pt` Compact / `38 pt` Comfortable) share a `20 pt` visual height (`24 pt` minimum hit target) with at most 3 trailing controls (`⋯` counted inside the budget). Body buttons stand `24 pt` Compact / `28 pt` Comfortable.
- **No weight shift on selection:** Row hover and selection keep regular weight so labels never jitter horizontally.

## Frame, signals & controls

Views outside `swift/LoopflowDesign/` compose from this closed set instead of hand-rolling window chrome, dividers, or stock SwiftUI controls:

### Frame (`swift/LoopflowDesign/Frame/`)

- `WindowScaffold` places the full-height sidebar beside the canvas, with the header directly above the panes. It owns the outer gutters, which show only `desk`.
- `WindowMetrics` supplies header height, traffic-light clearance, corner radius and merged-title-bar state. Mac roots apply `.measuredWindowMetrics()`. Detached snapshots inject fixed measurements (32 pt header, 69 pt clearance, 16 pt radius).
- `WindowHeader` keeps navigation, counts, Machine label and optional `Chip` visible in both states. The `.runningHead` breadcrumb drops distant ancestors first. A window-wide `.alert` occupies the breadcrumb slot at the same height.
- `Pane` draws the focused or unfocused sheet and publishes its frame anchor. `PaneHeader` takes a label or mode switch and up to three trailing controls. Brief and Session use `PaneOptionsMenu` for their trailing ellipsis.
- `RatioSplit` arranges the Session and Brief side by side. It shares `SplitSizing`, the 6 pt gutter and the draggable `SplitDivider` with the nested Session panes.

### Signals (`swift/LoopflowDesign/Signals/`)

Signals render inside the declared slot of the smallest scope containing their cause — never as floating strips between `WindowHeader` and the canvas:

- **Window stream failure:** `WindowHeader.alert` (one-line truncated message with full text in popover; Retry only when the store can restart the ended stream).
- **Machine health / freshness:** Trailing `Chip` in `WindowHeader` (`Disk low · N`, `Disk unknown · N`, `Cached · N`, `Unreachable · N`) opening a popover with each Machine's name, verbatim sentence, and `as of` evidence.
- **Pane / empty / failed body:** `StateView` (left-aligned `Atkinson` `lede` title, one sentence, selectable verbatim mono error bytes when present, concrete next-step buttons — no serif, no centered icon over title).
- **Status marks:** `StatusMark` renders a phrase and can draw a dot beside it. A standalone dot needs a name alongside it and an accessible status label.

### Controls (`swift/LoopflowDesign/Controls/`)

- **`Chip` vs `FilterChip`:** `Chip` is a signal (tone, label, optional tap); `FilterChip` is a toggle control (monochrome fill + border ring, no bottom spine, tabular count).
- **Buttons (`LoopflowButtonStyle`):** `.neutral` (default, monotonic `surface → surfaceMuted → surfaceElement`), `.quiet` (subtle toolbar, inline, and footer actions — never raw `.borderless` text), `.accent` (at most one per active scope), `.success`, `.destructive`.
- **Keycaps (`Keycap`, `KeycapButton`):** Shortcut badges (`⌘K`, `⌥Tab`, `1`, `↩`) and clickable keycap actions with `1 pt` border and `2 pt` base — never plain underlined text, and never numeral keycaps on touch surfaces.
- **Switches, menus & inputs (`SegmentedSwitch`, `DropdownMenu`, `InputField`):** Single-ring inline switches with `2 pt` bottom selection line; neutral dropdown triggers (never stock `.menuStyle(.borderlessButton)` accent dropdowns); borderless input wells with `1 pt` border and focus ring (never `.roundedBorder`).
- **Rows & headings (`SidebarRow`, `SectionHeading`):** `24 pt` Compact / `32 pt` Comfortable rows with whisper selection fill and no edge bar; quiet section headings.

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

## Core Don'ts (anti-slop law)

Every rule below holds on Desktop and Mobile. `DesignDisciplineTests` enforces the mechanical ones; the rest are checked against rendered screenshots.

### Side-Stripes & Accent Bars
- **Never** place vertical accent bars or leading/trailing stripes (`border-left: 2px+`, `Mark.spine` leading bars, side-tab stripes) on sidebar rows, cards, callouts, checkpoints, or list items. Renaming a left-border stripe a "spine" does not stop it from reading as an AI dashboard template.
- **Instead:** Selection uses clean subtle background fill (`selectionFill`) + crisp ink (Finder, Things 3, Linear, Zed). Hierarchy comes from indentation, alignment, and typography.

### Eyebrow Pills, Sticker Badges & Chip Clutter
- **Never** float rounded eyebrow pill badges above headings (`"New"`, `"Beta"`, `"Recommended"`, `"AI-Powered"`), `Capsule()` shapes in chrome, or colored status pills/chips stamped across table rows, roadmaps, or sidebars.
- **Instead:** Use plain typography, column alignment, and whitespace. Only genuine interactive triggers (e.g., an active filter toggle or degraded-Machine health trigger) earn control framing.

### Borders Around Every Block & Nested Cards
- **Never** nest cards inside cards or draw 1px outline boxes around every section, metric, and inner item.
- **Instead:** One framed stage per pane; group inner content using whitespace, typographic scale, grid alignment, and at most a single structural hairline beneath a header or column title (Tufte pixel-ink ratio).

### Meaningless Status Dots & Decorative Icons
- **Never** sprinkle status dots, pulsing green "live" indicators, glowing halos, emoji bullets, or decorative icon circles next to ordinary text or healthy/idle rows.
- **Instead:** Healthy is silent. Only states requiring human action or reporting real failure carry a single quiet mark paired with words. Never animate pulsing dots (except the single executing step in a Run, stopped under Reduce Motion).

### Typography Slop
- **Never** put tracked ALL-CAPS micro-labels/kickers above headings (only acronyms use caps).
- **Never** color or italicize a single random word inside a headline for fake "editorial" emphasis.
- **Never** use monospace for UI labels, tags, captions, buttons, or counts (mono is strictly for terminal-pasteable machine bytes; UI counts use sans `.monospacedDigit()`).
- **Never** use default generic stacks (`Inter`, stock system styles), sub-11pt Desktop / sub-12px Web fine print, oversized serif headlines on narrow right-hand companion panes or empty/error states, or orphan single-word stub lines.

### Layout & Structural Clichés
- **Never** default to identical 3-or-4-column icon + bold title + 2-line description feature card grids, hero-metric KPI card blocks, centered-everything heroes, cookie-cutter 3-tier pricing boxes, or cards flush against scroll edges with zero inset.
- **Never** float unframed notice strips on bare desk above framed panes.
- **Instead:** Match macrostructure to the job (ledgers, tables, reading columns, honest asymmetric panes).

### Visual Effects & Surface Clichés
- **Never** use frosted glass / glassmorphism (`backdrop-filter: blur`, decorative vibrancy over reading surfaces), purple-to-blue gradients, gradient text (`background-clip: text`), neon glows, dark-mode background gridlines, hard offset shadows, border + wide ambient shadow on one surface, or extreme bubble radii (`Capsule()` / `44px+`).

### Motion With Nothing to Say
- **Never** add scroll-triggered fade/slide/unblur appear animations on content blocks, bouncing buttons, perpetual pulsing, or animated layout geometry.
- **Instead:** Keyboard-initiated actions are instant (`0ms`); pointer micro-interactions live in `100–160ms` ease-out (transform/opacity only); Reduce Motion zeroes all animations.

### Copy, Content & Data Slop
- **Never** invent filler metrics (`10× faster`, `99.9% uptime`, `+128%`), fake testimonials, placeholder initials/avatars, clip-art geometric vector illustrations, or redundant explanatory subheadings under every micro-section.
- **Never** write empty marketing fluff (`supercharge`, `world-class`, `enterprise-grade`, `next-generation`), forced contrast slogans (`"Not X. Y."`), clunky noun-stuffed titles, spelled-out digits in UI chrome (`"three"` instead of `3`), or em-dash cadence (max 1 per screen in chrome).
- **Instead:** Real screenshots, real terminals, real data, concrete verbs.

### The Floor (Never Ships)
- **Never** ship raw values outside `DESIGN.md` / `LoopflowDesign` tokens (hex colors, font sizes, spacing, radii).
- **Never** ship readable text below 4.5:1 contrast, missing keyboard focus rings, broken narrow/mobile viewports, or Swift UI PRs without directly inspecting rendered screenshots across Dark, Light, and Terracotta.

## What we avoid

- Hardcoded OS title-bar heights (`28`), traffic-light offsets (`76`), or corner radii (`12`) instead of measured `WindowMetrics`.
- Floating status or freshness strips inserted between `WindowHeader` and the top row of panes.
- Unframed panes or bare text placed directly on `desk`.
- Small tracked uppercase labels/kickers (only acronyms use caps).
- Monospace for prose, titles, links, captions, UI counts, or buttons.
- Serif on `All Work`, `StateView`, empty states, errors, or product prompts.
- Leading-edge stripes of any kind, decorative chips and pills, or tinted Working dots in the Work index.
- Hand-built HTML/SVG drawings of the product or "coming soon" over a drawing.
- Duplicate components doing the same job across platforms.
- Perpetual animations/pulsing dots (only the running Graph node animates, and stops under Reduce Motion).
- Em-dash cadence (max one per chrome surface); Unicode glyphs (`⚠`, `✓`, `✗`, `↗`) where SF Symbols or words belong.
- Purple/blue gradients, neon glow, decorative blur/glass, cards inside cards, border + wide shadow on one surface, `Capsule()` chrome, or identical icon-card grids.
