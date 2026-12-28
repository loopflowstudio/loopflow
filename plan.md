# One search field and one editor on Desktop

Task 4fd6d7. Follow-up to PR #2349. Flow: `desktop`. Indivisible change, one PR, about 80 lines net and
likely negative.

## What to build

Every Desktop search field is `InputField.search`, every Desktop text editor is an `InputField`, and
the guard that already holds this on Mobile holds it on Desktop too.

What a person sees:

- The six Desktop search fields (Work filter in the outliner header, Bind to Work sheet, Routing
  scope sheet, Find a file, Search settings, Search notes) and the command palette gain a clear
  button once they hold text. Nothing else about them moves.
- Settings loses its second, separate clear button beside the field; Escape still clears.
- The memory note editor and the YAML setting editor sit in the same well as every other field,
  with the keyboard-focus border, instead of one hand-drawn surface box and one stock white
  `TextEditor`.

## Observations (HEAD 693a89f09e)

- `InputField.search(_:text:on:)` (`swift/LoopflowDesign/Controls/Controls.swift:339`) takes no
  focus and no submit, so `WorkFilesView` (focus + submit) and `SettingsWindow` (submit) cannot
  call it as written. Its only callers are `MobileListHeading` and the catalog.
- After the fold, `leadingIcon:` has no caller but the catalog; `trailingHint:` already has none
  but the catalog (catalog line 198 draws "Search Work ⌘K", which is what `InputField.trigger`
  now is, and what the sidebar uses).
- The well forces `Typography.text` on the input, so a caller's `.font(Typography.mono)` on a well
  editor is overridden. The YAML editor needs mono.
- `everyTextInputIsAnInputField` scans `LoopflowDesign, Loopflow, LoopflowMobile, LoopflowiOS`.
  Its `\bTextField` does not match `NSTextField`, so AppKit labels in LoopflowMac pass.
- Raw SwiftUI inputs left in LoopflowMac: exactly `WorkMemoryView.swift:203` and
  `ScopedSettingRow.swift:183`. No `SecureField`, no `.searchable`.
- Outliner tests find the filter as an `NSTextField` by identifier or placeholder
  (`WorkOutlinerRegressionTests.swift:684`, `DesktopLatencyMeasurement.swift:167`); both survive.
- Selection tint is a no-op on macOS (`TextSelectionPainter` owns it), so `on:` changes nothing
  visible on Desktop. Name the real ground anyway.

## Data structures and key functions

`InputField` public surface after the change:

```swift
public init(_ placeholder: String, text: Binding<String>, lines: Lines = .one, style: Style = .well,
            on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage,
            focus: FocusState<Bool>.Binding? = nil, onSubmit: (() -> Void)? = nil)

public static func search(_ prompt: String, text: Binding<String>,
                          on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage,
                          focus: FocusState<Bool>.Binding? = nil,
                          onSubmit: (() -> Void)? = nil) -> some View

/// A well editor in the mono face with autocorrection off, for YAML and other literal text.
public static func code(_ label: String, text: Binding<String>,
                        on ground: KeyPath<PaletteDefinition, ThemeRGB> = \.stage) -> some View
```

- `leadingIcon` and `trailingHint` leave the public init. A magnifier is then spellable only as
  `.search` (field) or `.trigger` (button). Inside, one private `isSearch` flag replaces the
  `clearable` flag and the stored icon; a private `font` (default `Typography.text`) is what
  `.code` sets to `Typography.mono`.
- `.code` is `lines: .editor`, `style: .well`, `.autocorrectionDisabled()`, and on iOS
  `.textInputAutocapitalization(.never)`.

Call sites:

| File | Becomes |
| --- | --- |
| `Work/WorkOutlinerView.swift:111`, `WorkDetailView.swift:493`, `WorkRoutingMatrixView.swift:242`, `Views/WorkMemoryView.swift:129` | `InputField.search(prompt, text:)`, modifiers unchanged |
| `Work/WorkFilesView.swift:134` | `.search("Find a file", text: $term, focus: $searching) { … }` |
| `Views/SettingsWindow.swift:116` | `.search("Search settings", text:) { … }`; keep the key presses and `onExitCommand`; delete the `RexIconButton("xmark", "Clear search")` and its `HStack` |
| `LoopflowDesign/Layers/PaletteShell.swift:46` | `.search(placeholder, text: search, focus: $focused)` |
| `Views/WorkMemoryView.swift:203` | `InputField("Note", text: editing.body, lines: .editor, on: \.background).frame(height: 100)`; delete `fieldBackground` |
| `Views/ScopedSettingRow.swift:183` | `InputField.code(definition.title, text: input).frame(minHeight: 65)` |
| `LoopflowTests/DesignCatalog/DesignCatalogView.swift:198` | `InputField.trigger("Search Work", leadingIcon: "magnifyingglass", shortcut: "⌘K") {}`; add one `InputField.code` sample |

Guard (`swift/LoopflowTests/DesignDisciplineTests.swift`): add `LoopflowMac` and the catalog to
`targets`, retitle to "InputField owns SwiftUI text input; Mobile selection tint has one outside
caller". The single-exception assertion stays as is. No magnifier rule is added: removing
`leadingIcon` makes the violation uncompilable, which beats a regex.

`DESIGN.md:190–201`: say every target, drop "that reaches Mobile", add `.code`, drop any mention
of `leadingIcon`/`trailingHint`.

## Constraints

- No Escape-clears behaviour inside `.search`: two of the fields live in sheets where Escape
  must dismiss. Settings keeps its own `onExitCommand`.
- `Search notes`, `work-tree-filter` and `work-memory-search` identifiers stay on the same view.
- `TerminalSearchBar` (`NSSearchField` over Ghostty) is AppKit and out of this rule; untouched.
- `OpenSourceLicenses` and `TaskHTMLView` use read-only `NSTextView`; untouched.

## Delete — do not maintain

- `InputField.init(leadingIcon:trailingHint:)`, the `clearable` var, and the `Keycap(trailingHint)`
  branch. Survives: `Keycap` itself and `InputTrigger`.
- `WorkMemoryView.fieldBackground`.
- Settings' separate "Clear search" button.

## Visual Intent

- **Chrome budget.** No header or pane chrome added. Folds one control: Settings' standalone
  clear button moves inside the field. Adds a 24 pt clear glyph inside seven fields, shown only
  with text.
- **Hierarchy.** Unchanged. Editors drop from `surface` + `borderStrong` (memory) and system
  white (YAML) to the `codeWell` + `border` well, so both recede to control level beneath their
  headings.
- **Surfaces and themes.** `InputField` (`.search`, `.code`, `.editor`), `InputWell`,
  `RexIconButton`. No new colors; focus uses `keyboardFocus`.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots --catalog` and
  `uv run python scripts/loopflow-dev.py screenshots`; inspect in Loopflow Dark, Loopflow Light
  and Terracotta: the outliner header with a typed filter at Compact density (clear button must
  not grow the 24 pt well or clip at the 124 pt minimum width), Settings search with text,
  the memory note editor, a YAML setting open, the command palette with text.

## Demo

Dev build. Type in the Work filter: a clear button appears, click it, the tree returns. Open
Settings, search, see one clear button. Open a YAML setting: mono text in a well with a focus
border. Open Memory, New note: same well.

## Verify

```bash
uv run python scripts/test.py --list     # expect swift and loopflow suites selected
uv run python scripts/test.py swift      # DesignDisciplineTests.everyTextInputIsAnInputField passes over LoopflowMac
```

Break check: paste `TextEditor(text: .constant(""))` into any LoopflowMac view; the guard names
the file and line. Then by hand in the Dev build: type `key: "a" -- b` into a YAML setting and
confirm Apply previews those exact bytes (see questions.md).

## Slices

1. `Controls.swift`: `.search` gains focus and submit, add `.code`, remove `leadingIcon` and
   `trailingHint`. The compiler lists every call site.
2. Fix the nine call sites and the catalog; delete `fieldBackground` and Settings' button.
3. Extend the guard, update `DESIGN.md`.
4. Screenshots, the YAML byte check.

Placement: stays under LOO-1270 in the flow Wave, as filed.
