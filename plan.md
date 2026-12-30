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

## Noun inventory

**Third-patch check (`e82044` #2438 → `110103` #2441 → `e67937`):**
The prior two PRs unified surface naming and `NamedGround.mergedByColor()` across all app checks. Users interact with theme contrast in three workflows: (1) live editing in `ThemeEditor`, (2) seeing broken saved themes in Desktop/Mobile `ThemeNotice`, and (3) inspecting Ghostty import repairs in `ThemeFile.diagnostics`. Every consumer only needs `[String]` (checks `.isEmpty` or joins lines); a structured `ContrastError` wrapper would add a type nobody queries. Putting one formatter directly on `ThemeRGB` (where `contrast(_:)` lives) closes the last divergence across all three contrast-reporting sites (`TerminalPalette`, `PaletteDefinition`, `ThemeFile`) with no fourth patch left behind.

| Noun | Disposition | Notes |
|---|---|---|
| `ThemeRGB.contrast(_:)` | survives | Canonical WCAG contrast calculation shared by every check. |
| `ThemeRGB.contrastError(_:on:requires:)` | survives (new, `internal`) | Single contrast-failure formatter used by both `TerminalPalette` and `PaletteDefinition`. |
| `ThemeRGB.ratioText(on:)` | survives (new, `internal`) | The displayed ratio of this ink on a base (`4.22:1`), floored to 2 decimals so a failing check or repair never prints its own threshold. Instance method: every caller already holds the ink and base, so no formatter takes a bare `Double`. |
| `TerminalPalette` `String(format: "%@: %@ on %@ is %.2f:1; requires 4.5:1.", …)` | deleted | Replaced by `ink.contrastError("Terminal \(role)", on: base)`, where `role` names ink and ground. |
| Terminal subject `Default text` / `Selection text` / `Cursor text` | collapsed | Becomes `foreground on background`, `selection text on selection`, `cursor text on cursor`: the `ThemeEditor` Terminal field labels, in the app lines' `<ink> on <ground>` shape. `default text` named no field, file key, or doc term. |
| `PaletteDefinition.readabilityErrors` inline `"App \(label) requires \(ratio):1 contrast ..."` | deleted | Replaced by `ink.contrastError("App \(label)", on: base, requires: ratio)`. |
| `ThemeFile` repair `%.2f:1` formatting | collapsed | Collapsed into `stated.ratioText(on: fill)` while keeping the `Repaired: …` sentence (same fact, past tense, file-key vocabulary because it describes an imported file). |
| `NamedGround` & `mergedByColor()` | survives | Deduplicates surfaces sharing a blended RGB onto one line. |
| `PaletteDefinition.textSelectionContrasts` | survives | Supplies Desktop/Mobile text-selection pairs and thresholds (`1.25`, `1.2`, `4.5`). |
| `ThemeDefinition.readabilityErrors` | survives | Concatenates `terminal.readabilityErrors + palette.definition.readabilityErrors`. |
| Non-contrast errors (`256 indexed colors`, `paint opacity`) | survives | Unchanged wording; not contrast ratios. |
| `ThemeNotice` / `ThemeChoice.Problem.unreadable` | survives | Passes `[String]` through untouched to Desktop and Mobile callouts. |
| Structured `ContrastError` DTO/struct | deleted (not introduced) | No consumer parses error fields; string output is the contract. |

Migration-only pieces: none (no storage, schema, or wire DTO changes).

## Source of truth & affected surfaces

- **Canonical implementation (`swift/LoopflowDesign/Tokens/ThemeDefinition.swift`):**
  ```swift
  extension ThemeRGB {
      /// This ink's contrast on `base` as shown to people: two decimals rounded down, so a
      /// failing ratio never prints as its threshold.
      func ratioText(on base: Self) -> String {
          String(format: "%.2f:1", (contrast(base) * 100).rounded(.down) / 100)
      }

      /// nil when this ink meets `minimum` contrast on `base`. `subject` is "<owner> <ink> on <ground>".
      func contrastError(_ subject: String, on base: Self, requires minimum: Double = 4.5) -> String? {
          guard contrast(base) < minimum else { return nil }
          return "\(subject) has \(ratioText(on: base)) contrast; requires \(String(format: "%g", minimum)):1 (\(css) on \(base.css))."
      }
  }
  ```
- **Callers & consumers (verified across Swift, Rust, Python, scripts, docs):**
  - `TerminalPalette.readabilityErrors` (`Tokens/ThemeDefinition.swift`): `compactMap` over `("foreground on background", foreground, background)`, `("selection text on selection", selectionForeground, selectionBackground)`, `("cursor text on cursor", cursorText, cursor)` using `ink.contrastError("Terminal \(role)", on: base)`.
  - `PaletteDefinition.readabilityErrors` (`Tokens/BrandColors.swift`): inner `check` delegates to `ink.contrastError("App \(label)", on: base, requires: ratio)`.
  - `ThemeFile.parse` (`Tokens/ThemeFile.swift:163`): repair diagnostic uses `stated.ratioText(on: fill)` (`Repaired: \(key) \(stated.css) was \(stated.ratioText(on: fill)) on \(fill.css); now \(result.css).`).
  - `AppearanceStore.draftErrors` / `canApply` / `ThemeEditor` (`swift/LoopflowMac/`): consumes `readabilityErrors` verbatim; empty list means readable (Apply enabled), non-empty list renders `InlineCallout("Theme cannot be applied", machine: errors.joined(separator: "\n"), tone: .failure)` and disables Apply.
  - `ThemeChoice` → `ThemeNotice` → `ThemeChooser` (Desktop) & `MachineThemeNoticeView` (Mobile): consumes `ThemeDefinition.readabilityErrors` verbatim into `Problem.unreadable(name, errors)` with `detail = errors.joined(separator: "\n")`.
  - `ThemeDefinition.builtins`: fails fast at startup if any of the 24 bundled themes has non-empty `diagnostics + readabilityErrors`.
  - Outside `swift/`: zero matches in `rust/`, `python/`, `scripts/`, `docs/`.

## Boundaries & security

- **Rounding & IEEE-754 boundary (probed):** For all four thresholds (`4.5`, `3`, `1.25`, `1.2`), `floor(nextafter(threshold, 0) * 100)` yields `449`, `299`, `124`, `119` — strictly below the threshold. `String(format: "%.2f", ...)` and `String(format: "%g", ...)` use POSIX locale (`locale: nil`) in Foundation, so decimal `.` is locale-independent and thresholds print as `4.5`, `3`, `1.25`, `1.2` (never `3.0`).
- **Real-world boundary verified by probe:** `#ACB2BA` on `#5E5E69` (existing README + `ThemeTests` focus-ring case) has exact contrast `2.996439`, which would print `3.00:1; requires 3:1` under `%.2f` rounding and prints `2.99:1; requires 3:1` under flooring. `#76767F` on `#FFFFFF` has exact contrast `4.498575` (`4.49:1; requires 4.5:1`).
- **Latency / scale:** Zero extra allocations on passing checks (`guard contrast(base) < minimum else { return nil }`). No change to `LoopflowDesign` public API surface (`contrastError` and `ratioText` are `internal`).
- **Security:** Pure deterministic RGB formatting in `LoopflowDesign`; no auth, secrets, network, filesystem, or untrusted input handling changes. `lf security-review` not needed.

## What goes

Delete in the same pass:
- `TerminalPalette.readabilityErrors`'s old `String(format: "%@: %@ on %@ is %.2f:1; requires 4.5:1.", ...)` format string (`Tokens/ThemeDefinition.swift:81`).
- `PaletteDefinition.readabilityErrors`'s old `"App \(label) requires \(ratio):1 contrast (\(ink.css) on \(base.css))."` interpolation (`Tokens/BrandColors.swift:247`).
- Every `3.0:1` expectation in `WorkPaletteTests.swift`, `ThemeTests.swift:905`, and `swift/LoopflowDesign/Themes/README.md:121`.
- `ThemeTests.swift:743` `hasPrefix("Default text:")` (becomes `hasPrefix("Terminal foreground on background has 1.00:1 contrast")`).
- The `Default text` / `Selection text` / `Cursor text` subject tuples in `TerminalPalette.readabilityErrors`; no `default text` wording survives anywhere.
- Redundant failing-side prose ratios in `swift/LoopflowDesign/Themes/README.md` (`"drops to 4.23:1"`, `"to 4.32:1"`, `"only 1.14:1"`, `"to 3.05:1"`), since the example block directly below each paragraph now prints the exact floored ratio (`4.22:1`, `4.31:1`, `1.13:1`, `3.04:1`). Keep passing-side prose ratios (`1.26:1`, `7.38:1`).
- Outdated `2.34:1` in `README.md:51` and `1.83:1` / `2.34:1` in `ThemeTests.swift:793,829` (probed exact values `1.827486` → `1.82:1`, `2.336025` → `2.33:1`).

Exclusions (out of scope):
- Threshold values, `NamedGround` grouping/order, derived palette colors, and the Apply gate do not change.
- Non-contrast error sentences (`Terminal palette requires 256 indexed colors.`, `App paint opacity must be between 0 and 1.`) do not change.
- `ThemeNotice` / `ThemeChoice.Problem` sentences and fixes do not change.

## Passes

**Pass 1 (single cohesive pass):**
1. **Formatter & validators:** Add `internal` `ThemeRGB.ratioText(on:)` and `ThemeRGB.contrastError(_:on:requires:)` in `swift/LoopflowDesign/Tokens/ThemeDefinition.swift`. Switch `TerminalPalette.readabilityErrors`, `PaletteDefinition.readabilityErrors` (`Tokens/BrandColors.swift`), and `ThemeFile.parse`'s repair diagnostic (`Tokens/ThemeFile.swift`) to use them.
2. **Tests:**
   - `swift/LoopflowTests/WorkPaletteTests.swift`: update contrast error expectations using a small local helper built from `ink.ratioText(on: base)` while pinning at least one full literal string per threshold (`4.5`, `3`, `1.25`, `1.2`), plus terminal error coverage pinned as full literals (`Terminal foreground on background …`, `Terminal selection text on selection …`, `Terminal cursor text on cursor …`) and boundary-flooring assertions (`#76767F` on `#FFFFFF` → `4.49:1; requires 4.5:1`, `#ACB2BA` on `#5E5E69` → `2.99:1; requires 3:1`).
   - `swift/LoopflowTests/ThemeTests.swift`: update error literals and substring assertions (`258, 267–269, 708, 713–718, 728, 743, 905`) and repair diagnostic literals (`793` → `1.82:1`, `829` → `2.33:1`; `805` `4.13:1`, `830` `3.69:1`, `871` `1.00:1` remain unchanged).
3. **Snapshot scene:** In `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` (`.themeEditorErrors`), also set `terminal.cursorText = terminal.cursor` inside `appearance.editTheme { palette, terminal in ... }` so `desktop-settings-theme-editor-errors-window-*.png` renders a terminal contrast line directly above the app contrast lines.
4. **Docs:**
   - `swift/LoopflowDesign/Themes/README.md`: update all six example blocks (lines `51`, `67`, `121`, `134`, `172`, `233`) with the exact floored ratios (`2.33`, `4.22`, `2.99`, `4.31`, `1.13`, `3.04`), trim redundant failing-side prose ratios, and state the unified terminal/app template in the "Each contrast check…" paragraph.
   - `DESIGN.md:111`: note that every contrast error (terminal and app) names its owner, the failing ink or selection, the ground it sits on (app lines list every surface sharing a final color), the measured ratio, and the required threshold.
5. **Verify:** Run the focused Desktop Swift test suites + `DesignDisciplineTests|DesignRatchetTests`, render screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, inspect the PNGs directly, and run the grep check for retired wording.

## Visual Intent

- **Chrome budget.** Zero chrome added or removed. `SettingsWindow` keeps its existing `.desk` sidebar and framed `.stage` `Pane`; only the verbatim `machine:` text inside `ThemeEditor`'s existing `InlineCallout` changes.
- **Hierarchy.** `"Theme cannot be applied"` (`Atkinson` body sentence in failure ink) stays dominant; selectable `Spline Sans Mono` error lines recede underneath. Adding `has X.XX:1 contrast;` lengthens each app line by ~13 characters and the snapshot scene adds one terminal line above the app lines — verify the callout wraps cleanly inside the `960×620` Settings window without clipping or pushing Cancel/Apply off screen.
- **Surfaces and themes.** Reuses `InlineCallout(tone: .failure)` (and `.warning` in `ThemeNotice`) with `Typography.mono`; no new primitive, token, fill, or status color. All 24 bundled themes continue to pass with zero errors.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"` and inspect `desktop-settings-theme-editor-errors-window-*.png` (and `desktop-theme-problems-window-*.png` for regression check) directly across all three themes before publishing.

## Review targets

Set by the plan-stage concept review (no code yet). Each is checkable once pass 1 lands.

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

## Docs written

Edited in place before implementation:
- `swift/LoopflowDesign/Themes/README.md`
- `DESIGN.md`

### Open question from `write-docs`

- **`button text` / `hover button text` / `pressed button text` vs. the `<owner> <ink> on <ground>` review target (`Tokens/BrandColors.swift:274-276`):** Those three accent-button checks currently pass labels without ` on <ground>` (`App button text has …`, `App hover button text has …`, `App pressed button text has …`), which do not match the review-target regex `^(Terminal|App) .+ on .+ has \d+\.\d\d:1 contrast; requires [\d.]+:1 \(#[0-9A-F]{6} on #[0-9A-F]{6}\)\.$`. Should `implement` keep those three labels unchanged (matching the deferred scope not to rename existing app subjects) and relax the regex to `^(Terminal|App) .+ has …`, or rename them to include ` on <ground>` (e.g., `button text on accent`)?
