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

Built-ins must specify every terminal color, ANSI 0–15, and every app role.
SwiftPM and Xcode both ship the catalogue offline.

## Ghostty imports

[Desktop’s theme editor](../../../docs/surfaces.md#settings) accepts UTF-8 files up to
256 KiB. Only `background` and `foreground` are required. Use six-digit hex
RGB values. Desktop reports and ignores non-color settings. Missing ANSI
colors 0–15 come from the matching Loopflow preset and 16–255 default to xterm’s.

Desktop also reads `~/.lf/themes` and `$XDG_CONFIG_HOME/ghostty/themes`
(default `~/.config/ghostty/themes`). Personal files take precedence over
built-ins, which take precedence over Ghostty files with the same name.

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
3 for Waiting, 1 for failure and removed diffs, 2 for success and added diffs,
and 5 for Available. Available status text uses secondary text with no dot. The
ready bell uses `loopflow-available-ink`.

Selected Work rows mix the stage toward white or black, targeting 3:1 contrast
with the focus ring and 1.25:1 with the surrounding surface. Body text also
accounts for the selected diff line (24% accent ink over the stage). Some
midtone themes still fall below 4.5:1 on that tint.

Older files with `loopflow-titlebar` still import. Desktop reports the retired
key and omits it on export.

## Diff highlights

`loopflow-diff-added` and `loopflow-diff-removed` are opaque fills behind
changed words in diffs, separate from `loopflow-success-*` and
`loopflow-failure-*`. Changed lines paint a 45% wash of the same fill, diff
text stays in `loopflow-text`, and `+`/`−` markers (plus diff-card line
numbers) use `loopflow-text-secondary`.

To tint added diffs blue in a personal theme without changing green status
marks, set `loopflow-diff-added` in `~/.lf/themes/<name>` (or under **Diffs**
in Desktop’s theme editor):

```text
loopflow-diff-added = #b8d4f0
loopflow-diff-removed = #fcc1ba
```

Added words highlight in `#b8d4f0`, added lines take a 45% wash of it, and
success status marks stay in `loopflow-success-*`. Both `loopflow-text` and
`loopflow-text-secondary` must hold at least 4.5:1 contrast on each diff fill;
otherwise the editor reports `App diff text requires 4.5:1 contrast` and
disables **Apply**.

When a file omits either key (including Ghostty imports and older personal
themes), Desktop derives it from ANSI 2 (`diff-added`) or ANSI 1
(`diff-removed`), walking from the stage toward a muted seed up to 1.5:1
contrast against the stage while keeping `loopflow-text` and
`loopflow-text-secondary` at 4.5:1 or higher. Ghostty imports may adjust
derived app text to make room for the fills; explicit `loopflow-text` and
`loopflow-text-secondary` values stay as written.
