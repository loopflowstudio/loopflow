# Open choices & headless assumptions

- **Correct `DESIGN.md` vs. enforce `textTertiary` ≥ 4.5:1 on selected rows in `PaletteDefinition.readabilityErrors`:**
  Chose correcting `DESIGN.md`. Reversing to enforcement later would require updating `BrandColors.readabilityErrors`, `GhosttyThemeMapping`, `WorkPaletteTests`, `scripts/theme_catalogue.py`, handwritten `Loopflow Light` (and 20 generated themes + CSS/prototype exports), moving to the `desktop` flow for screenshot inspection, and adding an upgrade note in `release/unreleased/` for affected personal `~/.lf/themes` files.
  Basis for this choice:
  - 21 of 24 bundled themes (including `Loopflow Light` at 4.12:1 on `desk` / 4.29:1 on `stageUnfocused` / 4.46:1 on `stage`) fail 4.5:1 for `textTertiary` on selected rows (overall worst: 4.11:1 on `stage` in `Arcade`, 3.95:1 on `stageUnfocused` in `Graphite Light`, 3.65:1 on `desk` in `Graphite Light` and `Folio`).
  - Zero readable text on selected rows uses `textTertiary`; selected rows use `text` and `textSecondary` (with `textTertiary` limited on selected rows to non-text glyphs/separators that remain ≥ 3.65:1 > 3:1 WCAG 1.4.11).
  - Enforcing 4.5:1 on selected rows would collapse the light-theme `textSecondary` → `textTertiary` distinction (e.g. `Loopflow Light` `#565551` vs `#5f5e5b`, 1.15:1 apart) and break existing personal themes on upgrade.

- **Gate `textTertiary` at 3:1 on selected rows now, or leave it to a later Task:**
  Left it. The Stopped dot, `MetaLine` separator and attended bell draw in `textTertiary` on selected rows with no gated floor (built-ins measure ≥ 3.65:1). The plan excludes `BrandColors.swift`, so `DESIGN.md` gives these glyphs a usage rule and no ratio; the one-line gate is listed under `## Deferred findings` in `plan.md`.
