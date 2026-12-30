# One contrast error sentence for terminal and app checks

Task e67937. Indivisible change, one PR, about 80 lines including tests and docs.
Wave: flow (already placed).

## Observations

- `ThemeDefinition.readabilityErrors` concatenates two validators, and
  `ThemeEditor` joins the result into one `InlineCallout(machine:)` block. The
  same list reaches `ThemeNotice` (`.unreadable` detail) in Choose Theme.
- The two validators write different sentences:
  - `TerminalPalette` (`Tokens/ThemeDefinition.swift:76`):
    `Default text: #1E1E1E on #1E1E1E is 1.00:1; requires 4.5:1.`
  - `PaletteDefinition` (`Tokens/BrandColors.swift:243`):
    `App warning ink on raised surface requires 4.5:1 contrast (#966300 on #E9E9E6).`
- The app sentence omits the measured ratio, so the README has to say
  "drops to 4.23:1" in prose beside each example.
- The app sentence interpolates a `Double`, so the 3:1 threshold prints as
  `3.0:1` while every doc says `3:1`.
- `%.2f` rounds. A measured 4.496 prints `is 4.50:1; requires 4.5:1`, which
  contradicts its own verdict. The repair diagnostic in `ThemeFile.swift:163`
  (`was 4.13:1 on …`) rounds the same way.
- Nothing outside Swift matches these strings (`scripts/`, `rust/`, `docs/`,
  `python/` all clean).
- The `themeEditorErrors` snapshot scene breaks only `diffRemoved`, so no
  rendered screenshot shows a terminal error beside app errors.

## What to build

One sentence for every contrast failure, with the subject first, the measured
ratio next, the threshold after, and the two colors last:

```text
Terminal cursor text has 1.00:1 contrast; requires 4.5:1 (#DC8A78 on #DC8A78).
App warning ink on raised surface has 4.23:1 contrast; requires 4.5:1 (#966300 on #E9E9E6).
App selected row focus ring on surface has 2.71:1 contrast; requires 3:1 (#ACB2BA on #5E5E69).
App text selection on desk, stage, unfocused stage has 1.00:1 contrast; requires 1.25:1 (#000000 on #000000).
```

(Measured values above other than 4.23 and 1.00 are illustrative.)

Terminal subjects gain the `Terminal` prefix and lowercase role
(`Terminal default text`, `Terminal selection text`, `Terminal cursor text`),
matching `App …` and the existing `Terminal palette requires 256 indexed colors.`

The two non-contrast errors keep their wording:
`Terminal palette requires 256 indexed colors.` and
`App paint opacity must be between 0 and 1.`

## Data structures and key functions

No new type. Consumers only want strings, so the shared piece is one function
on the ink, in `Tokens/ThemeDefinition.swift` next to `contrast(_:)`:

```swift
extension ThemeRGB {
    /// nil when this ink reads on `base`.
    func contrastError(_ subject: String, on base: ThemeRGB, requires minimum: Double = 4.5) -> String?

    /// Two decimals, rounded down, so a failing ratio never prints as its threshold.
    static func ratioText(_ ratio: Double) -> String
}
```

- `contrastError` returns
  `"\(subject) has \(ratioText(measured)):1 contrast; requires \(minimum, %g):1 (\(css) on \(base.css))."`
- `%g` prints thresholds as `4.5`, `3`, `1.25`, `1.2`.
- `ratioText` floors: `(ratio * 100).rounded(.down) / 100` with `%.2f`. Every
  threshold has at most two decimals, so floored display is always strictly
  below it.
- `TerminalPalette.readabilityErrors` becomes a `compactMap` over
  `ink.contrastError("Terminal \(role)", on: base)`.
- `PaletteDefinition.readabilityErrors`' inner `check` appends
  `ink.contrastError("App \(label)", on: base, requires: ratio)`.
- `ThemeFile`'s repair diagnostic keeps its sentence but takes its number from
  `ratioText`, so the three places that print a measured ratio agree.

## Constraints

- Thresholds, grouping by blended color, ordering, and the Apply gate do not
  change. Only wording changes.
- All 24 built-ins and the Ghostty import corpus still produce zero errors.

## Delete — do not maintain

- The `String(format: "%@: %@ on %@ is %.2f:1; requires 4.5:1.", …)` in
  `TerminalPalette` and the interpolated sentence in `PaletteDefinition.check`.
- Every `3.0:1` expectation (`WorkPaletteTests`, `ThemeTests:905`, README).
- `ThemeTests:743` `hasPrefix("Default text:")`.
- README prose that restates a ratio the example line now carries
  ("drops to 4.23:1", "to 4.32:1", "only 1.14:1", "to 3.05:1"). Keep the
  passing-side numbers (7.38:1, 1.26:1); the error cannot say those.

Survives: `NamedGround` merging, `textSelectionContrasts`, both non-contrast
error strings.

## Slices (one PR)

1. `contrastError` + `ratioText`; switch both validators and the repair
   diagnostic.
2. Tests. `WorkPaletteTests` builds expectations through one local helper that
   computes the measured ratio from the same inks, and pins at least one fully
   literal string per threshold (4.5, 3, 1.25, 1.2) so the helper cannot hide a
   template drift. Add one case where the true ratio is within 0.005 below the
   threshold and assert the printed ratio is below it. `ThemeTests` updates its
   literals and `contains` fragments (`requires 1.25:1` still matches; lines
   that match `word requires 4.5:1` need the new middle). Repair-diagnostic
   literals (`1.83`, `4.13`, `2.34`, `3.69`, `1.00`) may each drop 0.01 under
   flooring; update to what runs.
3. Snapshot scene: `themeEditorErrors` also sets
   `terminal.cursorText = terminal.cursor`, so the callout shows one terminal
   line above the app lines.
4. Docs: README example blocks (lines 67, 121, 134, 172, 233) and the
   "Each contrast check…" paragraph state the sentence once; `DESIGN.md:111`
   says each error names the ink, the surfaces, the measured ratio, and the
   threshold.

## Verify

```bash
uv run python scripts/test.py --swift          # or the focused ThemeTests / WorkPaletteTests / ThemeChoiceTests / MachineThemeAnswerTests / ThemeNoticeTests filter
uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"
```

Expected: suites pass; `grep -rn '3\.0:1\|is [0-9.]*:1; requires' swift` returns
nothing; `desktop-settings-theme-editor-errors-window-*.png` shows a
`Terminal cursor text has 1.00:1 contrast; requires 4.5:1 (…)` line directly
above `App …` lines in the same shape.

Demo: Settings → Appearance → Customize, set **Cursor text** equal to
**Cursor** and **Removed word** equal to **Body**. The callout lists terminal
and app failures in one sentence shape, each with its measured ratio, and
**Apply** stays disabled.

## Visual Intent

- **Chrome budget.** No chrome added or removed. The change is text inside the
  existing `InlineCallout` machine block.
- **Hierarchy.** "Theme cannot be applied" still dominates; mono error lines
  recede beneath it. Each app line grows about 13 characters, so the
  16-surface selected-text line wraps one row further. Check it stays inside
  the 960×620 settings window without pushing Cancel/Apply off screen.
- **Surfaces and themes.** Reuses `InlineCallout(tone: .failure)` and
  `Typography.mono`; no new primitive, fill, or status color.
- **Visual verification.** Inspect
  `desktop-settings-theme-editor-errors-window-*.png` and
  `desktop-theme-problems-window-*.png` in Loopflow Dark, Loopflow Light, and
  Terracotta.
