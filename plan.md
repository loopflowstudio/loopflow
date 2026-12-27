# 1166e2 — Choose Theme "Selected row" shows the real row selection

Indivisible change, one PR, ~20 lines. Flow: `desktop`.

## Observations

- Every real selected row, tab and list paints `palette.selectionFill` (a tint at an opacity) with ordinary `palette.text` ink: `RowChrome.swift:47`, `Controls.swift:100/145/198/363`, `ScopeHeader.swift:38`, `WorkOutlinerTable.swift:172/207`, `WorkShellDock.swift:243`.
- The sidebar ground is `palette.desk` (`WorkSidebarView.swift:125`).
- `ThemeCard` (`swift/LoopflowMac/Views/ThemeChooser.swift:199-201`) draws "Selected row" with `workSelectedText` on solid `workSelectedFill`, on a card whose ground is `palette.background`.
- `workSelectedFill` / `workSelectedText` otherwise paint only native text selection (`NativeTextPalette.swift:108-109`). `workSelectedSecondaryText` paints nothing; only the editor, the theme file and the readability check touch it.
- Readability is already checked for `text` and `textSecondary` on `selectionFill` over `desk`, `stage`, `stageUnfocused` (`BrandColors.swift:160-167`, `WorkPaletteTests.swift:43-53`). It is not checked over `background`, which can differ from all three in a light theme.
- The Theme editor's group is titled "Work selection"; its "Selected fill / text" rows edit text selection, and "File selection tint / opacity" edit what rows actually paint.

## What to build

1. **Preview.** In `ThemeCard`, the "Selected row" sample becomes the sidebar's own pixels: `palette.text` ink on `palette.selectionFill` layered over `palette.desk`, same `CornerRadius.row` shape and padding.

   ```swift
   let row = RoundedRectangle(cornerRadius: CornerRadius.row)
   Text("Selected row").foregroundStyle(palette.text)
       .padding(.horizontal, Spacing.xs).padding(.vertical, Spacing.xxs)
       .background(palette.selectionFill, in: row)
       .background(palette.desk, in: row)
   ```

   The desk underlay is what makes it the sidebar's color rather than "selection over a pane", and it puts the sample inside the contrast the palette already guarantees. No new palette member.

2. **Editor labels** (`ThemeEditor.swift:34-45`) say what each color paints. Group "Selection": "Row selection tint", slider "Row selection opacity" (also its accessibility label), "Text selection fill", "Text selection text", "Text selection secondary text". Key paths and file keys unchanged.

3. **`swift/LoopflowDesign/Themes/README.md:75-77`**: the theme preview shows the row selection (`loopflow-selection-fill` at `loopflow-selection-opacity` over `loopflow-desk`); `loopflow-work-selected-fill` is native text selection only.

## Demo

Settings → Appearance. Each theme card's "Selected row" sample is the same color as the selected row in that theme's Work sidebar. Customize a theme, drag "Row selection opacity", save: the card's sample moves with it, as the sidebar does.

## Visual Intent

- **Chrome budget.** None added or removed; one sample inside an existing card changes paint.
- **Hierarchy.** Unchanged. The sample gets quieter (whisper fill instead of a solid block), so the theme name and the Run button lead the card, as they should.
- **Surfaces and themes.** Reuses `ThemeCard`, `selectionFill`, `desk`, `text`, `CornerRadius.row`. All 24 bundled themes; no status color involved.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"`, open the `settings` PNGs, and compare each card's sample against the selected sidebar row in the same theme's Work window PNG.

## Verify

- `xcodebuild test` filtered to `ThemeWorkflowTests`, `ThemeTests`, `WorkPaletteTests` (existing; they must stay green untouched).
- Screenshots as above. Expected: in Loopflow Light the sample is a faint grey on an alabaster chip (about `#d9d9d7`) against the white card; in Loopflow Dark about `#39393b` against `#2b2d30`.
- No new unit test: the paint is two palette roles whose contrast is already asserted; a view-inspection test would pin modifiers, not behavior.

## Constraints

- Label "Selected row" stays.
- No theme-file key changes, so existing theme files in `~/.config` keep loading.
- No weight change, stripe, border or capsule on the sample.

## Delete — do not maintain

- Nothing in this PR. `workSelectedFill` and `workSelectedText` must survive: native text selection uses them.
- Follow-up candidate, not filed: `workSelectedSecondaryText` paints nothing. Removing it changes the theme file format (`loopflow-work-selected-secondary-text` in 24 catalogue files and any exported file), so it needs its own retired-key handling like `loopflow-titlebar`.
- Follow-up candidate, not filed: rename the roles `workSelected*` → text-selection names in code and file keys; same file-format cost.

## Slices

1. `ThemeCard` paint + screenshots (the whole risk: does a whisper fill read on every card).
2. Editor labels.
3. README lines.
