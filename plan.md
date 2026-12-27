# 1166e2 — Align Choose Theme "Selected row" preview with real sidebar `selectionFill`

Indivisible change, one PR, ~20 lines across 4 files. Flow: `desktop`.

## Outcome & demo

In Desktop **Settings → Appearance**, every theme card's `"Selected row"` swatch paints with `palette.text` on `palette.selectionFill` directly over the card ground (`palette.background`) instead of solid `palette.workSelectedFill` / `palette.workSelectedText`. Customizing a theme's `"Row selection tint"` or `"Row selection opacity"` moves both the Choose Theme preview card and real sidebar/tab/list selection together.

- **Interactive demo:** Open **Settings → Appearance**. Compare each theme card's `"Selected row"` swatch against the selected row in that theme's Work sidebar; click **Customize**, drag **Row selection opacity**, click **Apply**, and confirm the card swatch tracks the change alongside the sidebar.
- **Headless acceptance check:**
  1. `scripts/test_desktop.sh --filter "ThemeWorkflowTests|ThemeTests|WorkPaletteTests|DesignRatchetTests|DesignDisciplineTests"` passes with zero ratchet increases (`LoopflowMac/paletteReference` is 109 after this branch, down from 111; `shapeConstructor` stays 15).
  2. `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"` renders `settings` and `work` PNGs; inspect each theme's `settings` PNG directly alongside its `work` PNG to verify the `"Selected row"` swatch shows the quiet `selectionFill` whisper fill across Light, Dark, and Terracotta without disappearing into dark card backgrounds.

## Probe findings (why no `desk` underlay)

Measuring all 24 bundled themes in `swift/LoopflowDesign/Themes/Catalogue/` ruled out layering `selectionFill` over a `palette.desk` underlay inside `ThemeCard`:

1. **Dark-theme contrast collapse against the card:** In dark themes `desk` is ~1.17:1 darker than `background` while `selectionFill` lightens by ~12%, so `selectionFill @ desk` lands back at `background` luminance: **1.05:1** in Graphite (`#1e1e1e` on `#191919`), **1.07:1** in Folio Night, **1.10:1** in Arcade, **1.11:1** in Fig and Sorbet, **1.12:1** in Tannin, **1.13:1** in Signal, **1.15:1** in Terracotta, **1.20:1** in Loopflow Dark. On a `background` card the sample nearly vanishes.
2. **Design ratchet failure:** Adding `palette.desk` inside `swift/LoopflowMac/Views/ThemeChooser.swift` increments `LoopflowMac/paletteReference` from 111 to 112 and fails `DesignRatchetTests`.
3. **Direct `selectionFill` on `background` passes everywhere:** Across all 24 bundled themes, `selectionFill` composited directly over `background` produces **1.26:1–1.43:1** fill-to-card separation (Loopflow Light `1.31:1` `#e1e1e1` on `#ffffff`, Loopflow Dark `1.43:1` `#434546` on `#2b2d30`, Terracotta `1.38:1` `#4f362d` on `#391e16`, Graphite `1.35:1`), matching the real `1.28:1–1.41:1` step of a selected sidebar row on `desk` (`WorkPaletteTests.referenceSelection`), with **8.32:1–16.56:1** `text` contrast. Replacing `workSelectedText`/`workSelectedFill` with `text`/`selectionFill` keeps `LoopflowMac/paletteReference` at 111.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `PaletteDefinition.selectionFill` (`loopflow-selection-fill`, `loopflow-selection-opacity`) | **survives** | Canonical translucent row/tab/list selection paint used by `RowChrome`, `Controls`, `ScopeHeader`, `WorkOutlinerTable`, `WorkShellDock`, `SettingsSearch`, `CodeSurface`, `DiffSurface`, and now `ThemeCard`. |
| `PaletteDefinition.text` | **survives** | Canonical primary ink painted over `selectionFill` in every real selected row and now in `ThemeCard`. |
| `PaletteDefinition.workSelectedFill` / `workSelectedText` | **survives** | Still owns `NSTextView.selectedTextAttributes` in `swift/LoopflowMac/Design/NativeTextPalette.swift:108-109` and remains part of the theme file format (`loopflow-work-selected-fill` / `-text`). |
| `PaletteDefinition.workSelectedSecondaryText` | **survives as stored data only** | Paints nothing: `NSTextView.selectedTextAttributes` takes one foreground. Its editor picker, its `readabilityErrors` check and its `LoopflowPalette` color projection are deleted here; `PaletteDefinition` keeps the field and `GhosttyThemeMapping.swift:114` still derives it, so the editor offers no control that changes nothing and a role nobody sees cannot disable **Apply**. `ThemeFile` still parses and exports `loopflow-work-selected-secondary-text`; removing the key is a theme-file format change across 24 bundled files, `scripts/theme_catalogue.py` and personal `~/.lf/themes` exports, deferred to its own retired-key Task. |
| `ThemeCard` (`swift/LoopflowMac/Views/ThemeChooser.swift`) | **survives** | Existing theme preview card; only its `"Selected row"` foreground/background roles change. |
| `ThemeEditor` selection labels (`swift/LoopflowMac/Views/ThemeEditor.swift`) | **collapsed** (relabeled in place) | Group `"Work selection"` → `"Selection"`, row selection listed first: `"File selection tint"` / `"File selection opacity"` → `"Row selection tint"` / `"Row selection opacity"`; `"Selected fill"` → `"Text selection fill"`; `"Selected text"` keeps its label. The opacity slider moved inside the group beside the tint. The `"Selected secondary text"` picker is deleted. Key paths and file keys unchanged. |
| `readabilityErrors` label `"selected text"` (`BrandColors.swift`) | **split** | The row checks now say `"selected row text"` / `"selected row secondary text"`; `"selected text"` means only `workSelectedText` on `workSelectedFill`, matching the `"Selected text"` picker. |
| Desk underlay inside `ThemeCard` | **deleted** (rejected) | Fails contrast in dark themes (`1.05:1–1.15:1` vs card `background`) and breaks `DesignRatchetTests`. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical source:** `ThemeDefinition.palette` (`swift/LoopflowDesign/Tokens/BrandColors.swift`) parsed via `ThemeFile.parse` (`swift/LoopflowDesign/Tokens/ThemeFile.swift`) and derived via `GhosttyThemeMapping` (`swift/LoopflowDesign/Tokens/GhosttyThemeMapping.swift`).
- **Affected surfaces:**
  1. `swift/LoopflowMac/Views/ThemeChooser.swift` (`ThemeCard`, lines 199–201):
     ```swift
     Text("Selected row").foregroundStyle(palette.text)
         .padding(.horizontal, Spacing.xs).padding(.vertical, Spacing.xxs)
         .background(palette.selectionFill, in: RoundedRectangle(cornerRadius: CornerRadius.row))
     ```
  2. `swift/LoopflowMac/Views/ThemeEditor.swift` (lines 34–45): relabel the `"Work selection"` group and opacity slider (including its `accessibilityLabel`) so `"Row selection tint/opacity"` matches `ThemeCard` and real rows, and `"Text selection fill/text"` matches `NativeTextPalette.swift`. Row selection fields come first. Delete the `workSelectedSecondaryText` picker.
  3. `swift/LoopflowDesign/Tokens/BrandColors.swift` (lines 172–173): rename the text-selection check label to `"text selection text"` and delete the `workSelectedSecondaryText` check. This only loosens validation, so every theme that applies today still applies.
  4. `swift/LoopflowDesign/Themes/README.md` (lines 75–77): update the Derived app roles note so it states that selected Work rows and the theme preview use `loopflow-selection-fill` at `loopflow-selection-opacity`, while `loopflow-work-selected-fill` is native text selection.
- **Sibling surfaces checked:**
  - **Loopflow Mobile (`swift/LoopflowiOS/`):** Has no `ThemeChooser`, `ThemeCard`, or `ThemeEditor` — themes sync from the Machine via `MachineTheme.swift` and render real rows with `palette.selectionFill`. No iOS code changes needed.
  - **`design/prototypes/desktop.css`:** Static historical CSS prototype; untouched.
- **Absent / error states:** When a personal or Ghostty theme omits `loopflow-selection-fill` or `loopflow-selection-opacity`, `ThemeFile.parse` + `GhosttyThemeMapping` derive `palette.text` at `0.12` (dark) / `0.13` (light). Out-of-range opacity (`!(0...1)`) or unreadable contrast is caught by `PaletteDefinition.readabilityErrors`, displayed via `InlineCallout` in `ThemeEditor`, and disables **Apply**.

## Visual Intent

- **Chrome budget:** Zero chrome added or removed; one existing swatch inside `ThemeCard` changes paint roles. No border, stripe, weight change, or capsule added.
- **Hierarchy:** Unchanged and cleaner. The `"Selected row"` sample shifts from a heavy solid block to the real quiet whisper fill (`1.26:1–1.43:1` over card ground), letting the theme name (`emphasisInk`, `Typography.textStrong`) and accent `Run` pill lead the card.
- **Surfaces and themes:** Reuses `ThemeCard`, `palette.selectionFill`, `palette.text`, `palette.background`, and `CornerRadius.row`. Verified mathematically across all 24 bundled themes (`1.26:1–1.43:1` chip-to-card contrast; `8.32:1–16.56:1` text-to-chip contrast); no status colors touched.
- **Visual verification:** Run `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"` and inspect every generated `settings` PNG alongside the matching `work` PNG in `.lf/scratch/screenshots/`.

## Boundaries & security

- **Performance / scale / recovery:** Pure SwiftUI token swap in a static card; zero runtime cost, zero persistence or wire-schema change, existing `~/.lf/themes` and `~/.config/ghostty/themes` files continue loading identically.
- **Security and privacy:** `lf security-review` not needed — no auth, secrets, credential forwarding, telemetry, outbound data, install/release publishing, or untrusted input paths change.

## What goes

- **Deleted in this PR:** The `"Selected secondary text"` editor picker and the `workSelectedSecondaryText` readability check (the role paints nothing). `workSelectedFill` and `workSelectedText` remain required by `NativeTextPalette.swift`, and all existing tests (`ThemeWorkflowTests`, `ThemeTests`, `WorkPaletteTests`) remain valid untouched — `WorkPaletteTests:32` measures the bundled roles directly, not the error list.
- **Explicit exclusions:**
  - Retiring `workSelectedSecondaryText` (`loopflow-work-selected-secondary-text`) or renaming `workSelected*` file keys (requires theme-file migration + 24 catalogue updates).
  - Changing `BrandColors.readabilityErrors` to reject hand-edited themes on `background` selection (risks breaking existing personal themes for a swatch preview).
  - Adding a brittle ViewInspector modifier test; real contrast invariants are already checked across all 24 themes + adversarial imports in `WorkPaletteTests`, and visual fidelity is verified via rendered screenshots.

## Passes

Pass 1 complete in `2ac1c56242` (docs `f29414a2b6`). All 62 focused tests and Swift boundaries passed, including the ratchet. Inspected Settings and both Work widths in all three themes. Settings opens on light cards, so see `.lf/scratch/preview-*.png` for all three cards and selected rows before and after applying 5% opacity through the slider.

## Edited docs

- `swift/LoopflowDesign/Themes/README.md` — updated **Derived app roles** for `loopflow-selection-fill` / `loopflow-selection-opacity` (real rows + Choose Theme **Selected row** preview + **Selection → Row selection tint** / **Row selection opacity** editor controls) and `loopflow-work-selected-fill` / `loopflow-work-selected-text` (native text selection + **Selection → Text selection fill** / **Text selection text**).

## Review targets

Built concept review (pass 1, `64db6ea8db`): all met, none open. Page: `.lf/scratch/concept-review.html`.

- Card swatch paints `text` on `selectionFill` over the card ground — met (`ThemeChooser.swift:199-201`).
- Row opacity moves card and rows together; text-selection edits leave the card alone — met (`themeCardRespondsToRowOpacityButIgnoresNativeTextSelection`, `.lf/scratch/preview-*.png`).
- A role nobody sees cannot disable **Apply** — met (`onlyVisibleTextSelectionInkCanBlockApply`).
- Ratchet does not rise — met (`paletteReference` 111 → 109).

## Deferred findings

For `ship-review`; none blocks this PR.

- **Code still says `workSelected*` for text selection (separate outcome).** After this PR people read "Text selection fill" while Swift says `workSelectedFill` and files say `loopflow-work-selected-fill`. Renaming property and key together, and retiring `loopflow-work-selected-secondary-text` (still stored, exported, and derived in `GhosttyThemeMapping.swift:114` for no painter) in the same pass, costs ~40 Swift lines across 8 files, 24 catalogue files, `scripts/theme_catalogue.py`, and a retired-key import path like `loopflow-titlebar`. Irreversible once exported files carry the new key, so it gets its own Task.
- **Text selection has no preview (note).** The card's old swatch was the only place `workSelectedFill` showed in Settings, under the wrong name. After this PR a person editing "Text selection fill" sees it only by selecting text in a real pane. No real complaint yet.
- **Card ground is not a checked selection surface (note).** `readabilityErrors` checks row selection on `desk`, `stage` and `stageUnfocused`; the card paints on `background`, which differs from `stage` in light themes. All 24 bundled themes pass on `background` (probe). A hand-edited light theme could show a faint card swatch while real rows pass. Deliberately not validated: a preview should not reject a theme.
- **Two close error names (note).** "App selected row text" (row ink on tint) and "App selected text" (native text selection) differ by one word. Each matches its control; `ThemeTests` pins the second. Speculative confusion only.
