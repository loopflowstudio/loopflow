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

## Typography & Shape

- **Three voices:** Serif (`Old Standard TT`, ≥24 pt only, ligatures off, −3% tracking, max one per screen) for human titles; Sans (`Atkinson Hyperlegible Next`) for interface; Mono (`Spline Sans Mono`) only for terminal-pasteable values (commands, paths, IDs, SHAs, diffs, tabular numbers).
- **Minimum readable size:** ≥11 pt Desktop, ≥12 pt iPhone, ≥12 px Web.
- **Shape scale:** control radius 4, row 8, pane 12, floating layer 16.
- **Buttons:** 24 pt high, 13 pt text, neutral; at most one accent button per surface.
- **Chrome budget:** single header bar per pane ≤36 pt; empty composer resting height ≤72 pt. Fold or delete existing chrome instead of stacking a second bar.
- **Empty/failed states:** left-aligned serif title, one sentence, next-step buttons (no icon over centered title).

## What we avoid

- Small tracked uppercase labels/kickers (only acronyms use caps).
- Monospace for prose, titles, links, captions, or buttons.
- Colored leading-edge stripes on rows without status.
- Hand-built HTML/SVG drawings of the product or "coming soon" over a drawing.
- Duplicate components doing the same job across platforms.
- Perpetual animations/pulsing dots (only the running Graph node animates, and stops under Reduce Motion).
- Em-dash cadence (max one per page); Unicode glyphs (`⚠`, `✓`, `✗`, `↗`) where SF Symbols or words belong.
- Purple/blue gradients, neon glow, decorative blur/glass, cards inside cards, border + wide shadow on one surface, identical icon-card grids.
