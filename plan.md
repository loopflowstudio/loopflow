# Plan: Reconcile `DESIGN.md` `textTertiary` selected-row contrast claim

## Outcome & demo

`DESIGN.md` claims only what `PaletteDefinition.readabilityErrors` gates, and tells a view author which ink to pick. The `### Colour invariants` bullet reads:

> **≥ 4.5:1 for all readable text.** `PaletteDefinition.readabilityErrors` is the contract for every built-in and personal theme. `text`, `textSecondary`, and `textTertiary` (including meaningful enabled placeholders) hold at least 4.5:1 WCAG contrast on every static ground — `desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused` — and `textTertiary` also holds it on the inset tints (`codeWell`, `commandBarBase`, `requestTint`). On a selected row (`selectionFill` over `desk`, `stage`, or `stageUnfocused`) only `text` and `textSecondary` hold 4.5:1; tone inks hold 3:1. Words on a row that can be hovered or selected use `text` or `textSecondary`; `textTertiary` there is for separators and glyphs only.

Concept review (plan pass) changed three things from the first draft of this sentence:
- **It names the gate as the owner.** The contract lives in five places (`readabilityErrors`, `WorkPaletteTests`, `GhosttyThemeMapping`, `scripts/theme_catalogue.py`, `DESIGN.md`); this Task exists because the fifth copy drifted. The doc points at the gate so the next drift has an obvious winner.
- **It says "tone inks", not "status glyphs".** The gate audits the six tone inks at 3:1 on selected rows. The Stopped dot (`StatusDot.muted`), the `MetaLine` `·`, and the attended bell draw in `textTertiary`, which nothing gates on selected rows (see Deferred findings). They measure ≥ 3.65:1 on all 24 built-ins, so the doc gives them a usage rule and no ratio.
- **The usage rule covers hover.** `hoverFill` is `selectionFill` at half strength; `textTertiary` on a hovered row measures < 4.5:1 in 10 of 24 themes (worst 4.14:1, `Graphite Light` and `Tannin Light`). No row draws words in `textTertiary` today, so the rule costs nothing.

**Decision (headless choice):** Correct the claim in `DESIGN.md` rather than adding `textTertiary` on selected rows to `PaletteDefinition.readabilityErrors`.

Why enforcing `textTertiary` ≥ 4.5:1 on selected rows was passed over (probe results across all 24 bundled themes in `swift/LoopflowDesign/Themes/Catalogue/`):
- **21 of 24 bundled themes fail** on at least one selected-row surface (`desk`, `stage`, or `stageUnfocused` mixed with `selectionFill` at `selectionFill.opacity`). Worst cases: **4.11:1** on `stage` (`Arcade`), **3.95:1** on `stageUnfocused` (`Graphite Light`), **3.65:1** on `desk` (`Graphite Light` and `Folio`). Even handwritten `Loopflow Light` measures **4.46:1** (`stage`), **4.29:1** (`stageUnfocused`), and **4.12:1** (`desk`). Only `Contrast`, `Contrast Light`, and `Loopflow Dark` pass all three.
- **Zero readable text on selected rows uses `textTertiary`.** Auditing every `textTertiary` call site in `swift/` shows selected-row text (`SidebarRow`, `WorkRow`, `RepositoryRow`, `WorkSummaryRow`, `AgentRow`, `TaskRow`, `PaletteShell`, `DiffSurface`, `CodeSurface`, `ThemeChooser`, `ScopeHeader`, `FilterChip`, `SegmentedSwitch`) uses `text` and `textSecondary` (or semantic tone inks). On selected rows, `textTertiary` appears only in non-text glyphs/separators (`MetaLine` `·` interpunct, `StatusDot.muted`, `DropdownMenu` chevron, attended `bell.fill`), all of which stay ≥ 3.65:1 across all 24 themes (above WCAG 1.4.11's 3:1 non-text threshold).
- **Enforcing it would collapse the light-theme text hierarchy and break personal themes.** Pushing `Loopflow Light`'s `text-tertiary` from `#666562` to `#5f5e5b` puts it 1.15:1 from `text-secondary` (`#565551`), and generated light themes drop from 1.48–1.64× secondary-to-tertiary separation down to 1.21–1.32×. Adding a stricter `readabilityErrors` rule would also invalidate existing personal `~/.lf/themes/` files cloned from any of those 21 themes on upgrade (blocking **Apply** in Desktop and falling back to defaults in Mobile).

**Demo (headless acceptance check):**

```bash
uv run python scripts/check_repo_rules.py && uv run python scripts/check_architecture.py \
  && ! rg -q "selected rows on both" DESIGN.md \
  && rg -n "Words on a row that can be hovered or selected" DESIGN.md \
  && uv run python .lf/scratch/probe.py | tail -12
```

The `! rg` clause fails on today's `DESIGN.md`, so the check cannot pass before the edit. `.lf/scratch/probe.py` re-measures all 24 theme files (`t3/sel` = `textTertiary` on selected rows, `t3/hov` on hovered rows, `t2/sel` = `textSecondary` on selected rows); expect `t3/sel <4.5: 21`, `t3/hov <4.5: 10`, and every `t2/sel` ≥ 5.28.

(If running on macOS with Swift tests available, `swift test --package-path swift --filter WorkPaletteTests` confirms the enforced Swift contract matches the updated sentence.)

## Noun inventory

| Noun | Disposition | Role / reason |
|---|---|---|
| `PaletteDefinition.readabilityErrors` | survives | Canonical runtime and build-time contrast gate (`swift/LoopflowDesign/Tokens/BrandColors.swift`) enforced on all 24 built-ins, Ghostty imports, and personal themes. |
| `text`, `textSecondary`, `textTertiary` | survives | Three distinct ink tiers: `text`/`textSecondary` carry readable text on static grounds and selected rows; `textTertiary` carries quieter text on static grounds and inset wells (`codeWell`, `commandBarBase`, `requestTint`), disabled controls, placeholders, and non-text glyphs/separators. |
| Selected-row ground (`selectionFill` over `desk`, `stage`, `stageUnfocused`) | survives | Audited for `text` and `textSecondary` (≥ 4.5:1) and status glyphs / focus / selection edge (≥ 3:1). `DESIGN.md` previously omitted `desk` and misattributed `textTertiary` here. |
| Inset tint (`codeWell` / `commandBarBase`, `requestTint`) | survives | 5% and 8.5% `text` over `stage`; explicitly audited for `textTertiary` ≥ 4.5:1 in `readabilityErrors` and `WorkPaletteTests`. |
| `DESIGN.md` Colour invariants bullet | survives (edited) | Human-facing usage rule. Names `readabilityErrors` as the contract instead of standing as a fifth independent copy. |
| Hovered-row ground (`hoverFill` = `selectionFill` × 0.5) | collapses into the selected-row rule | No separate audit: every ink that holds on the selected ground holds on the weaker hover tint. The doc's usage rule names both states. |
| "Status glyph" on a selected row | split, flagged | The gate's noun is *tone ink* (six tones at 3:1). The Stopped dot draws `textTertiary` via `StatusDot.muted`, while the gate audits `stoppedTone.ink`, which no row draws. The doc uses the gate's noun; merging the two is a deferred finding. |

## Source of truth & affected surfaces

- **Canonical contrast enforcement:**
  - `swift/LoopflowDesign/Tokens/BrandColors.swift` (`PaletteDefinition.readabilityErrors`, lines 143–190)
  - `swift/LoopflowTests/WorkPaletteTests.swift` (`WorkPaletteTests.contrast`, lines 11–88)
  - `swift/LoopflowDesign/Tokens/GhosttyThemeMapping.swift` (`palette(...)`, lines 81–82: `secondary` targets `textGrounds + selected`; `tertiary` targets `grounds + insets`)
  - `scripts/theme_catalogue.py` (`generate(...)`, lines 209–221: `secondary` targets `grounds + selection`; `tertiary` targets `grounds + insets`)
- **Affected documentation (edited):**
  - `DESIGN.md` line 92 (`### Colour invariants` → `≥ 4.5:1 for all readable text.`).
- **Checked and already accurate (no edits needed):**
  - `swift/LoopflowDesign/Themes/README.md` (lines 74–79, 103–105 already accurately describe `loopflow-text` on selected rows and `text`/`textSecondary` on diff fills).
  - `docs/surfaces.md`, `docs/view-ontology.md` (no conflicting claim).
- **Absent / error states:** Unchanged. Personal themes violating `readabilityErrors` continue to disable **Apply** in Desktop's Theme Editor and fall back per `ThemeChoice.resolve` on Desktop and Mobile.

## What goes

- **Deleted:** Nothing.
- **Exclusions:** No changes to `BrandColors.swift`, `GhosttyThemeMapping.swift`, `WorkPaletteTests.swift`, `scripts/theme_catalogue.py`, the 24 theme files in `swift/LoopflowDesign/Themes/Catalogue/`, website/page CSS, or any Swift UI view. Because no `swift/` UI code changes, this stays on the `code` flow and requires no Visual Intent block or screenshot pass.

## Passes

Pass 1 complete in `830d7559b`. Verified the exact DESIGN.md bullet against readabilityErrors, both repository checks and the 24-theme probe (21 selected and 10 hovered below 4.5 for tertiary, minimum selected secondary 5.28).

Concept review (built pass 1): advance. Each clause of the bullet maps to a `check(…)` line in `readabilityErrors`; the acceptance check passes at `830d7559b`; the diff is one line of `DESIGN.md`. No review targets. `WorkPaletteTests` not run (no Swift changed), left to CI.

## Deferred findings

For `ship-review`. None blocks this Task.

- **The Stopped dot is drawn in an ink the gate does not audit** (separate outcome, small). `WorkExecution.statusMark` returns `.muted` for a stopped Run; `StatusDot.muted` fills with `textTertiary`. `readabilityErrors` and `WorkPaletteTests` audit `stoppedTone.ink` at 3:1 on selected rows, and no row draws that ink (`WorkTone.stopped.ink` returns `textSecondary`). All 24 built-ins measure ≥ 3.65:1, so nothing is unreadable today; a personal theme with a strong `selection-fill` has no floor. Options: add `check("selected row glyph", textTertiary, on: selected, ratio: 3)` to `readabilityErrors` plus the matching line in `WorkPaletteTests` (one line each, passes every built-in; the six adversarial imports in `WorkPaletteTests` need a run to confirm), or draw the Stopped dot in `stoppedTone.ink` and delete `.muted` (a Swift UI change, `desktop` flow). Challenges this plan's "no changes to `BrandColors.swift`" exclusion, which stays.
- **Selection over floating grounds is ungated** (note). `selectionFill` also renders over `surface` inside popovers (`HarnessModelSwitcherView` paints its list on `surface`); the gate composes it only over `desk`, `stage`, `stageUnfocused`. In dark themes `stage` is `background`, so the popover ground is unaudited. Built-ins hold (`textSecondary` ≥ 5.15:1 on selected `surface`); the only sub-4.5 cell is selected `surfaceElement` (`Loopflow Dark` 4.33:1, `Fjord` 4.48:1), which no view composes.
- **Five copies of one contrast matrix** (note). `WorkPaletteTests.contrast` re-derives the matrix from rendered colours instead of asserting `readabilityErrors.isEmpty`, and the two generators carry their own target lists. The test's independence is deliberate (it checks composited `Color`s, not `ThemeRGB` math); the generators could read their targets from one list. Not worth a Task until the matrix changes again.
- **Enforcing `textTertiary` ≥ 4.5:1 on selected rows** stays rejected for the reasons above; recorded in `.lf/scratch/questions.md`.
