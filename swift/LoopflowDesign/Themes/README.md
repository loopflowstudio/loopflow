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

Selected rows and the Choose Theme **Selected row** preview use `loopflow-text`
over `loopflow-selection-fill` at `loopflow-selection-opacity`. The tint defaults
to `loopflow-text` at 12% opacity in dark themes and 13% in light themes.
Edit both under **Selection → Row selection tint** and **Row selection opacity**.

Set **Selection → Text selection fill** for Desktop and Loopflow Mobile
inputs. **Selected text** controls the glyph color on Desktop. You can
also edit `~/.lf/themes/<name>` directly.

```text
loopflow-text-selection-fill = #dce7f2
loopflow-text-selection-ink = #171615
```

A selection takes the theme of the ground the text sits on:

- **Desktop** paints solid `loopflow-text-selection-fill` (`#dce7f2`) with
  `loopflow-text-selection-ink` (`#171615`) glyphs. It applies the current
  theme, including live drafts, when the selection changes; after switching
  themes, reselect the text to see the new colors. Inactive windows use macOS
  gray, and terminal cells use `selection-background` and
  `selection-foreground`.
- **Loopflow Mobile** solves an opaque UIKit tint (`textSelectionTint`) from
  `loopflow-text-selection-fill` over the input’s base color (usually
  `loopflow-surface`, the stage for the Chat composer). UIKit draws highlights
  at 20% opacity in light appearance and 35% in dark. For example, `#5087be`
  at 20% over `#ffffff` gives the requested `#dce7f2`. Fills outside UIKit’s
  reachable highlight range clamp per channel to the nearest reachable color.
  Because UIKit draws highlights, carets, and drag handles from one tint and
  does not repaint selected glyphs, the caret and handles share the solved
  tint while selected text keeps its own color.
- **Review pages** use Loopflow Light or Loopflow Dark according to the
  document’s appearance. `scripts/theme_catalogue.py` emits `--lf-text-selection-fill`
  (a translucent `rgba` of `loopflow-text-selection-ink` solved over
  `loopflow-surface` so selections remain visible over code wells, diff rows,
  and note highlights) and `--lf-text-selection-ink` for `::selection` in
  browsers and Desktop. Repositories can override both properties in
  `.lf/theme.css`. On Mobile, `WKWebView` ignores CSS `::selection`, so Review
  pages derive their tint from the built-in page background and selection fill.
  WebKit uses 20% opacity in both appearances. Loopflow Dark uses extended
  sRGB components above white to reach its selection fill at that opacity.

Selected text needs 4.5:1 contrast on its fill (7:1 in the bundled Contrast
themes). Derived fills target at least 1.25:1 against `loopflow-surface`.

### Retired and renamed keys

On launch, Desktop renames these keys in `~/.lf/themes` to keep custom colors.
In `~/.config/ghostty/themes`, make the same edits by hand.

- `loopflow-work-selected-fill` → `loopflow-text-selection-fill`
- `loopflow-work-selected-text` → `loopflow-text-selection-ink`
- `loopflow-waiting-ink` → `loopflow-warning-ink`
- `loopflow-waiting-fill` → `loopflow-warning-fill`

Desktop ignores `loopflow-titlebar` and `loopflow-work-selected-secondary-text`.
**Apply** saves the personal theme with current keys only.

**Import file…** leaves the source untouched, lists old keys under the theme
name and derives colors for missing roles.

## Diff highlights

In Loopflow Light, set **Diffs → Added** to `#b8d4f0` to turn additions
blue while keeping status marks green. You can also set the fills in
`~/.lf/themes/<name>`.

```text
loopflow-diff-added = #b8d4f0
loopflow-diff-removed = #fcc1ba
```

Changes and Chat tint changed lines at 45% opacity. Changed words stay
opaque, even under the keyboard cursor or a note. A note replaces the line
tint with 24% `loopflow-accent-ink` and switches line numbers and markers
from `loopflow-text-secondary` to `loopflow-text`.

Both inks need 4.5:1 contrast on each diff fill. Body text also needs 4.5:1
on the note tint over the focused stage, unfocused stage, and code well.
Import adjusts midtone backgrounds to keep derived colors readable. If
explicit colors fail, the editor names the failing pair and disables **Apply**.

For missing keys, including in older themes, Desktop tints the stage toward
muted ANSI 2 for additions or ANSI 1 for removals. It targets 1.5:1 against
the stage while preserving text contrast. Only derived app text can move.

## Theme resolution

Desktop and Mobile resolve `theme:` in `~/.lf/config.yaml` for both appearances.
They warn once per problem that affects either choice.

- **Pairs** follow the system appearance. Each side falls back independently.
- **One known name** such as `theme: Fig` applies in both modes. If it fails
  readability checks, both modes use the default for that theme’s appearance.
  An unreadable dark theme uses Loopflow Dark even in light mode.
- **An unknown single name or an unset theme** follows the system defaults.

The defaults are **Loopflow Light** and **Loopflow Dark**. Both apps check
the following sources in order for each name, including any default they use.

1. A personal file in `~/.lf/themes` wins. If it fails to parse, the apps
   report the error and try the next source. A broken personal default only
   matters when selected or used as a fallback. Pinning `Fig` bypasses both
   defaults while Fig is readable.
2. A built-in theme wins over any Ghostty file of the same name.
3. A Ghostty file supplies any remaining name. If it fails to parse, the
   apps show its error unless they already reported a personal file error
   for that name. A parse error replaces the unknown-name warning.

For example, with `theme: light:Latte,dark:Onxy`, a malformed personal
`Latte` file and no other matches, both sides use their defaults.

```text
Couldn’t read your theme file “Latte”.
No theme named “Onxy”. Using Loopflow’s default.
```

Desktop shows **2 theme problems** beside **Choose Theme…** at the bottom
of the window. A single problem shows its sentence. Open **Settings →
Appearance** or, on Mobile, **Machine → 2 theme problems** to see each fix.

- Fix syntax errors in the theme file itself. Desktop lists unrelated broken
  files under **Theme files that couldn’t be read** below the theme cards.
  They trigger no banner or Mobile warning.
- For readability errors, Desktop keeps the theme selected for **Customize**.
  The inactive side of a pair has its own **Customize** button in the warning.
- Correct unknown names in `config.yaml` or choose another theme in Desktop.

## Loopflow Mobile

The Machine sends files for the declared names and both defaults in
`config.theme`, even when `theme:` is unset. Only regular UTF-8 files up to
256 KiB qualify. The Machine skips symlinks and dotfiles. If a file is too
large or isn’t UTF-8, Desktop reports the file error. Mobile looks for the
next source and reports an unknown name if none exists.

Mobile applies the same contrast repairs as Desktop. After a fix on your
Machine, tap **Check again** or return to Mobile. Once the problems clear,
the sheet closes, the badge disappears, and the colors update even if the
filename stayed the same.

Mobile caches colors and problems per Machine for offline use. If the
Machine is unreachable or its version of `lf` omits theme files, **Check
again** explains the failure and keeps the cached theme. **Forget Machine**
clears that Machine’s cache.
