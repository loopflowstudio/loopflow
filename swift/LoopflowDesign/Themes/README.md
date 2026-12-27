# Bundled themes

`Catalogue/` holds 12 light/dark pairs. Edit **Loopflow Light** (white panes
on alabaster) and **Loopflow Dark** (charcoal with rose headings) directly.
For the other 11 pairs, edit the specs in `scripts/theme_catalogue.py`.

The first command regenerates the themes, prototype table, and both CSS
files. Review pages use Loopflow Light and Dark
(`rust/loopflow-definitions/src/builtins/page/theme.css`). The website uses
Loopflow Light (`website/static/theme.css`). Run the second command to embed
the website colors in the portable architecture guide.

```bash
uv run python scripts/theme_catalogue.py
uv run --directory website python ../scripts/render_architecture_html.py
```

Add `--check` to either command to check for stale files without writing.
A family's themes start with its name, which is how Choose Theme orders them.

Every file is Ghostty theme syntax plus `loopflow-` app roles:

```
background = #fffcf0
foreground = #100f0f
palette = 4=#205ea6
loopflow-appearance = light
loopflow-accent = #847032
```

Built-ins must specify every terminal color, ANSI 0–15, and every app role.
SwiftPM and Xcode both ship the catalogue offline.

## Ghostty imports

[Desktop’s theme editor](../../../docs/surfaces.md#settings) accepts UTF-8 files up to
256 KiB. Only `background` and `foreground` are required. Use six-digit hex
RGB values. Desktop reports and ignores non-color settings. Missing ANSI
colors 0–15 come from the matching Loopflow preset and 16–255 default to xterm’s.

Desktop also reads `$LF_HOME/themes` (default `~/.lf/themes`) and
`$XDG_CONFIG_HOME/ghostty/themes` (default `~/.config/ghostty/themes`).
Both apps look for a name in personal files first, then built-ins, then
Ghostty files. They skip files they can’t parse.

Desktop preserves supplied fills and repairs terminal text below 4.5:1 contrast.
The editor lists each repair under the theme name. Catppuccin Latte includes
this cursor repair.

```text
Repaired: cursor-text #EFF1F5 was 2.34:1 on #DC8A78; now #333547.
```

- `foreground` moves toward white or black until it reads on `background`.
- Missing `cursor-color` uses the accent ink, including any explicit
  `loopflow-accent-ink`. Missing `selection-background` uses the final foreground.
- Missing or unreadable `cursor-text` and `selection-foreground` use whichever
  terminal color (background or final foreground) reads better on the fill.
  Desktop adjusts it further if needed. Only supplied colors count as repairs.

Explicit `loopflow-` colors stay as written. If they fail readability checks,
the editor explains why and disables **Apply**.

## Derived app roles

`GhosttyThemeMapping` uses ANSI 4 for action, focus, and a muted Working color,
3 for Waiting, 1 for failure, 2 for success, and 5 for Available. Available
status text uses secondary text with no dot. The ready bell uses
`loopflow-available-ink`.

If `loopflow-desk` is missing, Desktop darkens the stage color until it reaches
1.17:1 contrast or black. Loopflow Light sets `loopflow-desk` to `#f6f6f4`
for 1.08:1 contrast against white.

Selected Work rows use `loopflow-selection-fill` at `loopflow-selection-opacity`.
Native text selection and the theme preview use solid `loopflow-work-selected-fill`,
which targets 3:1 contrast with the focus ring and 1.25:1 with the surface.

Desktop derives body text against the selected diff line (24% accent ink
over the focused stage, unfocused stage, and code well), nudging midtone
backgrounds away from middle grey during import if needed so derived
themes hold 4.5:1 contrast.

Older files with `loopflow-titlebar` still import. Desktop reports the retired
key and omits it on export.

## Diff highlights

In Loopflow Light, set **Diffs → Added** to `#b8d4f0` to turn additions
blue while keeping status marks green. You can also set the fills in
`~/.lf/themes/<name>`.

```text
loopflow-diff-added = #b8d4f0
loopflow-diff-removed = #fcc1ba
```

Changed lines use 45% opacity across **Changes** and Chat turn diff cards.
Changed words keep the opaque fill on resting lines, keyboard cursor lines,
and selected lines alike. When a note covers a line, 24% `loopflow-accent-ink`
replaces the line tint and gutter line numbers and `+`/`−` markers step up
from `loopflow-text-secondary` to `loopflow-text`.

Body text (`loopflow-text`) and gutter ink (`loopflow-text-secondary`) both
need 4.5:1 contrast on `loopflow-diff-added` and `loopflow-diff-removed`.
Body text also needs 4.5:1 contrast on the selected diff line over the
focused stage, unfocused stage, and code well. If explicit `loopflow-`
colors fail either check, the theme editor names the failing pair and
disables **Apply** (and Loopflow Mobile falls back to Loopflow Light or
Loopflow Dark for that side).

For missing keys, including in older themes, Desktop tints the stage toward
muted ANSI 2 for additions or ANSI 1 for removals. It targets 1.5:1 against
the stage while preserving text contrast. Only derived app text can move.

## Loopflow Mobile

For `theme: light:Catppuccin Latte,dark:Loopflow Dark`, the Machine sends
matching files for both names in `config.theme`. Only regular UTF-8 files up
to 256 KiB qualify. The Machine skips symlinks and dotfiles.

Mobile applies the same contrast repairs as Desktop. If a name is missing
or a theme still fails readability checks, Mobile uses Loopflow Light or
Loopflow Dark for that side. Fix the file in Desktop’s **Appearance** pane.
Returning to Mobile updates the colors even if the filename stayed the same.
