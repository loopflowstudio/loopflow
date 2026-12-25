# Bundled themes

`Catalogue/` holds 24 fixed built-ins: 12 families, each a light and a dark
theme. **Loopflow Light** is the original cream/burgundy; **Loopflow Dark**
pairs blue-grey surfaces with burgundy accents and rose headings and links. The
other eleven families (Arcade, Contrast, Fig, Fjord, Folio, Graphite, Moss,
Signal, Sorbet, Tannin, Terracotta) are Loopflow's own, written by
`scripts/theme_catalogue.py` from a short spec each:

```bash
uv run python scripts/theme_catalogue.py           # rewrite the 22 generated files and the prototype's table
uv run python scripts/theme_catalogue.py --check   # what a fresh run would change
```

Change a generated theme by editing its spec and rerunning; never edit its file.
A family's themes start with its name, which is how Choose Theme orders them.

Every file is Ghostty theme syntax plus `loopflow-` app roles:

```
background = #fffcf0
foreground = #100f0f
palette = 4=#205ea6
loopflow-appearance = light
loopflow-accent = #847032
```

Built-ins must state every terminal color, ANSI 0–15, and every app role;
personal and imported theme files only need six-digit hex `background` and
`foreground` (UTF-8, up to 256 KiB; non-color keys are ignored and noted in
diagnostics).

## Importing Ghostty themes

In Desktop, open **Settings → Appearance** and click **Import file…** to load
a Ghostty theme file (for example
`/Applications/Ghostty.app/Contents/Resources/ghostty/themes/Catppuccin Latte`).
The window recolors immediately in the theme editor, with any repaired or
derived values listed directly under the theme name:

```text
Repaired: cursor-text #EFF1F5 was 2.34:1 on #DC8A78; now #333547.
Repaired: selection-foreground #4C4F69 was 3.69:1 on #ACB0BE; now #404258.
Supplied: background, cursor-color, cursor-text, foreground, selection-background, selection-foreground; 16 indexed colors; 0 app roles.
Derived: remaining app roles.
```

Clicking **Apply** writes the complete file (terminal keys, ANSI 0–15, and
`loopflow-` roles) to `~/.lf/themes/<name>` and adds its card under **Yours**.
Desktop also discovers theme files directly in `~/.lf/themes` and Ghostty's
theme folder (`~/.config/ghostty/themes`, or `$XDG_CONFIG_HOME/ghostty/themes`).
A file in `~/.lf/themes` overrides a built-in or Ghostty theme of the same name.
Selecting a discovered card applies repairs silently. Use **Import file…**
to see which colors changed.

On partial reads (**Import file…**, `~/.config/ghostty/themes`, and personal
files in `~/.lf/themes`), **fills stay and inks move**:

- Authored fills (`background`, `cursor-color`, `selection-background`) stay as
  written.
- Stated terminal inks below 4.5:1 against their fill are repaired and listed
  as `Repaired: <key> <old> was <ratio>:1 on <fill>; now <new>.` ahead of
  `Supplied:` and `Derived:`:
  - Low-contrast `foreground` moves toward white or black just far enough to
    reach 4.5:1 on `background`.
  - Low-contrast `cursor-text` or `selection-foreground` switches to whichever
    of the file's `background` or `foreground` reads better on that fill
    (nudging further only if still below 4.5:1), so the ink may flip polarity.
- Omitted cursor and selection keys derive cleanly without `Repaired:` entries:
  an omitted `cursor-color` takes the theme's `accentInk` (respecting an
  explicit `loopflow-accent-ink`), an omitted `selection-background` uses the
  repaired `foreground`, and omitted `cursor-text` or `selection-foreground`
  derive a readable ink on their fill.
- Explicit `loopflow-` app roles stay literal and remain checked by readability
  rules (an unreadable explicit `loopflow-` role disables **Apply** and explains
  why). Built-ins and complete files saved via **Apply** already meet contrast
  and re-read without repair.

## Derived app roles

Missing app roles derive once through `GhosttyThemeMapping`: ANSI 4 seeds
action/focus (`accentInk`) and low-saturation Working, 3 Waiting, 1 failure,
2 success, 5 available. Selected Work rows (`loopflow-work-selected-fill`) use
a stepped neutral mix from the stage toward the text end so the `accentInk`
focus ring stays at ≥ 3:1 contrast on the selected row while the row stays
distinct from `surface` (≥ 1.25:1). Body `text` is also checked against the
selected diff-line tint (24% `accentInk` over `stage`). On some mid-tone
themes the chosen text color still falls below 4.5:1 on that tint.

`Available` status text always renders in secondary text with no dot regardless
of `loopflow-available-ink` (which stays for the ready bell).
`loopflow-titlebar` is retired; older personal theme files that declare it still
import with a diagnostic (`Line N: loopflow-titlebar was retired; not applied.`)
and omit the key on export. Colors are seeds, never activity. Missing ANSI 0–15
colors come from the matching Loopflow preset; 16–255 default to xterm's.

Both SwiftPM and Xcode ship the catalogue offline.
