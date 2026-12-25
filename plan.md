# LOO-1062 — Imported Ghostty themes load and follow the catalogue’s mapping rules

## Outcome & demo

Any Ghostty theme file with a valid `background` and `foreground` imports,
previews as a card, and applies. Where a file's own terminal ink (`foreground`,
`cursor-text`, or `selection-foreground`) falls under 4.5:1 on its fill,
Loopflow keeps the fill and replaces only the ink: a low `foreground` moves
toward white or black just far enough to read; a low `cursor-text` or
`selection-foreground` becomes the file's own `background` or `foreground`,
whichever reads better on that fill, nudged only if still short (so the ink may
flip polarity, as Catppuccin Latte's cursor text does). Each repair is listed
directly under the theme name in `ThemeEditor`, ahead of the `Supplied:` and
`Derived:` lines. Derived app roles
and sparse-file cursors follow the catalogue's rules: `accentInk` reads at ≥ 3:1
on the selected Work row, body text reads on a selected diff line, and files
that omit `cursor-color` get `accentInk` as their cursor.

**Headless acceptance check:**

```bash
swift test --package-path swift --filter "ThemeTests|WorkPaletteTests|ThemeWorkflowTests"
uv run python scripts/theme_catalogue.py --check
```

With inline offline test cases for GitHub Light Default, Catppuccin Latte, Alien
Blood, sparse files (omitted cursor/selection keys), and a mid-gray/saturated
synthetic sweep all producing empty `readabilityErrors`, exact `Repaired:`
diagnostics, `accentInk` ≥ 3:1 on `workSelectedFill`, and clean `complete: true`
round-trips after `Apply`.

**Interactive demo:**
Dev build → Settings → Appearance → **Import file…** →
`/Applications/Ghostty.app/Contents/Resources/ghostty/themes/Catppuccin Latte`.
The window recolors immediately; directly under **Catppuccin Latte**, the editor
lists:

> Repaired: cursor-text #EFF1F5 was 2.34:1 on #DC8A78; now #333547.
> Repaired: selection-foreground #4C4F69 was 3.69:1 on #ACB0BE; now #404258.

**Apply** is enabled. After clicking **Apply**, Catppuccin Latte appears as a
card under **Light themes · Yours**, and tabbing to a selected Work row shows a
clearly legible focus ring on the selection fill.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `ThemeFile` / `ThemeFile.parse(_:name:complete:)` | **survives** | Single parser/boundary for built-ins (`complete: true`) and imported/personal files (`complete: false`). Gains terminal ink repair and sparse accent-cursor derivation on partial reads only. |
| `ThemeFile.diagnostics` | **survives** | Existing list of what import did (`Line N: …`, `Supplied:`, `Derived:`). `Repaired:` lines join it; no new diagnostic struct. |
| `GhosttyThemeMapping.palette` | **survives** | Single terminal-to-app role derivation. Adopts stepped neutral `workSelectedFill` and includes the 24% selected diff line in `text` contrast. |
| Accent-tinted `selectedFill` in `GhosttyThemeMapping` | **deleted** | Pushed accent-tinted fill to 3:1 against surfaces, hiding the `accentInk` focus ring (447/463 imports under 3:1, median 1.51:1). Replaced by stepped neutral fill from `stage` toward `textEnd`. |
| Unconditional `cursor-color ?? foreground` fallback | **deleted** | Replaced on partial reads by `palette.accentInk` after `loopflow-` overrides apply (matching `scripts/theme_catalogue.py`). Reach: all 463 themes bundled with Ghostty state `cursor-color`, so this changes none of them; it serves hand-written sparse files only. |
| `TerminalPalette.readabilityErrors` / `PaletteDefinition.readabilityErrors` | **survives** | Unchanged gate for built-ins (`complete: true`), editor drafts, and `selectTheme`. Focus-on-selected-row is **not** added here so previously saved personal themes keep applying. |
| `diff-added` / `diff-removed` roles | **deleted (excluded)** | Do not exist anywhere at HEAD or in `scripts/theme_catalogue.py` (diffs paint `successTone.fill` / `failureTone.fill` everywhere). Adding two roles across 24 files, editor, and generator belongs in its own Task if desired. |
| `AppearanceStore.importTheme` | **survives** | Reads the file and opens the draft. |
| `AppearanceStore.diagnostics` (stored field) | **collapses into `ThemeDraft`** | What a read reported belongs to the draft it opened. `ThemeDraft` gains `var diagnostics: [String] = []`; the store exposes `var diagnostics: [String] { draft?.diagnostics ?? [] }`; the three manual clears in `customize`, `apply`, and `cancel` go. |
| `complete:` flag on `ThemeFile.parse` | **survives** | One meaning: Loopflow wrote every value (built-ins), so read literally and require all keys. `complete: false` is every file a person supplied: `Import file…`, `~/.config/ghostty/themes`, and `~/.lf/themes`. Repair and accent cursor attach to that meaning, not to a new flag. |
| `0.24` selected-diff-line tint (literal in `ChatTurnDiffCard`) | **named once** | `PaletteDefinition.selectedLineOpacity`, public, beside `wellOpacity`; `ChatTurnDiffCard` and `GhosttyThemeMapping` both read it. |
| `ThemeEditor` | **survives** | Moves the existing `diagnostics` block from below the color groups to directly under the theme name (grouped tightly with `Spacing.xs`). |
| `ThemeLibrary` | **survives** | Reads `~/.lf/themes` and `~/.config/ghostty/themes` via `ThemeFile.read` (`complete: false`), so Ghostty-folder themes repair and apply cleanly from cards without extra state. |
| `MachineTheme` (iOS) | **survives** | Resolves built-in names only (personal/Ghostty names fall back to Loopflow Light/Dark). Unaffected. |

Migration-only pieces: **none.** Saved personal themes in `~/.lf/themes/` are
complete files (`ThemeFile.text`) whose roles are explicit; keeping
`readabilityErrors` unchanged preserves full backwards compatibility.

## Source of truth & affected surfaces

- **Prior PR context:** PR #1560 introduced the 24 built-ins and Ghostty import;
  PR #2020 (LOO-1041) introduced `scripts/theme_catalogue.py`, the 12 paired
  families, `ThemeCard`, and iOS `MachineTheme`. QA on #2020 surfaced that real
  Ghostty themes fail import on cursor/selection text contrast. `ThemeFile` +
  `GhosttyThemeMapping` is the right single boundary — not a superseded model —
  and just needs ink repair plus two mapping alignments.
- **Canonical boundary:** `swift/LoopflowDesign/Tokens/ThemeFile.swift` and
  `swift/LoopflowDesign/Tokens/GhosttyThemeMapping.swift`.
- **Consumers:**
  - `swift/LoopflowMac/Design/ThemeLibrary.swift` (`ThemeFile.read(url)` for `~/.lf/themes` and `~/.config/ghostty/themes`).
  - `swift/LoopflowMac/Design/AppearanceStore.swift` (`importTheme`, `customize`, `apply`, `selectTheme`, `diagnostics`).
  - `swift/LoopflowMac/Views/ThemeEditor.swift` and `ThemeChooser.swift`.
  - `swift/LoopflowMac/Design/GhosttyThemeConfiguration.swift` (compiles `theme.terminal` into Ghostty config and validates exact RGB match; automatically picks up repaired inks and accent cursors).
  - `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift` and `swift/LoopflowDesign/Data/DiffSurface.swift` (diff lines use `successTone.fill` / `failureTone.fill`; `ChatTurnDiffCard` selected diff line paints `palette.keyboardFocus.opacity(0.24)`).
  - `ThemeDefinition.builtins` (`complete: true`, 24 files in `swift/LoopflowDesign/Themes/Catalogue/`) and `scripts/theme_catalogue.py` — unchanged.
  - `swift/LoopflowiOS/MachineTheme.swift` — built-ins only, unchanged.
- **Absent and error states:**
  - Missing `background`/`foreground`, invalid UTF-8, > 256 KiB, or non-6-digit hex still throw `ThemeError` and refuse the file with an error notice.
  - Omitted optional terminal keys (`cursor-color`, `cursor-text`, `selection-background`, `selection-foreground`) are derived cleanly and listed under `Derived:` (never `Repaired:`).
  - Stated terminal inks (`foreground`, `cursor-text`, `selection-foreground`) under 4.5:1 on their fill are repaired on partial (`complete: false`) reads and listed under `Repaired:`.
  - Stated `loopflow-` roles remain literal and gated by `readabilityErrors`; an unreadable explicit `loopflow-` role disables **Apply** and renders `InlineCallout` beside it.
  - Built-ins (`complete: true`) and re-read saved personal themes repair nothing.

## Mechanism

### 1. Terminal ink repair and sparse cursor (`ThemeFile.parse`, when `!complete`)

One rule: **fills stay, inks move.**

Order matters — fixing a flaw in the earlier draft prototype where cursor/selection
repairs ran before the accent cursor was assigned and emitted false `Repaired:`
lines for omitted keys:

1. Build `terminal` with parsed `background`, `foreground`, and `indexed`
   (placeholder cursor/selection values are untouched by `GhosttyThemeMapping.palette`,
   which reads only `background`, `foreground`, and `indexed[0...5]`).
2. **Repair `foreground` first** (always stated):
   if `terminal.foreground.contrast(terminal.background) < 4.5`, move it toward
   white or black via `ThemeRGB.readable(on: [terminal.background], dark: terminal.background.prefersLightText)`
   and append:
   `Repaired: foreground <old> was <ratio>:1 on <bg>; now <new>.`
   `GhosttyThemeMapping.palette` then runs on the repaired `terminal.foreground`.
3. Derive `palette = GhosttyThemeMapping.palette(terminal, appearance: dark)` and
   apply explicit `loopflow-` overrides (`roles`, `desk`, `linkInk`,
   `selectionFill`, `opacity`).
4. **Finalize cursor and selection** when `!complete`:
   - `cursor`: if `colors["cursor-color"] == nil`, set `terminal.cursor = palette.accentInk`
     (so an explicit `loopflow-accent-ink` carries into the cursor).
   - `cursorText`:
     - If `colors["cursor-text"] == nil`: derive `readableInk(on: terminal.cursor, from: [terminal.background, terminal.foreground])`
       (quiet — already in `Derived:`).
     - Else: `repair("cursor-text", \.cursorText, on: terminal.cursor, from: [terminal.background, terminal.foreground])`.
   - `selectionBackground`: if `colors["selection-background"] == nil`, set
     `terminal.selectionBackground = terminal.foreground` (the already-repaired foreground).
   - `selectionForeground`:
     - If `colors["selection-foreground"] == nil`: derive `readableInk(on: terminal.selectionBackground, from: [terminal.background, terminal.foreground])`
       (quiet — already in `Derived:`).
     - Else: `repair("selection-foreground", \.selectionForeground, on: terminal.selectionBackground, from: [terminal.foreground, terminal.background])`.

Helper definitions inside `ThemeFile.parse`:

```swift
func readableInk(on base: ThemeRGB, from candidates: [ThemeRGB]) -> ThemeRGB {
    let best = candidates.max { $0.contrast(base) < $1.contrast(base) } ?? base.contrastingText
    return best.contrast(base) >= 4.5 ? best : best.readable(on: [base], dark: base.prefersLightText)
}
func repair(_ key: String, _ ink: WritableKeyPath<TerminalPalette, ThemeRGB>, on base: ThemeRGB, from candidates: [ThemeRGB]) {
    let stated = terminal[keyPath: ink]
    let before = stated.contrast(base)
    guard before < 4.5 else { return }
    let nearest = candidates.max { $0.contrast(base) < $1.contrast(base) } ?? stated
    terminal[keyPath: ink] = nearest.readable(on: [base], dark: base.prefersLightText)
    diagnostics.append(String(format: "Repaired: %@ %@ was %.2f:1 on %@; now %@.", key, stated.css, before, base.css, terminal[keyPath: ink].css))
}
```

### 2. App role mapping (`GhosttyThemeMapping.palette`)

- Compute `seed = quiet(terminal.indexed[4], retaining: 0.55)` and
  `accentInk = seed.readable(on: grounds, dark: lightInk)` **before** `text`.
- Include `[stage.mixed(with: accentInk, amount: PaletteDefinition.selectedLineOpacity)]`
  in `text`'s surfaces so body text reads on the selected diff line.
  `selectedLineOpacity = 0.24` is a new public constant beside `wellOpacity`;
  `ChatTurnDiffCard` reads it instead of its literal.
- Replace `selectedFill` with a stepped neutral mix of `stage` toward `textEnd`,
  taking the largest of 18%…7% where `accentInk.contrast($0) >= 3.05` and
  `$0.contrast(surfaces[1]) >= 1.25` (fallback 7%):

```swift
let selectedFill = stride(from: 18, through: 7, by: -1).lazy
    .map { stage.mixed(with: textEnd, amount: Double($0) / 100) }
    .first { accentInk.contrast($0) >= 3.05 && $0.contrast(surfaces[1]) >= 1.25 }
    ?? stage.mixed(with: textEnd, amount: 0.07)
```

### 3. Editor layout (`ThemeEditor.swift`)

Move the diagnostics list from below the color groups to directly under the
theme name, grouped in `VStack(alignment: .leading, spacing: Spacing.xs)` when
`!appearance.diagnostics.isEmpty` so multi-line repair summaries sit together as
one quiet meta block instead of 16 pt-spaced items.

### 4. Diagnostics ride the draft (`AppearanceStore.swift`)

`ThemeDraft` gains `var diagnostics: [String] = []`, set by `importTheme` from
`file.diagnostics`. The stored `AppearanceStore.diagnostics` becomes
`var diagnostics: [String] { draft?.diagnostics ?? [] }`, and the assignments in
`customize`, `apply`, and `cancel` are deleted: the list ends with its draft.

## Measured (463 themes in Ghostty.app + synthetic sweep)

Verified by compiling the exact logic above against the 4 token files and all
463 themes in `/Applications/Ghostty.app/Contents/Resources/ghostty/themes`:

| Metric | Today | Target |
|---|---|---|
| Ghostty themes applying (0 `readabilityErrors`) | 212 / 463 | 463 / 463 |
| Refused: cursor-text / selection-foreground / foreground | 196 / 93 / 22 | 0 / 0 / 0 |
| Repaired files (and round-trip `complete: true` errors) | — | 251 (0 errors) |
| Focus ring < 3:1 on selected Work row | 447 (median 1.51) | 0 (min 3.08, median 3.30) |
| Selected Work row < 1.25:1 vs surface | 0 | 0 (min 1.37, median 1.63) |
| Text < 4.5:1 on diff line fill | 0 | 0 (min 5.53, median 9.97) |
| Text < 4.5:1 on selected diff line (focus 24%) | 51 (min 3.52) | 4 (min 3.75, Grass) |
| Synthetic sweep (mid-gray, saturated, sparse) refused | — | 0 / 32,768 |

Named QA cases:
- **GitHub Light Default**: `Repaired: cursor-text #3C9CFF was 1.83:1 on #0969DA; now #FFFFFF.`
- **Catppuccin Latte**: `Repaired: cursor-text #EFF1F5 was 2.34:1 on #DC8A78; now #333547.` and `Repaired: selection-foreground #4C4F69 was 3.69:1 on #ACB0BE; now #404258.`
- **Alien Blood**: `Repaired: foreground #637D75 was 4.13:1 on #0F1610; now #6B847C.`

Sparse edge cases verified:
- `background=777777\nforeground=888888`: 0 errors, `cursor == accentInk`, repairs only `foreground` (no bogus `cursor-text`/`selection-foreground` lines).
- Omitted `cursor-color` + low-contrast `cursor-text`: repairs `cursor-text` against `palette.accentInk` with an accurate `Repaired:` line.
- Omitted `cursor-color` + explicit `loopflow-accent-ink`: `cursor == loopflow-accent-ink`.
- Stated `selection-background` + omitted `selection-foreground`: 0 errors, no bogus `Repaired:` line.

## Boundaries & security

- **Untrusted input:** Theme files are still capped at `ThemeFile.maximumBytes`
  (256 KiB), require valid UTF-8 and six-digit ASCII hex RGB values, and omit
  all non-color keys (never forwarding `config-file`, commands, or font keys to
  Ghostty). `GhosttyThemeConfiguration` still validates every compiled color key.
- **Latency & recovery:** `ThemeRGB.readable` evaluates at most 256 luminance
  steps per repaired ink (< 1 ms per theme). Repairs stay in memory until
  **Apply** writes the complete file atomically to `~/.lf/themes/<name>`;
  re-reading that complete file repairs nothing.
- **Security review:** Not required (`lf security-review` unnecessary — no auth,
  secrets, outbound data, or trust-boundary changes).

## What goes

**Deleted / updated in the same change:**
- `GhosttyThemeMapping.swift`: delete the accent-tinted `selectedFill` derivation.
- `ThemeFile.swift`: delete the unconditional `cursor-color ?? foreground` fallback for partial reads.
- `swift/LoopflowTests/ThemeTests.swift`:
  - Delete `#expect(first.workSelectedFill != second.workSelectedFill)` in
    `ghosttyMappingUsesAnsiAndSelectionBeyondBackgroundAndForeground` (the fill
    is now neutral rather than ANSI-4-tinted; the rest of the test survives).
  - Update lines 387–388 of `boundedImportRetainsColorsAndReportsOmissions`:
    partial imports of `background=777777\nforeground=888888` and low-contrast
    `selection-foreground` now repair cleanly instead of returning
    `terminal.readabilityErrors`; move the terminal contrast rejection checks to
    `complete: true` / literal `TerminalPalette.readabilityErrors`.
- `.lf/scratch/prototype.patch`: removed (superseded by the refined ordering in
  this plan).

**Exclusions (not in this Task):**
- `diff-added` / `diff-removed` roles (do not exist in the codebase or catalogue).
- ANSI color repairs (`weakDimTextKeepsTheThemeAsImported` stays intact).
- Repairing low-contrast cursor or selection **fills** against background (40
  cursors < 3:1, 62 selection fills < 1.25:1 — fills stay as authored, matching
  Ghostty).
- Lowering the 24% focus tint on `ChatTurnDiffCard` for the 4 mid-tone themes
  whose text is already pure white/black (`Grass`, `Blue Dolphin`, `Fairyfloss`,
  `Hot Dog Stand`).
- Any Rex files, values, or code.

## Passes

One indivisible PR (~65 product lines + tests), executed in 2 passes:

1. **Core repair, mapping, and offline tests** *(proves the plan or falsifies it first)*
   - Update `swift/LoopflowDesign/Tokens/ThemeFile.swift` and
     `swift/LoopflowDesign/Tokens/GhosttyThemeMapping.swift`.
   - Update `swift/LoopflowTests/ThemeTests.swift` (fix the two superseded
     assertions; add offline tests for GitHub Light Default, Catppuccin Latte,
     Alien Blood, `importTheme` → `canApply` → `apply()` round-trip, sparse
     accent cursor + explicit `loopflow-accent-ink`, sparse omitted-key
     diagnostics, `accentInk` ≥ 3:1 on `workSelectedFill`, and a synthetic
     mid-gray/saturated sweep) and verify `WorkPaletteTests` and
     `ThemeWorkflowTests`.
   - Hold the catalogue's rules in one test helper (focus ≥ 3:1 on the selected
     Work row, selected row ≥ 1.25:1 against `surface`, text ≥ 4.5:1 on diff
     line fills) and run that same helper over `ThemeDefinition.builtins` and
     over fresh derivations. The generator and the mapping derive differently;
     this helper is where "the catalogue's rules" are stated once.
   - Move `AppearanceStore.diagnostics` into `ThemeDraft` and name
     `PaletteDefinition.selectedLineOpacity`.
   - Verify `swift test --package-path swift --filter "ThemeTests|WorkPaletteTests|ThemeWorkflowTests"`
     and `uv run python scripts/theme_catalogue.py --check`.

2. **ThemeEditor diagnostics placement, docs, and visual verification**
   - Move the grouped diagnostics block directly under the theme name in
     `swift/LoopflowMac/Views/ThemeEditor.swift`.
   - Docs written ahead of implementation:
     - `swift/LoopflowDesign/Themes/README.md` (import workflow example, ink
       repair rules, sparse accent cursor, derived app-role mapping).
     - `docs/surfaces.md` (Settings → Appearance Ghostty theme import,
       diagnostics, and `~/.lf/themes` / `~/.config/ghostty/themes` discovery).
   - Render and inspect screenshots (`uv run python scripts/loopflow-dev.py screenshots`,
     plus `ThemeEditor` after importing Catppuccin Latte in Loopflow Dark,
     Loopflow Light, and Terracotta).

## Visual Intent

- **Chrome budget.** Zero new chrome added; no header, strip, badge, or card
  ornament changes. One existing block of `Typography.meta` diagnostics moves
  up inside `ThemeEditor` and groups tightly with `Spacing.xs`.
- **Hierarchy.** In `ThemeEditor`: theme name (`Typography.lede`) dominates at
  the top, immediately followed by what the import repaired/derived
  (`Typography.meta`, `textSecondary`), then the collapsible color groups;
  blocking `draftErrors` (`InlineCallout`) stay beside **Cancel** / **Apply**.
  Settings window top-edge alignment and `ThemeChooser` card grids are unchanged.
- **Surfaces and themes.** Reuses existing `LoopflowDesign` tokens and controls
  (`Typography.lede`, `Typography.meta`, `palette.textSecondary`, `Spacing.xs`,
  `InlineCallout`, `SettingRow`). All 24 built-ins are untouched; healthy, idle,
  and Working rows remain neutral across all 24 themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots`
  and capture `ThemeEditor` after importing Catppuccin Latte across
  **Loopflow Dark**, **Loopflow Light**, and **Terracotta**, inspecting every
  rendered PNG directly before publishing.

## Observations outside this change

- Changed words in `ChatTurnDiffCard` paint `tone.ink` on `tone.ink.opacity(0.18)`
  over `tone.fill` (3.5–3.75:1 in 22/24 built-ins and 434/463 imports); the
  catalogue generator checks `text` on `over(tone, 0.26, tint)` instead.
  Separating `diff-added` / `diff-removed` roles is a natural follow-up Task.
- Themes in `~/.config/ghostty/themes` repair on read and apply from their
  cards without a diagnostic banner; repairs list when opening the editor via
  **Import file…**.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Repairs are reported on one of three entry points.** `Import file…` lists
  them; a card from `~/.config/ghostty/themes` and a hand-written file in
  `~/.lf/themes` repair on every read and say nothing, and a hand-edited ink
  that used to be refused with a notice is now changed silently. Both folders
  are empty on this Machine, so there is no real case yet. If one appears: have
  **Customize** on a non-built-in re-read the file and carry its `Repaired:`
  lines into the draft (about 6 lines, no stored state).
- **Accent cursor reaches no bundled Ghostty theme** (all 463 state
  `cursor-color`). Where the accent cursor would meet real themes is the 40
  stated cursors under 3:1 on their background (Kurokula 1.75:1). That breaks
  "fills stay, inks move" for the cursor, so it stays out; it is a product
  call, about 4 lines plus a `Repaired: cursor-color` line.
- **Focus-on-selected-row is a test, not a gate.** `readabilityErrors` still
  accepts a selected fill that hides the focus ring, so the editor lets a
  person save one. Adding the gate would refuse themes saved by earlier
  releases; no saved theme exists on this Machine to test against.
- **Changed-word contrast in diffs** is 3.5–3.75:1 in 22 of 24 built-ins and 434
  of 463 imports. Separate outcome with `diff-added` / `diff-removed` roles:
  24 catalogue files, generator, editor, mapping.
- **Loopflow Mobile shows Loopflow Light or Dark for any personal or imported
  theme name** (`MachineTheme` resolves built-ins only). Separate outcome.

