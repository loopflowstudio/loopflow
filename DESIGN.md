# Loopflow Design

One design system for **Loopflow Desktop** (macOS 26), **Loopflow Mobile** (iOS 18), and the **Loopflow Website** (`website/static/style.css`; web editorial pages share the same voice, materials, and restraint without desktop pane geometry).

Pure visual tokens, bundled fonts, 24 built-in themes, frame geometry, and controls live in `swift/LoopflowDesign/` (zero imports of `Loopflow`, `LoopflowMobile`, `GhosttyKit`, or `Sparkle`). Domain adapters (`TaskRow` and the controls in `TaskWorkflowControls.swift`) stay in `swift/Loopflow/Design/`. `DesignDisciplineTests.swift`, `DesignRatchetTests.swift`, `ChromaBudgetTests.swift`, `WorkPaletteTests.swift`, `WindowFrameInvariantTests.swift`, `scripts/check_swift_multiplatform_boundaries.py`, and `scripts/check_repo_rules.py` enforce token, contrast, chroma, ratchet, frame, and module-boundary hygiene.

## Framing a Desktop window

```swift
import LoopflowDesign

WindowScaffold(
    sidebarVisible: !window.state.sidebarCollapsed,
    sidebarHeader: WorkSidebarHeader(window: window),
    header: WorkTopBarView(window: window)
) {
    WorkSidebarView(window: window)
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

At both tested window sizes (`1440×900` and `900×720`), the sidebar's `ScopeHeader` starts level with the top row of panes (`sidebarFirstControl.minY == topRowStage.minY`). `CanvasLayout` renders the wide Session + Companion split at `>= 840 pt` canvas width (with an optional full-width `⌘J` Shell dock) and collapses to a single framed pane below `840 pt` without unmounting live terminals. A Machine warning indicator appears in the running head and preserves that alignment.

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

1. **Materials are warm.** In Loopflow Light, an alabaster desk and burgundy accents (`#8b1e2d`) frame charcoal ink (`#171615`) on white paper. Loopflow Dark uses warm ink (`#f5f1ea`) on charcoal (`#2b2d30`). Terracotta uses fired clay (`#391e16`).
2. **Geometry is cold.** Radii `2 / 3 / 4 / 6 / 8`, `1 pt` hairlines, strict alignment, one `20 pt` control height per `PaneHeader` row, and zero decorative gradients or frosted glass blurs over reading surfaces.
3. **Typography follows the content kind.**

| Content | Bundled Typeface | Exact Uses |
|---|---|---|
| **Editorial title** | `Old Standard TT` (`OldStandardTT-Regular`) | Full-width reading pages, About, Licenses and the website use `title`. Repository titles in the Desktop sidebar and Repositories window use `repository`. The active Work title appears once in `WindowHeader` in Atkinson `headerTitle`. The docked `Brief` opens with a `MetaLine`. Keep serif out of `ScopeHeader`, companion panes, **All repositories** / **All Work** tables, empty states, errors and prompts. |
| **Interface & counts** | `Atkinson Hyperlegible Next` (Regular `400` / SemiBold `600`) | Every Loopflow label, heading, state sentence, button, `StateView` title, and UI count. Numeric counts and aligned columns apply `.monospacedDigit()` (Atkinson defaults to proportional figures; `.monospacedDigit()` equalizes digit advances on both macOS and iOS). |
| **Machine bytes** | `Spline Sans Mono` (Regular `400` / Bold `700`) | Terminal-pasteable bytes only: paths, IDs, SHAs, commands, diffs, code, terminal cells, and verbatim machine errors. |

## Surfaces, borders, radii & lift

Choose surfaces by **role and direction from the stage**. In light themes, `stage` is lighter than both `desk` and `surfaceMuted`. Loopflow Light uses white (`#ffffff`) for both `stage` and `background` so panes, terminals and sheets match. The desk is `#f6f6f4` and `surfaceMuted` is `#f3f3f1`.

| Role | Token | Direction & Usage |
|---|---|---|
| **Desk** | `.desk` | Recedes behind everything: window ground, sidebar ground, `6 pt` gutters, and the Work window running head. |
| **Stage (focused)** | `.stage` | Active sheet: focused `Pane` with a `1 pt` border in `palette.paneFocusedBorder` (`stageEdge` normally; `borderActive` when `stage == desk`, as in `Contrast` dark, so focused framing never drops dimmer than unfocused `border`). Also iPhone list ground. |
| **Stage (unfocused)** | `.stageUnfocused` | 50% mix of `stage` toward `desk`, still framed with a `1 pt` `palette.border`. Every pane always has a frame; never draw bare text on `desk`. |
| **Well** | `.surfaceMuted` (quiet), `.surfaceElement` (hover/pressed), `.codeWell()` (5% ink) | Recessed into the stage: inputs, code blocks, sticky diff file headers, machine output. |
| **Float** | `.surface` (dark) / `.stage` (light); `.background` for sheets | Popovers, sheets, and `NoticeView` sit above the stage. |

- **Publish the ground when painting a surface.** The modifiers below set `@Environment(\.ground)` to the resolved color. It defaults to the current theme’s stage. Sheets and popovers inherit the presenter’s ground until they paint their own.

  - Pass a surface from the [`Ground` enum](swift/LoopflowDesign/Tokens/Ground.swift) to `.ground(_:)` or `.ground(_:in:)`. With `.ground(raised ? .stageUnfocused : nil)`, `nil` leaves the view clear and inherits the enclosing ground. Toggling keeps state and focus.
  - Use `.codeWell()` for rounded rows or `.codeWell(in: .rect)` for full-bleed rows. Each layer mixes 5% text ink over the current ground.
  - Use `.listRowGround()` to paint a `List` row with the list’s ground. `.listRowGround(.surface)` overrides the fill for that row and publishes it to descendants. See [MobileRepositoryPicker](swift/LoopflowiOS/MobileRepositoryPicker.swift).

  ```swift
  InputField("Note for your next message", text: $draft, lines: .growing(1...6))
      .prose()
      .padding(Spacing.sm)
      .codeWell()
      .ground(.stage)
  ```

  Here the field’s own well sits inside a second well. Mobile accounts for both layers of ink over the stage when tinting selected text.

  Use `palette.inlineCodeFill` for inline code in `AttributedString` runs. Native hosts can resolve a `Ground` to `ThemeRGB` with `palette.definition[ground]`, then read `.nsColor` on macOS or `.uiColor` on iOS.

- **No shadows on panes.** Most themes target `1.17:1` contrast between `stage` and `desk`. Loopflow Light uses `1.08:1` and relies on the `1 pt` hairline (`#e8e8e5`) and stronger focus border to distinguish panes.
- **One tight recipe for floats.** Floating layers use `1 pt borderStrong` plus a tight shadow (`y: 2, blur: 8`, `0.12` light / `0.22` dark). Wide ambient shadows are forbidden everywhere.
- **Shape scale (`CornerRadius`):** `row: 2`, `control: 3`, `container: 4` (including notices and callouts), `pane: 6` (interior pane seams and iOS 18 fallback; outer pane corners use macOS 26 / iOS 26 system concentric styling against `containerCornerInsets`), `floating: 8` for sheets and popovers. Never `Capsule()` in chrome.
- **Marks (`Mark`):** `hairline: 1`, `spine: 2`, `keycapBase: 2`.
- **No leading-edge stripes.** Selection is a rounded `selectionFill` plus crisp ink (as in Finder, Things, Linear, Zed); status is carried by tone ink or a dot. A vertical bar on the left edge of a row, card, callout, checkpoint, quote or turn is forbidden, whatever it is called. `DesignDisciplineTests` rejects them.
- **Bottom `2 pt` line:** the only remaining `spine`, marking the active mode in `SegmentedSwitch` / mode bars. `FilterChip` carries none: filter-on uses fill and border ring.
- **No decorative chips.** Tables, cards and sidebars carry hierarchy with typography, alignment and whitespace.

## Colour, contrast & bundled themes

Loopflow ships **24 built-in themes** across 12 light/dark families inside `swift/LoopflowDesign/Themes/Catalogue/`. Visual snapshot proofs cover `Loopflow Dark`, `Loopflow Light`, and `Terracotta`; automated contrast and button-ramp proofs run across all 24 built-in themes plus adversarial theme imports in `WorkPaletteTests`.

### Semantic hues (three, one job each)

| Tone | Meaning | Restraint |
|---|---|---|
| `warning` | Human decision needed (**Waiting**, checkpoints); also disk-warning / unreachable severity on the `WindowHeader` Machine health indicator | Never used on healthy or idle rows |
| `failure` | Genuine Run failure / error, destructive verbs | Never links or diffs; distinct from normal stopped-without-error |
| `success` | Landed / completed state | Never diffs or `"Undo"` notice actions (use neutral text ink) |

Keep **Working** and **Stopped** neutral so **Waiting** draws attention. Their dots use `textSecondary` and `textTertiary`, respectively. Theme cards preview the three semantic inks as **Waiting**, **Failed**, and **Landed**.

### Colour invariants

- **≥ 4.5:1 for all readable text**, including meaningful placeholders in enabled controls. `PaletteDefinition.readabilityErrors` checks body, secondary, tertiary, heading, action, and status inks on every `Ground`. It checks `linkInk` on the desk and both stages, and `textTertiary` on `codeWell` and `requestTint`. Terminal and app errors name both colors and show measured contrast (rounded down to two decimals) alongside the minimum. App errors list surfaces that share a final color on one line.
- **Row contrast.** Words on a row that can be hovered or selected use `text` or `textSecondary`. Reserve `textTertiary` for separators and glyphs. Over `selectionFill` on `desk`, `stage`, `stageUnfocused`, `background` (sheet rows), or `surface` (`BorderedSurface(selected:)`), the validator requires 4.5:1 for `text` and `textSecondary` and 3:1 for each named status ink (`warning ink`, `error ink`, `success ink`) and the keyboard focus ring (`accentInk`). See [Row selection](swift/LoopflowDesign/Themes/README.md#row-selection).
- **Text selection.** Only `TextSelectionPainter` sets `NSTextView.selectedTextAttributes`. Desktop derives a translucent paint from the stage fill. Use `HighlightedText` for inline code wells, find matches, and changed diff words so they stay visible under a selection. On Mobile, `InputField` and the Chat composer (`.textSelectionTint()`) derive the tint from `@Environment(\.ground)`. Check contrast after compositing. See [selection colors and contrast](swift/LoopflowDesign/Themes/README.md#text-selection) for thresholds and Review page behavior.
- **Diff fills.** `LoopflowPalette.diffLine` tints additions and removals at 45%. The keyboard cursor uses `selectionFill`. A note takes precedence with 24% `keyboardFocus` and raises gutter ink from `textSecondary` to `text`. Changed words keep their opaque fill throughout. Both inks must reach 4.5:1 on each diff fill (7:1 in Contrast themes). Check `text` on the note tint over both stages and the code well at 4.5:1. See [Diff highlights](swift/LoopflowDesign/Themes/README.md#diff-highlights).
- **Monotonic neutral button ramp.** `LoopflowButtonStyle(.neutral)` steps strictly away from rest: `surface` (rest) → `surfaceMuted` (hover) → `surfaceElement` (pressed), verified for monotonic luminance distance across all 24 themes.
- **One accent control per active interaction scope.** `accent` + `accentText` (never hardcoded burgundy and white) marks at most one highest-consequence action in the active scope (a sheet covers its window as the active scope). When a checkpoint has no declared default option, render neutral ordered choices with no speculative accent.
- **Hue is never alone.** Pair status color with shape and wording. Several themes have little hue separation between warning and text or between failure and link ink.
- **Links.** Underlined primary text ink in neutral themes (accent ink where clearly separated from failure ink, as in Terracotta) so links never read as errors.
- **[Retired and renamed keys](swift/LoopflowDesign/Themes/README.md#retired-and-renamed-keys).** Desktop migrates renamed keys only in personal themes. File imports report and ignore old keys. Bundled themes and exports use current keys only.

## Typography, grid & density

### Mac type ramp

| Step | Size | Face | Uses |
|---|---|---|---|
| `title` | 26 pt | `Old Standard TT` (`.serif(.title)`) | Standalone/full-canvas editorial views only (`emphasisInk`, intrinsic multiline height, ligatures off, `-3%` tracking) |
| `repository` | 17 pt | `Old Standard TT` (`.serif(.repository)`) | Single-line Repository names in `PlaceTitle` (`text` ink, ligatures off, `-3%` tracking) |
| `lede` | 17 pt | `Atkinson 600` | Markdown H1, New Work prompt, `StateView` title |
| `heading` | 15 pt | `Atkinson 600` (`-1%` tracking) | Markdown H2, sheet title |
| `headerTitle` | 14.5 pt | `Atkinson 600` (`-1.5%` tracking) | Active Work title in the `32 pt` `WindowHeader` (`text` ink) |
| `text` | 13 pt | `Atkinson 400` (`600` in prose emphasis only; never on row selection) | Body prose (`1.5` leading, `66ch` measure), rows, body buttons |
| `mono` | 12 pt | `Spline Sans Mono 400` | Code, diffs, paths, SHAs, commands, verbatim machine errors |
| `meta` | 11 pt | `Atkinson 400` (`1.35` leading, `.monospacedDigit()` on counts) | `WindowHeader`, `PaneHeader`, filter chips, timestamps, header buttons, facts |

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

- `WindowScaffold` places the full-height sidebar beside the canvas, with an optional `sidebarHeader` inside `metrics.topInset` (so the sidebar toggle—and, when scoped, the quiet parent-scope back link—clear the traffic lights while `ScopeHeader` stays flush with top-row panes) and the header directly above the panes. It owns the outer gutters, which show only `desk`.
- `WindowMetrics` supplies header height, traffic-light clearance, corner radius and merged-title-bar state. Mac roots apply `.measuredWindowMetrics()`. Detached snapshots inject fixed measurements (32 pt header, 69 pt clearance, 16 pt radius).
- `WindowHeader` places `RexIconButton` navigation (`‹ ›`), clickable muted ancestors (dropping left-first, and omitting the window's scope and ancestors above it while the sidebar is visible), and the active Work title (`Typography.headerTitle`) on the left, with the trailing `● N` waiting trigger (`WaitingPopover`) and compact warning icon + count (`MachineHealthPopover` with Retry) on the right. A window-wide `.alert` occupies the title/crumb slot at the same height with a Retry action and full-message popover.
- `Pane` draws the sheet and publishes its ground (`stage` or `stageUnfocused`) and frame anchor (`isVisible: false` parks offscreen panes inside the flat `ZStack` without publishing ghost `.stage` anchors). `PaneHeader` takes a label or `ModeStrip` and up to three trailing controls. Companion and Session use `PaneOptionsMenu` for their trailing ellipsis. Settings composes on a `.desk` sidebar beside a framed `Pane` on `.stage`.
- `CanvasLayout` computes pane frames for the identity-preserving flat `ZStack` Work canvas: measure-capped wide split (`min(62%, 720 + 2 * columnInset)` with `[measureCap, 0.5]` snap targets), optional horizontal Session split (`"Open beside"`), `< 840 pt` single-pane deck, `⇧⌘↩` zoom, and optional full-width bottom `Shell` dock (`⌘J`). `SplitSizing` keeps the draggable `SplitDivider` seams inside the `6 pt` gutters.
- `BorderedSurface(selected:)` paints and publishes `.surface` with a `1 pt` `palette.border` hairline and `CornerRadius.pane`. Selection adds `palette.selectionFill` over the surface. Keep the border even where `stage` and `surface` match. `SheetSurface` paints and publishes `.background` for sheets.

### Signals (`swift/LoopflowDesign/Signals/`)

Signals render inside the declared slot of the smallest scope containing their cause — never as floating strips between `WindowHeader` and the canvas:

- **Window stream failure:** `WindowHeader.alert` (one-line truncated message with full text in popover and **Retry** restarting fleet and work-list observation).
- **Machine health / freshness.** `WindowHeader` counts affected Machines. Its icon uses `warning` for low disk space or unreachable Machines and `textTertiary` otherwise. `MachineHealthPopover` shows each Machine's name, verbatim sentence, `as of` timestamp when available, and **Retry**.
- **Checkpoints:** `CheckpointCard` in `.interactive` mode (docked above the Session `Composer` with a `1 pt` top hairline and zero left stripe; neutral ordered options, `1…9` `KeycapButton`s on Mac, `"Steer instead"`, and honest held/stale/submitting/unconfirmed/answered states) and `.pointer` mode (compact one-row jump affordance in `WaitingPopover`, `Brief`, `Run`, and the TUI footer).
- **Inline notices and retained-content errors.** `InlineCallout` requires an explicit `tone: CalloutTone` for its sentence. Optional `detail` and verbatim mono `machine` text are selectable. Actions follow the text. The container uses `CornerRadius.container`, a 1 pt border, and no left stripe.
  - Use `.failure` for a failed operation, such as a file read that offers **Retry**. In app views, pass a `FailureText` via `InlineCallout(_:failure:)` (`swift/Loopflow/Design/FailureText+Views.swift`) so guidance renders in Atkinson above selectable mono diagnostics; `DesignDisciplineTests` rejects string-fed `machine:` calls with `tone: .failure` outside `Design/` and `.machine(error.localizedDescription)` on caught errors:

    ```swift
    InlineCallout("Appearance settings unavailable", failure: FailureText(error))
    ```

  - Use `.warning` when someone needs to act, such as inspecting retained files after an incomplete save or reconnecting a checkout.
  - Use `.neutral` for facts such as cached results or a truncated diff. The sentence uses `palette.textSecondary` to match the detail.
- **Pane / empty / failed body:** `StateView` (left-aligned `Atkinson` `lede` title, one sentence, optional selectable verbatim `mono` `machine:` bytes at 52ch measure, concrete next-step buttons, plus `.compact` form — zero serif, zero centered icon over title).
- **Status marks.** `StatusDot` draws a 6 pt mark inside an 8 pt slot. **Waiting** uses a filled amber dot, **Failed** a filled failure dot, **Working** a hollow circle with a 1.5 pt neutral stroke, and **Stopped** a muted dot. Idle leaves the slot and label empty. Pair standalone dots with a name and use `status_word` for the accessible label.

### Data (`swift/LoopflowDesign/Data/`)

- **`MetaLine`** joins facts with `·`, drops low-priority facts whole and truncates only the last survivor. VoiceOver reads the full list. Both `MetaLine` and `MetaText` use `textSecondary` unless you pass a `WorkTone` of `.warning` or `.failure`.

  ```swift
  MetaLine([.init("1 waiting", tone: .warning), .init("2 working")]).monospacedDigit()
  ```

- **`RowChrome`** gives the primary button and its siblings one rounded hover, selection and focus area. Selection changes only the fill. The row owns the `4 pt` horizontal gutters and gaps. Labels add insets only to align columns.
  - Clicks on gutters, gaps and status marks select once. Put disclosures in `leading` and independent controls in `actions`. Clicks on a disabled `RexIconButton` do nothing. Clicks on a disabled toggle select the row.
  - Attach accessibility and help modifiers to the primary button’s label. Row modifiers also reach sibling controls. Use `.accessibilityElement(children: .ignore)` with an explicit label and value for composite labels like `ViewThatFits`.
- **`RowLabel`** puts the title, optional subtitle and both accessory slots inside the primary button. A single line is `24 pt` Compact or `32 pt` Comfortable. A nonempty subtitle adds a second line (`40 pt` total in Comfortable). VoiceOver then uses the title as the label and the subtitle as the value. Include meaningful marks such as **Waiting** alongside the subtitle in `.accessibilityValue`.

  ```swift
  RowChrome(selected: isSelected, select: open) {
      RowLabel(title, subtitle: summary)
          .accessibilityHint("Opens the review")
  } actions: { _ in
      RexIconButton("checkmark", "Complete", action: complete)
          .disabled(!canComplete)
  }
  ```

- **`PlaceTitle`** keeps Repository names in the same typeface across `RepositoryRow`, `RepositoryCard` and the featured seat.
- **`RepositoryRow`** pairs a `MonogramTile` and `PlaceTitle` with a status line. Layer selection and hover over borderless `stageUnfocused` with `CornerRadius.container`. Show the `64×16 pt` sparkline only for current, nonzero usage.
- **`RepositoryCard`** aligns the 30-day total with the title baseline. Keep tabular digits on the total and `MetaLine` so digits in Repository names retain their natural widths.
- **`WorkSummaryRow`** appears at **All repositories** for each immediate child of a repository that has open children of its own. Pair the branch’s strongest `StatusDot` with a `textStrong` title on `desk`. Show nonzero counts and the remote Machine on an optional second line. Inset the hairline between consecutive rows to the title. Root rows have no disclosure triangles.
- **`WorkRow`** uses `[indent 12/level, up to 5 levels][disclosure 16][mark 8][title][facts][hover/focus actions]`. Use `palette.text` with `Typography.textStrong` for parents with open children and `Typography.text` for leaves. Filtered rows keep their title weight and reserve an empty disclosure slot. The trailing chevron changes scope.
- **`AgentsHeading`** pairs a leading disclosure chevron and semibold **Agents** with a `MetaLine`. Show waiting in warning ink and failed in failure ink. Working and the remaining stopped count stay neutral.
- **`AgentsDrawer`** (Desktop) puts a `1 pt` hairline above `AgentsHeading` in `RowChrome`. Expand to show one `AgentRow` per Work, scrolling after five rows. Hide the drawer when empty. Follow the title and status sentence with `harness · machine` in `textSecondary`. Hide the harness first when space is tight. Keep all facts on hover and in one VoiceOver button with the title as its label and `sentence · harness · machine` as its value.
- **`AgentsGrid`** (Mobile) uses `AgentsHeading` as a full-width button. Keep tile pairs in separate, unindented `List` rows so only visible tiles load snippets. Frame each tile with `BorderedSurface(selected:)`. On working tiles, render the running agent label in single-line, tail-truncated `MetaText` (`textSecondary`) below the title and above any remote Machine line; omit it on non-working tiles. On a switcher jump, center the active tile’s row without animation, or show `AgentsHeading` if the tile is absent. Tapping the heading keeps the scroll position.
- **`UsageButterfly`** mirrors token counts across one baseline. Heights are `176 pt` (full), `40 pt` (card) and `16 pt` (spark, without ticks or hover). Unmetered buckets stay blank.
- **`DataTable`:** Computes column visibility once across the full dataset (zero scroll jitter), keeps empty cells blank (never `"—"`), draws one hairline under the header row only, and right-aligns `.monospacedDigit()` numeric columns.
- **`Composer`:** Scoped `72–76 pt` resting footer (`+`/attach icon, trailing model switcher, `Steer | Queue`, accent `arrow.up` send button), unmounted under TUI. When focused, it paints `codeWell` and publishes the result through `@Environment(\.ground)`. Otherwise it stays clear and inherits the ground.
- **`RunRail`** shows executed Run steps in order.
- **`CodeSurface`** numbers source lines, highlights syntax lazily, and supports per-line text selection. A final newline ends the last line. Pass a 1-based `line` to center it and highlight the full row with `palette.selectionFill`.
- **`DiffSurface`** renders selectable hunks with `palette.diffLine` line and word highlights. Compute `maximum` alongside the patch off the main actor for $O(1)$ gutter sizing with `CodeMetrics`. `cursor` centers and highlights a row. Desktop Changes passes `select:` for navigation and Shift-click notes. Omit it on Mobile to leave text selection alone.

  Both surfaces default to zero inset inside padded Desktop panes. Mobile sheets pass `inset: Spacing.md` to align gutters with the header while row fills span the screen.

- **`HighlightedText`** renders an `AttributedString` that may contain `backgroundColor` runs, even on Mobile or with selection disabled. It draws run backgrounds on a non-selectable copy behind the text because TextKit drops them inside a selection. Apply layout modifiers such as `.font` and `.lineSpacing` to `HighlightedText` so both layers wrap together. Strings without backgrounds render once. Foreground-only syntax coloring can use `Text` directly.

### Controls & Layers (`swift/LoopflowDesign/Controls/`, `swift/LoopflowDesign/Layers/`)

- **`MonogramTile`:** `18×18 pt` neutral one-letter tile (`surfaceElement`, `CornerRadius.control`, `Typography.meta.bold()`) shared by `ScopeHeader` and `RepositoryRow`.
- **`ScopeHeader`** anchors the sidebar's first control. Use `Typography.textStrong`, `density.rowHeight`, a trailing chevron and a `MonogramTile` for repositories. The whole row opens the picker. At the root, the header itself takes `selectionFill` when the **All repositories** table is open. Inside a scope, show the scope Work’s `StatusDot` and select the header when that Work is open. The **All Work** table has its own row below Search.
- **`ModeStrip`:** Rex-style icon-first mode switcher for Companion (`Overview · Review` on repositories, `Brief · Files` on unbound Desktop Workspaces/Sessions, and `Brief · Changes · Files · Workflow · Review` on bound Work — plus `Shell` on Mobile bound Work): active mode renders icon + label with a `2 pt` bottom `selectionEdge` underline, while inactive modes stay quiet `24×24 pt` icon buttons with shortcut tooltips (iOS uses `44 pt` horizontally scrollable touch targets in the thumb zone above `DeckTabBar`).
- **`PaletteShell`:** The `⌘K` Command Palette searches Work, Conversations, Companion modes, files and commands. The held `⌃Tab` switcher and Shell Workspace picker use the same list without a search field. Cancel restores the previous first responder.

- **`FilterChip`:** a toggle control (monochrome `selectionFill` + `borderStrong` ring when selected, no bottom spine, tabular count).
- **Buttons (`LoopflowButtonStyle`, `RexIconButton`):** `.neutral` (default, monotonic `surface → surfaceMuted → surfaceElement`), `.quiet` (subtle toolbar, inline, and footer actions — never raw `.borderless` text), `.accent` (at most one per active scope), `.success`, `.destructive`. `RexIconButton` provides `24×24 pt` icon-button targets (`13–14 pt` SF Symbol) with shortcut tooltips for header, sidebar, and composer chrome.
- **Keycaps (`Keycap`, `KeycapButton`):** Shortcut badges (`⌘K`, `⌥Tab`, `1`, `↩`) and clickable keycap actions with `1 pt` border and `2 pt` base — never plain underlined text, and never numeral keycaps on touch surfaces.
- **`InputField`** owns SwiftUI text input across Desktop, Mobile, shared views, and the design catalog. `DesignDisciplineTests.everyTextInputIsAnInputField` rejects raw `TextField`, `TextEditor`, `SecureField`, `.searchable`, `.autocorrectionDisabled`, and `.textInputAutocapitalization` outside `Controls.swift`. Only `ChatComposerInputIOS` may call `.textSelectionTint()` elsewhere.

  ```swift
  InputField("Reply", text: $draft, lines: .growing(1...6), focus: $replying)
  InputField("Work instructions", text: $prompt, lines: .editor, style: .bare, focus: $editing)
      .prose()
      .modifier(BorderedSurface())
  InputField.search("Find a file", text: $term, focus: $searching) { openFirstMatch() }
  InputField.code("Agent overrides", text: $yaml)
  ```

  - `lines:` defaults to `.one`. Both `.one` and `.growing` show prompts in `textSecondary`. A growing field scrolls after its line limit. In `.editor`, Return inserts a newline and the prompt serves only as the accessibility label.
  - On Mobile, autocorrection and autocapitalization are off by default. Call `.prose()` for Work instructions, diff notes, follow-up reasons, and Review answers to keep iOS defaults for autocorrection and sentence capitalization. All fields preserve straight quotes, double hyphens, and spacing.
  - On macOS, every `InputField` disables smart quotes, smart dashes, text replacement, and automatic spelling correction. Spell-check underlines are unchanged. `.prose()` has no effect.
  - In native editors, `NSTextView.keepTypedText()` applies the macOS rule. `UITextView.keepTypedText()` preserves punctuation and spacing and leaves autocorrection to the editor.
  - `style:` defaults to `.well`, which adds a translucent code well with a 1 pt border or `keyboardFocus` ring. Mobile and multiline wells have a minimum height of `HitTarget.control`. Use `.bare` inside an existing frame.
  - `InputField.search` shows a magnifier and, while the field has text, a clear button. Mobile labels the Return key “Search”. Pass `focus` and `onSubmit` as needed. Callers handle Escape so Settings can clear the field and sheets can dismiss. Apply `.ground(_:)` after `.modifier(MobileListSearch(...))` so the opaque search bar below navigation inherits the list’s ground.
  - Use `InputField.trigger("Search", shortcut: "⌘K") { openSearch() }` for a button with a magnifier and keycap.
  - `InputField.code` uses `.editor` with `Typography.mono` for structured text such as YAML.
- **Switches, menus & settings (`SegmentedSwitch`, `DropdownMenu`, `SettingRow`, `LoopflowToggleStyle`):** Single-ring inline switches with `2 pt` bottom selection line; neutral dropdown triggers (never stock `.menuStyle(.borderlessButton)` accent dropdowns); `SettingRow` and palette-styled `LoopflowToggleStyle` (zero stock blue/grey switches).
- **`SectionHeading`** pairs a quiet section title with an optional trailing detail.

The chroma check samples rendered Work header and sidebar pixels at both **All
repositories** (`RepositoryRow` + `WorkSummaryRow`) and a scoped **Work** outline (`WorkRow`)
in Loopflow Dark, Loopflow Light, and Terracotta. Its neutral range comes from
each theme's ground, ink, and fills. The check excludes individual semantic
marks with a one-device-pixel margin (ignoring zero-size anchors from dropped
`MetaLine` facts), and an injected stripe verifies that excess color fails.

After any `swift/` edit or refactor, run
`scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`
and commit any lowered count in `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json`.

## Motion, haptics & copy

| Interaction | Motion | Notes |
|---|---|---|
| Hover, press, disclosure | `100 ms` ease-out | Exits at `0.75×` (`75 ms`). |
| Stage focus lift, mode cross-fade | `160 ms` ease-in-out | Exits at `120 ms`. Never animates frame or terminal geometry. |
| Keyboard-initiated navigation | Instant (`0 ms`) | `⌘K`, `⌃Tab`, pane/mode focus, Next Waiting respond immediately. |
| Popover / Palette entrance | `120 ms` ease-out (`0.98 → 1.0` scale) | Sheets never bounce. |
| Split seams, pane frames & `AgentsDrawer` | Never animate geometry | Instant snap (`0 ms`) so Ghostty TUI resizes in one pass; color/opacity animate only. |
| Loading indicator | Silent for `180 ms` | Avoids flash on fast local reads. |

- **Haptics:** On Mac, play `MacHaptics.seamSnap` (`.alignment`) only when a dragged split seam hits a snap point — never on routine pane focus changes. `Reduce Motion` zeroes all animations and Mac haptics.
- **Copy:** Sentence case everywhere; buttons name explicit result verbs (`Land`, `Open in Files`, `Abandon Work`), never `"OK"` or nouns (`"Page"`). State words and sentences originate in Rust on the wire and travel verbatim to clients. Ellipsis (`…`) has no leading space (`Waking Machine…`).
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
- Serif on **All repositories** / **All Work** tables, `StateView`, empty states, errors, or product prompts.
- Leading-edge stripes of any kind, decorative chips and pills, or tinted Working dots in the Work index.
- Hand-built HTML/SVG drawings of the product or "coming soon" over a drawing.
- Duplicate components doing the same job across platforms.
- Perpetual animations/pulsing dots (only the running Graph node animates, and stops under Reduce Motion).
- Em-dash cadence (max one per chrome surface); Unicode glyphs (`⚠`, `✓`, `✗`, `↗`) where SF Symbols or words belong.
- Purple/blue gradients, neon glow, decorative blur/glass, cards inside cards, border + wide shadow on one surface, `Capsule()` chrome, or identical icon-card grids.
