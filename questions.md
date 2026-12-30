# Open assumptions (e67937 kickoff, headless)

The brief asks for "one consistent template" with the measured ratio across
`TerminalPalette.readabilityErrors` and `PaletteDefinition.readabilityErrors`
but leaves the exact wording and rounding policy open. Reversible choices
committed in `.lf/scratch/plan.md`:

1. **Sentence shape.** Chose subject-first with measured ratio, threshold, and
   trailing hex pair (`App warning ink on raised surface has 4.22:1 contrast; requires 4.5:1 (#966300 on #E9E9E6).`),
   extending the app sentence rather than moving app errors to the old terminal
   shape (`<subject>: <#HEX> on <#HEX> is X.XX:1; requires 4.5:1.`). App
   subjects can list up to 16 surfaces, so keeping numbers adjacent to the
   subject and the hex pair last reads better when wrapped.
2. **Terminal subject (revised by plan-stage concept review).** `Default text:` /
   `Selection text:` / `Cursor text:` become `Terminal foreground on background`,
   `Terminal selection text on selection`, `Terminal cursor text on cursor`.
   "One template" means the subject is `<owner> <ink> on <ground>` in both
   validators, and the ink and ground words are the `ThemeEditor` Terminal field
   labels, so the line names the two fields that fix it. `default text` matched
   no field (`Foreground`), file key (`foreground`), or doc term. Supersedes the
   kickoff choice `Terminal default text`; revert by editing three tuples.
3. **Flooring measured ratios (`ratioText`).** Rounded down to two decimals so a
   failing line never prints its own threshold. Probed on the real README focus
   ring example `#ACB2BA` on `#5E5E69`: exact contrast is `2.996439`, which
   prints `2.99:1; requires 3:1` under flooring instead of a self-contradictory
   `3.00:1; requires 3:1`. Also applied `ratioText` to `ThemeFile`'s `Repaired:`
   diagnostic (`1.83` → `1.82`, `2.34` → `2.33`). Concept review keeps this: the
   repair gate is also `< 4.5`, so `%.2f` could print `Repaired: … was 4.50:1`
   under a README that says repairs happen below 4.5:1.
4. **Compact thresholds (`%g`).** `3.0:1` becomes `3:1`, matching every doc and
   avoiding trailing-zero noise alongside `4.5:1`, `1.25:1`, and `1.2:1`.
5. **Snapshot scene coverage.** `.themeEditorErrors` also sets
   `terminal.cursorText = terminal.cursor` so the rendered screenshot proves
   terminal and app errors align in one callout.
6. **Formatter shape (compress).** Use `ThemeRGB.ratioText(_:)` on the
   measured ratio. Both validation and repair already need that number to
   decide whether to report it. Formatting it directly saves a second contrast
   calculation.
7. **Button grounds (implementation).** Keep the three checks separate and
   name Button, Button hover and Button pressed as in ThemeEditor. This
   satisfies the shared subject shape without changing the grouping or
   order of failures or renaming unrelated app roles.
8. **Editor spacing.** The original snapshot clipped both buttons after the
   extra terminal error. Use Spacing.md throughout the editor to avoid
   shifting controls when validation changes. Retain the full mixed failure
   case, type size and 960×620 window.
9. **Mixed error test (compress).** Match all seven messages in order. This
   replaces the format regex and separate count with a check that also catches
   swapped button states or wrong ratios.
