# Plan: Reconcile `DESIGN.md` `textTertiary` selected-row contrast claim

## Outcome & demo

`DESIGN.md` states the exact contrast contract enforced by `PaletteDefinition.readabilityErrors`, `WorkPaletteTests`, `GhosttyThemeMapping`, and `scripts/theme_catalogue.py`: `text`, `textSecondary`, and `textTertiary` hold ≥ 4.5:1 on all seven static grounds (`desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused`); `textTertiary` holds ≥ 4.5:1 on inset tints (`codeWell` / `commandBarBase` and `requestTint`); and on selected rows (`selectionFill` over `desk`, `stage`, and `stageUnfocused`), `text` and `textSecondary` hold ≥ 4.5:1 while status glyphs hold ≥ 3:1 — with readable text on selected rows using `text` or `textSecondary`, never `textTertiary`.

**Decision (headless choice):** Correct the claim in `DESIGN.md` rather than adding `textTertiary` on selected rows to `PaletteDefinition.readabilityErrors`.

Why enforcing `textTertiary` ≥ 4.5:1 on selected rows was passed over (probe results across all 24 bundled themes in `swift/LoopflowDesign/Themes/Catalogue/`):
- **21 of 24 bundled themes fail** on at least one selected-row surface (`desk`, `stage`, or `stageUnfocused` mixed with `selectionFill` at `selectionFill.opacity`). Worst cases: **4.11:1** on `stage` (`Arcade`), **3.95:1** on `stageUnfocused` (`Graphite Light`), **3.65:1** on `desk` (`Graphite Light` and `Folio`). Even handwritten `Loopflow Light` measures **4.46:1** (`stage`), **4.29:1** (`stageUnfocused`), and **4.12:1** (`desk`). Only `Contrast`, `Contrast Light`, and `Loopflow Dark` pass all three.
- **Zero readable text on selected rows uses `textTertiary`.** Auditing every `textTertiary` call site in `swift/` shows selected-row text (`SidebarRow`, `WorkRow`, `RepositoryRow`, `WorkSummaryRow`, `AgentRow`, `TaskRow`, `PaletteShell`, `DiffSurface`, `CodeSurface`, `ThemeChooser`, `ScopeHeader`, `FilterChip`, `SegmentedSwitch`) uses `text` and `textSecondary` (or semantic tone inks). On selected rows, `textTertiary` appears only in non-text glyphs/separators (`MetaLine` `·` interpunct, `StatusDot.muted`, `DropdownMenu` chevron, attended `bell.fill`), all of which stay ≥ 3.65:1 across all 24 themes (above WCAG 1.4.11's 3:1 non-text threshold).
- **Enforcing it would collapse the light-theme text hierarchy and break personal themes.** Pushing `Loopflow Light`'s `text-tertiary` from `#666562` to `#5f5e5b` puts it 1.15:1 from `text-secondary` (`#565551`), and generated light themes drop from 1.48–1.64× secondary-to-tertiary separation down to 1.21–1.32×. Adding a stricter `readabilityErrors` rule would also invalidate existing personal `~/.lf/themes/` files cloned from any of those 21 themes on upgrade (blocking **Apply** in Desktop and falling back to defaults in Mobile).

**Demo (headless acceptance check):**

```bash
uv run python scripts/check_repo_rules.py && uv run python scripts/check_architecture.py && rg -n "≥ 4\.5:1 for all readable text" -A 3 DESIGN.md
```

(If running on macOS with Swift tests available, `swift test --package-path swift --filter WorkPaletteTests` confirms the enforced Swift contract matches the updated sentence.)

## Noun inventory

| Noun | Disposition | Role / reason |
|---|---|---|
| `PaletteDefinition.readabilityErrors` | survives | Canonical runtime and build-time contrast gate (`swift/LoopflowDesign/Tokens/BrandColors.swift`) enforced on all 24 built-ins, Ghostty imports, and personal themes. |
| `text`, `textSecondary`, `textTertiary` | survives | Three distinct ink tiers: `text`/`textSecondary` carry readable text on static grounds and selected rows; `textTertiary` carries quieter text on static grounds and inset wells (`codeWell`, `commandBarBase`, `requestTint`), disabled controls, placeholders, and non-text glyphs/separators. |
| Selected-row ground (`selectionFill` over `desk`, `stage`, `stageUnfocused`) | survives | Audited for `text` and `textSecondary` (≥ 4.5:1) and status glyphs / focus / selection edge (≥ 3:1). `DESIGN.md` previously omitted `desk` and misattributed `textTertiary` here. |
| Inset tint (`codeWell` / `commandBarBase`, `requestTint`) | survives | 5% and 8.5% `text` over `stage`; explicitly audited for `textTertiary` ≥ 4.5:1 in `readabilityErrors` and `WorkPaletteTests`. |
| `DESIGN.md` Colour invariants bullet | survives (edited) | Human-facing specification that must match `readabilityErrors` and `WorkPaletteTests`. |

## Source of truth & affected surfaces

- **Canonical contrast enforcement:**
  - `swift/LoopflowDesign/Tokens/BrandColors.swift` (`PaletteDefinition.readabilityErrors`, lines 143–190)
  - `swift/LoopflowTests/WorkPaletteTests.swift` (`WorkPaletteTests.contrast`, lines 11–88)
  - `swift/LoopflowDesign/Tokens/GhosttyThemeMapping.swift` (`palette(...)`, lines 81–82: `secondary` targets `textGrounds + selected`; `tertiary` targets `grounds + insets`)
  - `scripts/theme_catalogue.py` (`generate(...)`, lines 209–221: `secondary` targets `grounds + selection`; `tertiary` targets `grounds + insets`)
- **Affected documentation:**
  - `DESIGN.md` line 92 (`### Colour invariants` → `≥ 4.5:1 for all readable text.`).
- **Checked and already accurate (no edits needed):**
  - `swift/LoopflowDesign/Themes/README.md` (lines 74–79, 103–105 already accurately describe `loopflow-text` on selected rows and `text`/`textSecondary` on diff fills).
  - `docs/surfaces.md`, `docs/view-ontology.md` (no conflicting claim).
- **Absent / error states:** Unchanged. Personal themes violating `readabilityErrors` continue to disable **Apply** in Desktop's Theme Editor and fall back per `ThemeChoice.resolve` on Desktop and Mobile.

## What goes

- **Deleted:** Nothing.
- **Exclusions:** No changes to `BrandColors.swift`, `GhosttyThemeMapping.swift`, `WorkPaletteTests.swift`, `scripts/theme_catalogue.py`, the 24 theme files in `swift/LoopflowDesign/Themes/Catalogue/`, website/page CSS, or any Swift UI view. Because no `swift/` UI code changes, this stays on the `code` flow and requires no Visual Intent block or screenshot pass.

## Passes

### Pass 1: Reconcile `DESIGN.md` line 92 with `readabilityErrors`

1. Update the `≥ 4.5:1 for all readable text.` bullet in `DESIGN.md` (`### Colour invariants`) so it accurately separates:
   - Static grounds (`desk`, `background`, `surface`, `surfaceMuted`, `surfaceElement`, `stage`, `stageUnfocused`): `text`, `textSecondary`, and `textTertiary` (including meaningful enabled placeholders) hold ≥ 4.5:1 across all 24 themes.
   - Inset tints (`codeWell` / `commandBarBase` and `requestTint` over `stage`): `textTertiary` holds ≥ 4.5:1 across all 24 themes.
   - Selected rows (`selectionFill` over `desk`, `stage`, and `stageUnfocused`): `text` and `textSecondary` hold ≥ 4.5:1 and status glyphs hold ≥ 3:1; readable text on selected rows uses `text` or `textSecondary`, not `textTertiary`.
2. Run `uv run python scripts/check_repo_rules.py` and `uv run python scripts/check_architecture.py` to confirm all repo and architecture checks pass.
