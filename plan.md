# LOO-1062 — Every Ghostty theme imports

## What to build

Any file with a background and a foreground becomes a theme that applies. Where
a file's own ink cannot be read on its own fill, Loopflow moves that ink just
far enough to read, keeps the fill, and lists each change in the theme editor.
Freshly derived app roles follow the two catalogue rules imports miss today:
the focus ring reads on the selected Work row, and text reads on a selected
diff line.

Indivisible change, one PR, about 60 product lines plus tests. A working
prototype is `.lf/scratch/prototype.patch` (applies cleanly at `34ea61eb6f`).

## Measured (463 themes bundled in Ghostty.app, `.lf/scratch/measure.swift`)

| | today | prototype |
|---|---|---|
| applies | 212 | 463 |
| refused: cursor text on cursor | 196 | 0 |
| refused: selection text on selection | 93 | 0 |
| refused: default text on background | 22 | 0 |
| app-role errors from the mapping | 0 | 0 |
| focus ring under 3:1 on the selected Work row | 447 (median 1.51) | 0 (min 3.08) |
| text under 4.5:1 on a selected diff line | 51 | 4 |
| 32,768 synthetic files (mid-gray, saturated, sparse) refused | not run | 0 |

Every refusal today is one of three terminal pairs the file states itself. The
app-side mapping never fails; it was never the reason an import was refused.

Named cases from QA, as the prototype repairs them:

- GitHub Light Default: cursor text `#3C9CFF` was 1.83:1 on `#0969DA`; now `#FFFFFF` (the file's background).
- Catppuccin Latte: cursor text `#EFF1F5` 2.34:1 on `#DC8A78` → `#333547`; selection text `#4C4F69` 3.69:1 on `#ACB0BE` → `#404258`.
- Alien Blood: foreground `#637D75` 4.13:1 on `#0F1610` → `#6B847C`.

## Demo

Dev build → Settings → Appearance → **Import file…** →
`/Applications/Ghostty.app/Contents/Resources/ghostty/themes/Catppuccin Latte`.
The window recolors; under the theme name the editor reads

> Repaired: cursor-text #EFF1F5 was 2.34:1 on #DC8A78; now #333547.
> Repaired: selection-foreground #4C4F69 was 3.69:1 on #ACB0BE; now #404258.

**Apply** is enabled; after it, Catppuccin Latte is a card under Light themes ·
Yours. Select a Work row and Tab to it: the focus ring is visible on the fill.
Today the same file leaves Loopflow Light showing with a contrast notice.

## Rules

One rule for all three terminal pairs, in `ThemeFile.parse` when `complete` is
false (built-ins stay literal and must pass):

- **Fills stay, inks move.** The cursor block, the selection fill and the
  background are what a theme looks like; the glyph on them is what must read.
- An ink at 4.5:1 or better is untouched.
- Otherwise take whichever of the file's own background or foreground stands
  furthest from the fill and move it toward black or white only until it reads
  (`ThemeRGB.readable(on:dark:)`, the primitive the mapping already uses).
  Foreground on background has one candidate: itself.
- Order: foreground first, since the other two draw on it.

Cursor when the file states none: the derived `accentInk` with the background
as its text, as the catalogue does (`cursor-color: ink`, `cursor-text: bg` in
`theme_catalogue.py`). Set after `loopflow-` overrides so a stated
`loopflow-accent-ink` carries. The idea is Rex's; nothing else of Rex is used.
All 463 bundled files state a cursor, so this reaches hand-written sparse files only.

App roles in `GhosttyThemeMapping.palette`:

- **Selected Work row**: a step of the stage toward the text end, the largest
  of 18%…7% where `accentInk` holds 3.05:1 on it and it holds 1.25:1 against
  the surface. Those are the catalogue's two bars. Replaces the accent-tinted
  fill pushed to 3:1 against surfaces, which hides the ring (median 1.51:1).
- **Text** also reads on the stage under focus at 24%, the selected diff line
  in `ChatTurnDiffCard`. `accentInk` moves above `text` to allow it.

## Data structures and functions

No new type. `ThemeFile.diagnostics: [String]` is already "what the import did"
(`Supplied:`, `Derived:`, `Line N: omitted…`); `Repaired:` lines join it.

```swift
// ThemeFile.parse, after the terminal palette is assembled, when !complete
func repair(_ key: String, _ ink: WritableKeyPath<TerminalPalette, ThemeRGB>,
            on base: ThemeRGB, from candidates: [ThemeRGB])
```

`readabilityErrors` is unchanged and stays the gate for built-ins, editor
drafts and `selectTheme`. A file without `loopflow-` keys now passes it by
construction; a stated `loopflow-` role is still taken literally and gated.
The new focus and diff-line rules are **not** added to the gate: personal
files saved from earlier imports are complete, state the old fill, and would
stop applying.

`ThemeEditor`: the diagnostics list moves from below the color groups to
directly under the theme name, so the repairs are on screen when the import opens.

## Constraints

- Repairs are in memory until Apply writes the complete file; reading that file
  again repairs nothing.
- ANSI colors are never repaired (`weakDimTextKeepsTheThemeAsImported`).
- A cursor or selection fill the file made invisible against its own background
  stays as authored (40 cursors under 3:1, 62 selection fills under 1.25:1,
  Everblush's at 1.00). Ghostty draws them the same way.
- Saved personal themes do not move: their roles are stated in the file.
- No Rex files, values or code.

## Delete — do not maintain

- The accent-tinted `selectedFill` (`background.mixed(with: seed, 0.16).readable(on: surfaces, ratio: 3)`).
- `#expect(first.workSelectedFill != second.workSelectedFill)` in
  `ghosttyMappingUsesAnsiAndSelectionBeyondBackgroundAndForeground`: the fill no
  longer follows ANSI 4. The rest of that test survives.
- The `cursor-color ?? foreground` fallback.
- Must survive: `complete: true` parsing byte for byte; `ThemeFile.text` round-trip of all 24.

## Verify

```bash
swift test --package-path swift --filter ThemeTests
```

New cases, all offline:

- GitHub Light Default and Catppuccin Latte (colors inline) parse with empty
  `readabilityErrors`, unchanged cursor and selection fills, and the `Repaired:` lines above.
- `importTheme` on such a file leaves `canApply` true and `notice` nil; after
  `apply()` the saved file reads `complete: true` and passes.
- The synthetic sweep: every file with a background and a foreground has empty `readabilityErrors`.
- For built-ins and a spread of derived palettes: `accentInk` ≥ 3:1 on `workSelectedFill`.
- A sparse file's cursor equals its `accentInk`.

By hand, per Visual Intent: screenshots of the editor after import in Loopflow
Dark, Loopflow Light and Terracotta. To repeat the table:
`swiftc -O main.swift` over the four token files, as `measure.swift` notes.

## Slices

1. Terminal ink repair and its `Repaired:` lines; the two named files and the sweep as tests.
2. Selected Work row and diff-line text rules in the mapping.
3. Accent cursor for files that state none.
4. Diagnostics under the name in `ThemeEditor`; `Themes/README.md` gains the repair rule.

## Visual Intent

- **Chrome budget.** None added. One existing block of meta text moves up inside the theme editor.
- **Hierarchy.** Theme name, then what the import changed, then the color groups. Errors that block Apply stay beside the Apply button.
- **Surfaces and themes.** Existing `Typography.meta` text in `textSecondary`, `InlineCallout`, `SettingRow`; no new control, no chip or badge on cards. Built-ins are untouched, so the 24 render as before.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`, plus the editor captured after importing Catppuccin Latte, in Loopflow Dark, Loopflow Light and Terracotta.

## Observations outside this change

- `diff-added` / `diff-removed` exist nowhere. Diff lines paint `successTone` /
  `failureTone` fills in all 24 built-ins and in imports alike; the #2020 review
  left separating them as an open question. The Task brief lists them as a rule
  the catalogue follows; it does not.
- Changed words in a diff paint tone ink on that ink at 18% over the tone fill:
  3.5–3.75:1 in 22 of 24 built-ins and 434 of 463 imports. The generator checks
  a different pair (`text` on tone at 26%), which holds everywhere and is not
  what is drawn.
- Diff line tints already derive from the file's ANSI 1 and 2 and body text
  holds 5.2:1 or better on them in all 463.
- Themes in `~/.config/ghostty/themes` show as cards and are repaired on read,
  but only Import and Customize open the editor where repairs are listed.

Placement: stays in the apps Wave, on the `desktop` flow.
