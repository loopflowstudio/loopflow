# Unify `readabilityErrors` contrast formatting

Task `e67937` (follow-up from `110103` / PR #2441 ship-review f1, choice 1a).
Wave: `flow` · Flow: `desktop` · Size: 1 indivisible pass (~80 lines across tokens, tests, snapshot scene, docs).

## Outcome & demo

Every contrast failure across terminal and app checks renders in one consistent sentence inside `ThemeEditor`'s error callout, Desktop's `ThemeChooser` warning callout, and Mobile's `MachineThemeNoticeView`:

```text
Terminal cursor text on cursor has 1.00:1 contrast; requires 4.5:1 (#DC8A78 on #DC8A78).
App warning ink on raised surface has 4.22:1 contrast; requires 4.5:1 (#966300 on #E9E9E6).
App selected row focus ring on surface has 2.99:1 contrast; requires 3:1 (#ACB2BA on #5E5E69).
App Mobile text selection on stage code well, background code well has 1.13:1 contrast; requires 1.25:1 (#E5E5E2 on #F3F3F3).
App text selection on selected diff line on stage, selected diff line on unfocused stage has 1.00:1 contrast; requires 1.2:1 (#3D3512 on #3D3512).
```

- **Headless acceptance check:**
  ```bash
  scripts/test_desktop.sh --filter 'ThemeTests|WorkPaletteTests|ThemeWorkflowTests|ThemeChoiceTests|MachineThemeAnswerTests|ThemeNoticeTests|DesignDisciplineTests|DesignRatchetTests'
  uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"
  rg '3\.0:1|is [0-9.]+:1; requires|[Dd]efault text' swift/ DESIGN.md
  ```
  Pass criteria: all filtered suites pass (including all 24 bundled themes and Ghostty imports with zero `readabilityErrors`), `rg` exits 1 (zero matches), and `desktop-settings-theme-editor-errors-window-*.png` renders a `Terminal cursor text on cursor has 1.00:1 contrast; requires 4.5:1 (…)` line directly above `App …` lines in the same template without clipping Cancel/Apply.
- **Interactive demo:** Settings → Appearance → Customize, open **Terminal** and set **Cursor text** equal to **Cursor**, and **Removed** equal to **Body**. The failure callout shows terminal and app failures in one template with floored measured ratios, the terminal line reading `Terminal cursor text on cursor …` so both fields it names are the ones just edited, and **Apply** stays disabled.

## Passes

Pass 1 complete in `c43112d914` (docs in `a4c00ea59c`). Both validators and repairs share ratio formatting. Button errors name their editor grounds. The 960×620 mixed failure scene clipped Cancel and Apply at 16 pt spacing, so ThemeEditor now uses 12 pt. Both buttons fit in Dark, Light and Terracotta.

## Visual Intent

- **Chrome budget.** Zero chrome added or removed. `SettingsWindow` keeps its existing `.desk` sidebar and framed `.stage` `Pane`; the mixed errors use the existing `InlineCallout` and `ThemeEditor` uses `Spacing.md`.
- **Hierarchy.** `"Theme cannot be applied"` (`Atkinson` body sentence in failure ink) stays dominant; selectable `Spline Sans Mono` error lines recede underneath. Adding `has X.XX:1 contrast;` lengthens each app line by ~13 characters and the snapshot scene adds one terminal line above the app lines — verify the callout wraps cleanly inside the `960×620` Settings window without clipping or pushing Cancel/Apply off screen.
- **Surfaces and themes.** Reuses `InlineCallout(tone: .failure)` (and `.warning` in `ThemeNotice`) with `Typography.mono`; no new primitive, token, fill, or status color. All 24 bundled themes continue to pass with zero errors.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"` and inspect `desktop-settings-theme-editor-errors-window-*.png` (and `desktop-theme-problems-window-*.png` for regression check) directly across all three themes before publishing.

## Review targets

- Every contrast line from `ThemeDefinition.readabilityErrors` matches `^(Terminal|App) .+ on .+ has \d+\.\d\d:1 contrast; requires [\d.]+:1 \(#[0-9A-F]{6} on #[0-9A-F]{6}\)\.$`; the only other lines are `Terminal palette requires 256 indexed colors.` and `App paint opacity must be between 0 and 1.`. Assert the regex over a deliberately broken theme in `WorkPaletteTests`.
- The three terminal subjects are exactly `Terminal foreground on background`, `Terminal selection text on selection`, `Terminal cursor text on cursor`, each naming two `ThemeEditor` Terminal field labels.
- `rg 'String\(format: "[^"]*%\.2f' swift/LoopflowDesign/Tokens` matches only inside `ThemeRGB.ratioText(on:)`: one place decides how a ratio is displayed.
- No failing or repaired line prints a ratio equal to its threshold (`#ACB2BA` on `#5E5E69` → `2.99:1`, `#76767F` on `#FFFFFF` → `4.49:1`).

## Deferred findings

For `ship-review`; none blocks this outcome.

- **App subjects do not use editor field labels (separate outcome, ~15 label strings + `WorkPaletteTests`/`ThemeTests`/README).** `App text on …` is the field **Body**, `error ink` is **Error**, `action text` and `focus ring` are both **Action text and focus**, `added word` derives from **Added**. After this work the terminal lines name their fields exactly and the app lines still need translating. Renaming them rewrites the wording #2438 and #2441 just settled, so it is its own Task.
- **Three vocabularies for the terminal inks (note).** Repair diagnostics say `cursor-text` (file key), errors say `cursor text on cursor` (editor label). Kept deliberately: a repair describes an imported file, an error describes the editor draft.
- **`4.5` is still spelled in four places (note).** `contrastError`'s default, `ThemeFile.ink`'s keep-or-repair gate, `ThemeRGB.readable(ratio:)`, and the bare `4.5` in three `textSelectionContrasts` rows. They agree today and nothing in this work moves a threshold; name the constant only when one of them changes.
- **Mobile is verified by test, not by picture (note).** `MachineThemeNoticeView` renders `problem.detail` verbatim and `MachineThemeTests` asserts it, but no Mobile snapshot shows a ~110-character mono line wrapping at phone width. Inspect one if the Mobile notice is touched.
- **`builtins` joins errors with `"; "` (note).** Sentences already end in `.`, so a broken bundled theme would crash with `….; App …`. Developer-only path; all 24 themes pass.
