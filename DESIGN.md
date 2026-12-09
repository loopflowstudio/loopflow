# Loopflow Design

One design system for the website, Loopflow for Mac, and Loopflow for iPhone.
Code tokens live in `swift/Loopflow/Design/DesignSystem.swift` and `website/static/style.css`;
`DesignDisciplineTests.swift`, `WorkPaletteTests.swift`, and `scripts/check_repo_rules.py` enforce token hygiene.

## Visual principles

A terminal with a memory. The terminal pane is the product; everything around it gets out of the way.

- **The work is the picture.** Show a real terminal, Task, or command — never hand-drawn app mockups.
- **Quiet until it matters.** Healthy Sessions have no status chrome; spend color, weight, and motion only on what needs action.
- **Dense, then legible.** Tool density without truncation; drop a field rather than clipping three.
- **One idea per surface.** Words carry status first, color second; delete redundant labels.
- **Fast is part of the look.** Under 100 ms to respond; nothing animates that did not change.
- **Every state offers its next step.** ("Connect Linear", not "Linear unavailable".)
- **Agents work for the person, not the other way around.** Orient status, filters, and notifications primarily around Run state (`Waiting`, `Working`, `Stopped`, `Idle`) and attended/open state — not a Task Session's terminal program status, and not language that makes the person feel on call for agents.

## Typography & Shape

- **Three voices:** Serif (`Old Standard TT`, ≥24 pt only, ligatures off, −3% tracking, max one per screen) for human titles; Sans (`Atkinson Hyperlegible Next`) for interface; Mono (`Spline Sans Mono`) only for terminal-pasteable values (commands, paths, IDs, SHAs, diffs, tabular numbers).
- **Monotonic hierarchy:** `Heading > Content > Control/Metadata` on every surface (`15 pt` semibold pane title > `13 pt` body prose > `11–12 pt` controls and metadata on Mac).
- **Density invariance:** **Compact** (default) and **Comfortable** adjust strip height, padding, row pitch, and control targets without changing type sizes, so Compact never inverts heading over prose.
- **Minimum readable size:** ≥11 pt Desktop, ≥12 pt iPhone, ≥12 px Web.
- **App shape scale (Folio Instrument):** row `2`, control `3`, container `4`, pane `6`, floating layer `8` (website keeps its CSS tokens separately).
- **Desk, stage, and spine:** The focused pane lifts from the darker `desk` onto the lit `stage` with a 1 pt hairline edge and no shadow (160 ms shift, instant under Reduce Motion). Selected rows, active tabs, and person requests carry a 2 pt neutral ink spine over a low-opacity fill; colored spines belong only to status (Checkpoint, failure).
- **Links:** Underlined primary text ink in neutral themes (accent ink where clearly separated from failure ink, as in Terracotta) so links never read as errors.
- **Buttons:** `24 pt` high in Compact and `28 pt` in Comfortable, with `11–12 pt` labels in pane chrome. Use neutral ink and at most one accent button per surface.
- **Empty/failed states:** Left-aligned serif title, one sentence, next-step buttons (no icon over centered title). In a pane sitting beside a Brief, use the lede step instead of a second serif title.

## Controls

Views outside `swift/Loopflow/Design/` compose from this small, closed control set instead of hand-rolling stock SwiftUI button, menu, or text-field chrome:

- **Buttons (`LoopflowButtonStyle`):** `.neutral` (default), `.quiet` (subtle toolbar, inline, and footer actions — never raw `.borderless` text), `.accent` (at most one per surface), `.success`, `.destructive`.
- **Keycaps (`Keycap`, `KeycapButton`):** keyboard shortcut badges (`⌘K`, `⌥Tab`, `1`, `↩`) and clickable keycap actions (`[1] Continue`) with a 1 pt border and 2 pt bottom base — never plain underlined text.
- **Filter chips & menus (`FilterChip`, `DropdownMenu`):** monochrome toggle chips with a 2 pt bottom selection line, and neutral dropdown triggers — never stock `.menuStyle(.borderlessButton)` accent dropdowns.
- **Segmented switches (`SegmentedSwitch`):** inline toggles (`Chat │ TUI`, `Steer │ Queue`) with a single ring and 2 pt bottom selection line.
- **Inputs (`InputField`):** borderless well with 1 pt hairline border and focus ring — never stock `.roundedBorder` bezels.
- **Rows & headings (`SidebarRow`, `SectionHeading`, `EmptyState`, `StateView`):** 24 pt Compact / 32 pt Comfortable rows with whisper selection fill and 2 pt leading spine; quiet section headings on the ramp.

## Visual Intent

For a Swift UI change, use `.lf/flows/desktop.yaml` or `.lf/flows/mobile.yaml` (never plain `code`) and record four choices in the plan before implementation.

- **Chrome budget.** Allow at most one header bar per pane (`32 pt` Compact / `38 pt` Comfortable; ≤38 pt). Keep the resting 2-row composer in `72–76 pt` (target ~74 pt) and unmount it under TUI. Name the chrome the change folds or removes.
- **Hierarchy.** Say what dominates in a one-second squint, verify monotonic `Heading > Content > Control/Metadata`, and say what collapses or recedes by default.
- **Surfaces and themes.** Name the reused `Design/` primitives. Keep cards on a single level, reserve green for ready-to-merge and completed states, and keep healthy or idle states neutral across bundled themes.
- **Visual verification.** Render real screenshots (`uv run python scripts/loopflow-dev.py screenshots` for Desktop and shared views, plus Simulator captures for iPhone screens) and inspect every affected PNG directly across Dark, Light, and a non-default bundled theme before publishing. Never publish a Swift UI PR without inspecting rendered screenshots.

## What we avoid

- Small tracked uppercase labels/kickers (only acronyms use caps).
- Monospace for prose, titles, links, captions, or buttons.
- Colored leading-edge stripes on rows without status.
- Hand-built HTML/SVG drawings of the product or "coming soon" over a drawing.
- Duplicate components doing the same job across platforms.
- Perpetual animations/pulsing dots (only the running Graph node animates, and stops under Reduce Motion).
- Em-dash cadence (max one per page); Unicode glyphs (`⚠`, `✓`, `✗`, `↗`) where SF Symbols or words belong.
- Purple/blue gradients, neon glow, decorative blur/glass, cards inside cards, border + wide shadow on one surface, identical icon-card grids.
