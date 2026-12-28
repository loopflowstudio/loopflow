# Adopt `InputField.search` and `TextEditor` discipline across LoopflowMac

Task `4fd6d7`. Follow-up to PR #2349 (`fdcc69`). Flow: `desktop`. Single indivisible PR (~80 lines net, likely net negative).

## Outcome & demo

Every magnifier search field in `LoopflowMac` and `PaletteShell` uses `InputField.search`, every `LoopflowMac` SwiftUI text editor uses `InputField`, and `DesignDisciplineTests.everyTextInputIsAnInputField` enforces both across `LoopflowMac` and `DesignCatalog` as well as Mobile.

What a person sees:

- All six Desktop search fields (`WorkOutlinerView`, `WorkBindSheet`, `WorkRoutingScopeSheet`, `WorkFilesView`, `SettingsWindow`, `WorkMemoryView`) and the `⌘K` `PaletteShell` show a trailing clear button while non-empty and clear on click.
- Settings drops its separate `RexIconButton("xmark", "Clear search")` beside the search field; Escape still clears via `onExitCommand`.
- `WorkMemoryView`'s note editor and `ScopedSettingRow`'s YAML editor sit in the standard `InputWell` (`codeWell` + `border` / `keyboardFocus`) instead of a custom `surface` + `borderStrong` box and a stock white `TextEditor`.

**Headless acceptance check:**

```bash
uv run python scripts/test.py swift
uv run python scripts/loopflow-dev.py screenshots --catalog
uv run python scripts/loopflow-dev.py screenshots
```

`DesignDisciplineTests.everyTextInputIsAnInputField` passes with `LoopflowMac` and `LoopflowTests/DesignCatalog` included, `DesignRatchetTests.countsMatchReviewedBaselines` passes with lowered `LoopflowMac` counts, `SettingsWorkflowTests`, `WorkOutlinerRegressionTests`, and `WorkPaletteShellTests` pass unchanged, and rendered PNGs across Loopflow Dark, Loopflow Light, and Terracotta confirm layout and contrast.

**Break check:** temporarily inserting `TextEditor(text: .constant(""))` in any `LoopflowMac` view causes `everyTextInputIsAnInputField` to fail naming the file and line.

**Interactive check (Dev build):** type in the outliner Work filter → clear button appears and clears back to the full tree; search in Settings → single clear button inside the field, Escape clears; open a YAML setting → mono text in a framed well with focus border; open Memory → Add note → same framed well.

## Noun inventory

| Noun | Status | Detail |
| --- | --- | --- |
| `InputField` | survives | Single SwiftUI text input owner across Desktop and Mobile (`Controls.swift`). |
| `InputField.search(_:text:on:focus:onSubmit:)` | survives | Extended with optional `focus` and `onSubmit` so every Desktop and Mobile search field uses it. |
| `InputField.code(_:text:on:)` | survives | New static factory for the YAML editor: `.editor` + `.well` + `Typography.mono` + `.autocorrectionDisabled()` (+ `.textInputAutocapitalization(.never)` on iOS). Distinct behavior that keeps it: the mono face, which no caller can set from outside because the well sets its own font. It does **not** promise verbatim bytes on macOS (see Boundaries). |
| `InputField.trigger(_:shortcut:action:)` | survives | Button-shaped search trigger (`Search ⌘K`); replaces the catalog's `trailingHint` specimen. |
| `Keycap` / `InputTrigger` | survives | Still used by `InputField.trigger`, shortcuts, and checkpoints. |
| `InputField.init(leadingIcon:trailingHint:)` | deleted | Only callers after folding search fields are the catalog sample (`trailingHint`) and internal `.search`. Removing `leadingIcon` makes hand-rolled magnifier fields uncompilable, beating a regex rule. |
| `InputField.clearable` | collapsed | Replaced by one private `role: Role = .plain` (`private enum Role { case plain, search, code }`). `.search` owns the leading magnifier and trailing clear button; `.code` picks `Typography.mono`. One field, so a mono search field cannot be spelled; no separate `isSearch` flag or stored `font`. |
| `WorkMemoryView.fieldBackground` | deleted | Replaced by `InputField`'s built-in `InputWell`. |
| Settings `"Clear search"` `RexIconButton` + wrapper `HStack` | deleted | Replaced by `InputField.search`'s built-in clear button. |
| `everyTextInputIsAnInputField` | survives | Expanded to scan `LoopflowMac` and `LoopflowTests/DesignCatalog` in addition to `LoopflowDesign`, `Loopflow`, `LoopflowMobile`, and `LoopflowiOS`. |
| `design_ratchet_baseline.json` (`LoopflowMac`) | survives | Lowered to match deleted `fieldBackground`: `shapeConstructor` `15 → 14`, `paletteReference` `107 → 105`. |

Migration-only pieces: none.

## Source of truth & affected surfaces

**Canonical API (`swift/LoopflowDesign/Controls/Controls.swift`):**

```swift
public init(_ placeholder: String, text: Binding<String>, lines: Lines = .one, style: Style = .well,
            on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage,
            focus: FocusState<Bool>.Binding? = nil, onSubmit: (() -> Void)? = nil)

public static func search(_ prompt: String, text: Binding<String>,
                          on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage,
                          focus: FocusState<Bool>.Binding? = nil,
                          onSubmit: (() -> Void)? = nil) -> some View

/// A well editor in the mono face with spelling correction off, for YAML.
public static func code(_ label: String, text: Binding<String>,
                        on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage) -> some View
```

**Consumers updated:**

| File | Change | Real ground (`on:`) |
| --- | --- | --- |
| `swift/LoopflowMac/Work/WorkOutlinerView.swift:111` | `InputField.search(WorkSearchIndex.placeholder, text: $window.portfolioSearch)` (keep `.accessibilityIdentifier("work-tree-filter")` and `.frame(minWidth: 124, maxWidth: 320)`) | `\.stage` (default) |
| `swift/LoopflowMac/Work/WorkDetailView.swift:493` (`WorkBindSheet`) | `InputField.search(WorkSearchIndex.placeholder, text: $query)` | `\.stage` (default) |
| `swift/LoopflowMac/Work/WorkRoutingMatrixView.swift:242` (`WorkRoutingScopeSheet`) | `InputField.search(WorkSearchIndex.placeholder, text: $query)` | `\.stage` (default) |
| `swift/LoopflowMac/Work/WorkFilesView.swift:134` | `InputField.search("Find a file", text: $term, focus: $searching) { … }` | `\.stage` (default) |
| `swift/LoopflowMac/Views/SettingsWindow.swift:116` | `InputField.search("Search settings", text: $navigation.search, on: \.desk) { … }`; keep `.onKeyPress(.downArrow)`, `.onKeyPress(.upArrow)`, `.onExitCommand { navigation.search = "" }`; delete wrapper `HStack` and separate `RexIconButton("xmark", "Clear search")` | `\.desk` |
| `swift/LoopflowMac/Views/WorkMemoryView.swift:129` | `InputField.search("Search notes", text: $filter, on: \.background)` (keep `.accessibilityIdentifier("work-memory-search")`) | `\.background` |
| `swift/LoopflowMac/Views/WorkMemoryView.swift:203` | `InputField("Note", text: editing.body, lines: .editor, on: \.background).frame(height: 100)`; delete `fieldBackground` | `\.background` |
| `swift/LoopflowMac/Views/ScopedSettingRow.swift:183` | `InputField.code(definition.title, text: input).frame(minHeight: 65)` | `\.stage` (default) |
| `swift/LoopflowDesign/Layers/PaletteShell.swift:46` | `InputField.search(placeholder, text: search, focus: $focused)` (keep `.onAppear { focused = true }`) | `\.stage` (default) |
| `swift/LoopflowTests/DesignCatalog/DesignCatalogView.swift:198` | Replace `leadingIcon`/`trailingHint` sample with `InputField.trigger("Search Work", shortcut: "⌘K") {}`; add one `InputField.code` sample on the Controls page (check `Page.controls.size` for clipping) | `\.stage` (default) |
| `swift/LoopflowTests/DesignDisciplineTests.swift:108` | Add `"LoopflowMac"` and `Self.catalog` to `targets` in `everyTextInputIsAnInputField`; retitle to `"InputField owns SwiftUI text input; Mobile selection tint has one outside caller"` | — |
| `swift/LoopflowTests/Fixtures/design_ratchet_baseline.json` | Update `LoopflowMac`: `shapeConstructor` `15 → 14`, `paletteReference` `107 → 105` | — |
| `DESIGN.md:190–203` | Updated in `write-docs`: covers all SwiftUI targets, documents `InputField.search` (`focus`/`onSubmit`, Escape left to callers) and `InputField.code`, removes `leadingIcon`/`trailingHint` | — |
| `swift/README.md:64` | Updated in `write-docs`: points macOS contributors to `InputField`, `InputField.search`, and `InputField.code` | — |

**Absent / empty / focus states:**

- Empty search text hides the clear button (zero extra visual weight at rest).
- Escape is **not** wired inside `InputField.search`: `WorkBindSheet`, `WorkRoutingScopeSheet`, and `PaletteShell` need Escape to dismiss. `SettingsWindow` keeps its own `.onExitCommand { navigation.search = "" }`.
- macOS text selection tint remains owned by `TextSelectionPainter` (`TextSelectionTint` is a no-op outside iOS), and callers still declare their real `on:` ground so shared views stay honest.
- Verified test probes:
  - `SettingsWorkflowTests` (`find(ViewType.TextField.self).callOnSubmit()` and `machines.findAll(ViewType.TextEditor.self).isEmpty`) continues to match through `InputField.search` and `InputField.code`.
  - `WorkOutlinerRegressionTests.swift:684` and `DesktopLatencyMeasurement.swift:167` locate the filter `NSTextField` by `"work-tree-filter"` or placeholder — preserved.
  - `WorkPaletteShellTests` and `DesktopLatencyMeasurement.swift:179` rely on `focus: $focused` reaching the `TextField` — preserved.

## Boundaries & security

- **Layout geometry (verified from source):** On macOS, `HitTarget.minimum == HitTarget.control == 24` and `InterfaceDensity.compact.controlHeight == 24`. For `.one`, `InputWell` sets `flexible = false`, `.padding(.vertical, 0)`, and `.frame(minHeight: 24, maxHeight: 24)`. `RexIconButton` is `24×24`, so the clear button fits inside the Compact 24 pt well without growing it vertically. Horizontal chrome is `8 (left pad) + ~13 (magnifier) + 4 + 4 + 24 (clear) + 8 (right pad) = ~61 pt`, leaving ~63 pt for text at `WorkOutlinerView`'s `minWidth: 124`. Confirm no clipping in screenshots.
- **YAML bytes are not verbatim on macOS (measured 2026-12-28).** A standalone probe hosted a SwiftUI `TextEditor` in an `NSHostingView` and read its `NSTextView`: raw → `isAutomaticQuoteSubstitutionEnabled == true`, `isAutomaticDashSubstitutionEnabled == true`; with `.autocorrectionDisabled()` → both still `true`, only `isAutomaticSpellingCorrectionEnabled` turned `false`. So typing `key: "a" -- b` into the YAML setting yields curly quotes and an em dash on `main` and after this change alike. `InputField.code` keeps `.autocorrectionDisabled()` for the spelling half and claims nothing more; its doc comment and `DESIGN.md` must not say "literal" or "verbatim". Turning substitution off needs the `NSTextView` (as `ChatComposerInputMac.swift:275` does) and is a separate outcome, listed under Deferred findings.
- **Security & privacy:** No auth, secrets, credential forwarding, telemetry, outbound data, install/release, or untrusted input handling changes. `lf security-review` is not required.

## What goes

Deleted in this change:
- `InputField.init` parameters `leadingIcon` and `trailingHint`, stored `clearable` property, and `Keycap(trailingHint)` branch in `Controls.swift`.
- `WorkMemoryView.fieldBackground` in `WorkMemoryView.swift`.
- Standalone `RexIconButton("xmark", "Clear search")` and its enclosing `HStack` in `SettingsWindow.swift`.

Explicit exclusions (untouched):
- `TerminalSearchBar` (`NSSearchField` over Ghostty — AppKit, out of SwiftUI text input rule).
- `OpenSourceLicenses` and `TaskHTMLView` (read-only `NSTextView`).
- `ChatComposerInputIOS` (remains the sole pinned external `.textSelectionTint` caller).

## Visual Intent

- **Chrome budget.** No header or pane chrome added. Folds one control: Settings' standalone clear button moves inside the search field. Adds a 24 pt clear glyph inside seven search fields only while text is non-empty.
- **Hierarchy.** Unchanged (`Heading > Content > Control/Metadata` and sidebar-to-pane top-edge alignment untouched). Memory note and YAML editors recede from `surface` + `borderStrong` and stock system white to `codeWell` + `border` (`keyboardFocus` on focus), matching every other input control beneath its heading.
- **Surfaces and themes.** Composes strictly from `LoopflowDesign` primitives (`InputField`, `InputField.search`, `InputField.code`, `InputField.trigger`, `InputWell`, `RexIconButton`). Zero new colors or tokens across all 24 themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`, then inspect PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`:
  - `controls` catalog page (`InputField.trigger`, `InputField.search` with text, `InputField.code`, no clipping or height growth)
  - `companion` catalog page (`PaletteShell` with `"resume"` showing the clear button cleanly)
  - Desktop `portfolio` / outliner header (Compact density, `minWidth: 124`), `files`, and `settings` scenes.

## Passes

1. Built and verified in `40bfb944eb` (docs `bfd1cb527c`). Focused Swift tests passed for Settings clear, Escape and submit, mono and spelling correction, outliner Clear, palette focus, discipline and ratchet. A temporary raw editor failed at `InputGuardProbe.swift:2`. Inspected Controls, Companion, Settings, Files and portfolio in all three themes under `.lf/scratch/screenshots/`. Controls now uses 720×1240 so Comfortable shows both reply lines, and the Compact search fits at 124 pt. Full Swift suite deferred to gate. Interactive Memory → Add note and YAML focus border remain for review.

2. Compression removed the redundant trigger icon argument from the sidebar and catalog. The Settings sidebar test now shares the lookup across navigation changes. Focused Settings, palette focus and input discipline tests passed.

3. Built concept review at `7ea69e969d`: advance. Domain and code agree (one input, one search field, one YAML editor, one search trigger); no raw `TextField`/`TextEditor`, `magnifyingglass`, `leadingIcon`, `trailingHint` or `clearable` outside `Controls.swift`. No review targets raised. Page: `.lf/scratch/concept-review.html`.

## Deferred findings

For `ship-review`; none blocks this change.

- **YAML setting editor rewrites quotes and dashes (separate outcome, ~30 lines + one test).** Evidence under Boundaries. `key: “a”` still parses, as a string that contains the curly quotes, so the wrong value saves without an error; the Apply preview is the only tell. Fix belongs in `InputField.code` now that it owns the editor: reach the `NSTextView` behind the `TextEditor` on macOS and turn off quote, dash and text-replacement substitution. Checkable headlessly the way `ThemeTests.swiftUITextFieldSelectionUsesTheTheme` hosts a field: host `InputField.code`, find the `NSTextView`, expect all three flags `false`.
- **"Filter models" is a hand-framed search field (separate outcome, ~10 lines, needs Desktop and Mobile captures).** `Loopflow/Views/Chat/HarnessModelSwitcherView.swift:213` wraps a `.bare` `InputField` in its own padded `palette.stage` rounded rect: a well by hand, no magnifier, no clear. The guard cannot see it because it is an `InputField`. `ChatReadingControls`' two `.bare` find fields sit inside a real bar with its own controls and are fine as they are.
- **Memory note and the real YAML setting unseen in the app (this work, a look, no code).** No screenshot scene opens Memory → Add note or expands a YAML setting, and no test mounts `WorkMemoryView`. The catalog captures the same well, so the shape is known. Unseen: the note editor at `.frame(height: 100)` (now 8 pt shorter inside, since the frame includes the well's padding) and the YAML well inside its `DisclosureGroup` at `minHeight: 65`. One click each in the Dev build.
- **`on:` is inert on macOS (note).** Only `TextSelectionTint` reads the ground and it is iOS only; `TextSelectionPainter` asks the theme. Desktop callers state a ground nothing checks. Predates this Task; no action.
- **`InputField.trigger` is a search trigger by construction (note).** It draws its own magnifier. Both callers open search. Rename when a second kind of trigger is wanted.
- **Escape means three things in a search field (note).** Settings clears, sheets and the palette dismiss, the outliner filter, Files and Memory do nothing. Left as is: no report of anyone tripping on it.
- **Palette clear button (challenge to assumption 1's old fallback).** If the `companion` capture makes the clear button read as clutter in `⌘K`, do not add a palette-only variant; that would be the second search shape this change deletes. Raise it here as one rule for every `InputField.search` on Desktop instead.
