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
Repaired: cursor-text #EFF1F5 was 2.33:1 on #DC8A78; now #333547.
```

- `foreground` moves toward white or black until it reads on `background`.
- Missing `cursor-color` uses the accent ink, including any explicit
  `loopflow-accent-ink`. Missing `selection-background` uses the final foreground.
- Missing or unreadable `cursor-text` and `selection-foreground` use whichever
  terminal color (background or final foreground) reads better on the fill.
  Desktop adjusts it further if needed. Only supplied colors count as repairs.

Explicit `loopflow-` colors stay as written. If they fail readability checks,
the editor disables **Apply**. For example, in Loopflow Light,
`loopflow-warning-ink = #966300` stays readable on white panes and the desk
but falls short on raised controls.

```text
App warning ink on raised surface has 4.22:1 contrast; requires 4.5:1 (#966300 on #E9E9E6).
```

Terminal and app contrast errors use one format: the owner (`Terminal` or
`App`), the failing ink or selection and ground, the measured ratio rounded
down to two decimals, the required threshold, and the hex pair. Repair
diagnostics round measured ratios down the same way. Terminal checks name the
editor fields (`foreground on background`, `selection text on selection`,
`cursor text on cursor`) and require 4.5:1.

```text
Terminal cursor text on cursor has 1.00:1 contrast; requires 4.5:1 (#DC8A78 on #DC8A78).
```

App checks group surfaces by their color after blending. In Loopflow Light,
one error can name `stage, background, surface`. Link text needs 4.5:1
contrast on the desk and both stages. Tertiary text needs 4.5:1 on
`code well` and `request tint`.

## Derived app roles

**Customize → Status** edits the three inks Desktop and Mobile use for status
dots, callouts, and Machine health. Each ink needs 4.5:1 contrast on app
surfaces and 3:1 on selected rows. Missing inks derive from the ANSI palette.

| Picker | Theme key | ANSI | Theme card |
| --- | --- | --- | --- |
| Warning | `loopflow-warning-ink` | 3 | Waiting |
| Error | `loopflow-failure-ink` | 1 | Failed |
| Success | `loopflow-success-ink` | 2 | Landed |

ANSI 4 supplies action and focus colors. Working and Stopped rows stay neutral.
For Review pages and the website, edit the Working ink and four status fills
in `WEB_STATUS_ROLES` in `scripts/theme_catalogue.py`.

If `loopflow-desk` is missing, Desktop darkens the stage color until it reaches
1.17:1 contrast or black. Loopflow Light sets `loopflow-desk` to `#f6f6f4`
for 1.08:1 contrast against white.

### Row selection

Under **Selection**, edit **Row selection tint** (`loopflow-selection-fill`)
and **Row selection opacity** (`loopflow-selection-opacity`). The tint defaults
to `loopflow-text` at 12% opacity in dark themes and 13% in light themes.

Loopflow checks the blended color on the desk, both stages,
`loopflow-background` (sheets and the Choose Theme preview), and
`loopflow-surface` (bordered rows and pickers). Primary and secondary text
need 4.5:1 contrast. Warning, error, and success inks and the keyboard
focus ring (`loopflow-accent-ink`) need 3:1.

Loopflow uses the row tint and opacity to derive missing app backgrounds,
text, status colors and focus ink. This import passes on Desktop and Mobile
with a 30% highlight.

```text
background = #1e1e2e
foreground = #8c8fa1
loopflow-selection-opacity = 0.30
```

Adding `loopflow-accent-ink = #acb2ba` makes the focus ring too faint on
bordered rows. Choose a lighter ink or omit the key to let Loopflow derive it.

```text
App selected row focus ring on surface has 2.99:1 contrast; requires 3:1 (#ACB2BA on #5E5E69).
```

With the default tint, derived colors can keep rows readable through 45%
in dark themes and 49% in light themes. A muted tint can preserve more of
the original background. Loopflow keeps the requested opacity even when
contrast falls short.

Explicit `loopflow-` colors stay fixed. In Loopflow Dark, raising opacity to
18% keeps the desk and stage readable but drops secondary text on bordered rows
below 4.5:1. Desktop disables **Apply** and reports the failing blend.

```text
App selected row secondary text on surface has 4.31:1 contrast; requires 4.5:1 (#C9C6C1 on #555657).
```

### Text selection

Edit **Selection → Text selection fill** and **Selected text** in the theme
editor or in `~/.lf/themes/<name>`. Omit either key to let Loopflow fit that
color to the rest of the theme.

```text
loopflow-text-selection-fill = #ccd4dc
loopflow-text-selection-ink = #171615
```

**Desktop** uses the lowest opacity that reproduces the fill on the stage.
In Loopflow Light, the example paints `#002850` at 20%, giving `#ccd4dc` on
white and deepening added words from `#a5ddae` to `#84b99b`. macOS can round
each channel by one step. The tint lets diff colors and notes in **Changes**,
inline code wells in Markdown, and find matches in Markdown and Chat tool
output show through.

Reselect text after changing themes or editing a draft. Inactive windows use
macOS gray. Terminal cells use `selection-background` and `selection-foreground`.

**Mobile** derives a tint for each input field to match the fill, clipping
channels to 0–255. UIKit uses this tint for the caret, handles, and highlight.
Highlight opacity is 20% in light appearance and 35% in dark. Selected text
keeps its original ink.

**Review pages** use Desktop’s calculation over `loopflow-surface` in the
document’s Loopflow Light or Dark appearance. Browsers and Desktop honor
[repository overrides](../../../docs/orchestration.md#build-and-customize-review-pages).
On Mobile, WebKit ignores `::selection` and blends at 20% in both appearances.

In Loopflow Light, `loopflow-text-selection-fill = #e5e5e2` reaches 1.26:1
on white Desktop surfaces but falls short on both Mobile code wells.

```text
App Mobile text selection on stage code well, background code well has 1.13:1 contrast; requires 1.25:1 (#E5E5E2 on #F3F3F3).
```

| Background | Selection against background | Text on selection |
| --- | --- | --- |
| Desktop desk, stage, unfocused stage, surface, code well, request tint | 1.25:1 | 4.5:1 |
| Desktop changed words, added and removed lines, selected diff lines, and cursor rows on either stage | 1.2:1 | 4.5:1 |
| Mobile background, surface, and code wells on stage and background | 1.25:1 | Original ink |
| Review page backgrounds | 1.2:1 | 4.5:1 |

The bundled Contrast themes require 7:1 for selected text on Desktop.

### Retired and renamed keys

On launch, Desktop renames these keys in `~/.lf/themes` to keep custom colors.
In `~/.config/ghostty/themes`, make the same edits by hand.

- `loopflow-work-selected-fill` → `loopflow-text-selection-fill`
- `loopflow-work-selected-text` → `loopflow-text-selection-ink`
- `loopflow-waiting-ink` → `loopflow-warning-ink`

Desktop silently ignores retired keys when loading existing themes.

- `loopflow-titlebar`, `loopflow-work-selected-secondary-text`
- `loopflow-available-ink`, `loopflow-available-fill`
- `loopflow-stopped-ink`, `loopflow-stopped-fill`
- `loopflow-working-ink`, `loopflow-working-fill`
- `loopflow-waiting-fill`, `loopflow-warning-fill`, `loopflow-failure-fill`, `loopflow-success-fill`

**Import file…** leaves the source untouched and reports each retired key
under the theme name.

```text
Line 47: loopflow-working-ink was retired; not applied.
```

**Apply** writes the personal theme with current keys only.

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

Both inks need 4.5:1 contrast on added and removed words. Body text also
needs 4.5:1 on the note tint (`selected diff line`) over both stages and
the code well. Import adjusts midtone backgrounds to keep derived colors
readable. In Loopflow Light, `loopflow-diff-added = #74b47e` keeps primary
text readable (7.38:1) but drops secondary text below 4.5:1.

```text
App secondary text on added word has 3.04:1 contrast; requires 4.5:1 (#565551 on #74B47E).
```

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
