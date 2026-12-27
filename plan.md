# One rule for what a `theme:` declaration draws

Task 638dab. Indivisible change, one PR, roughly 150 lines moved or rewritten.
Flow: `desktop` (touches `swift/`; no new views).

## The problem, observed at 96b6abc7b2

Given the same `theme:` text and the same files, Desktop and Mobile can draw
different colors. Each surface carries its own switch over `ThemeChoice`:

- Desktop: `AppearanceStore.selection(from:)` plus `update(_:)`
  (`swift/LoopflowMac/Design/AppearanceStore.swift`)
- Mobile: `MachineThemeAnswer.resolved()`
  (`swift/LoopflowMobile/MachineThemeAnswer.swift`)

| Declaration | Desktop today | Mobile today |
| --- | --- | --- |
| `Onxy` (unknown single) | whole declaration rejected; keeps whatever drew before (Loopflow Light/Dark after a relaunch); notice | Loopflow Light/Dark, following the phone |
| `light:Folio,dark:Onxy` | whole declaration rejected, so the valid `Folio` is ignored too | Folio in light, Loopflow Dark in dark |
| a name whose file parses but fails `readabilityErrors` | selection adopts the name, drawing keeps the previous theme, notice lists the errors; after a relaunch draws the system-side Loopflow default even when the single name pinned the other side | Loopflow default for that side; single name follows the phone |
| `Fig` (known single) | pins Fig in both system appearances by setting mode from `isDark` | returns Fig for both sides |

Desktop's answer depends on session history: the same config draws one thing
before a relaunch and another after. Mobile has no history to keep, so the
only rule both can share is a pure function of the declaration and the files.

## What to build

One function in `LoopflowDesign` owns the answer. Both surfaces call it and
neither switches over `ThemeChoice` again.

The rule, in words:

1. A name draws its theme when the library resolves it (yours, then built-in,
   then Ghostty) and the theme has no readability errors.
2. A pair side that does not draw uses Loopflow's theme for that side. The
   other side is unaffected.
3. A single name draws in both system appearances.
4. A single name that resolves but is unreadable keeps its side: Loopflow Dark
   in both appearances for a dark theme, Loopflow Light for a light one.
5. A single name nothing resolves has no side, so it follows the system with
   Loopflow Light and Loopflow Dark.
6. No declaration, or blank text, is Loopflow Light and Loopflow Dark
   following the system, with no problem.

Desktop keeps saying what went wrong in Settings → Appearance; Mobile stays
silent, as documented ("Fix the file in Desktop's Appearance pane").

## Data structures

`swift/LoopflowDesign/Tokens/ThemeChoice.swift`:

```swift
public extension ThemeChoice {
    /// A declared name that is not what draws.
    enum Problem: Equatable, Sendable {
        case unknown(String)
        case unreadable(String, [String])   // name, its readabilityErrors
    }

    /// What a declaration draws. Pure in the declaration and the library.
    struct Resolved: Equatable, Sendable {
        public let light: ThemeDefinition
        public let dark: ThemeDefinition
        /// False when one name pins both appearances.
        public let followsSystem: Bool
        public let problems: [Problem]      // light before dark
        public func theme(dark: Bool) -> ThemeDefinition
    }

    /// The raw `theme:` text, nil or blank included.
    static func resolve(_ declaration: String?, in library: ThemeLibrary) -> Resolved
}
```

`ThemeLibrary.resolve(_:)` stays as is: the chooser and editor need unreadable
themes so a person can open and fix them. Readability is the resolver's check.

`AppearanceMode` lives in `Loopflow`, which depends on `LoopflowDesign`, so
the shared result says `followsSystem` and Desktop derives its mode:
`followsSystem ? .system : (light.isDark ? .dark : .light)`.

## Key changes

**Mobile.** `MachineThemeAnswer.resolved()` builds the library from the sent
files and returns `ThemeChoice.resolve(file.text, in: library)`.
`MachineConnection` stores the `Resolved` instead of a tuple.

**Desktop.** `AppearanceStore`:

- `reload()` calls `ThemeChoice.resolve(answer.file.text, in: library)`.
  Selection: `mode` from `followsSystem`; each declared name the library
  resolves is kept (unreadable included, so the editor can reach it); an
  unknown name takes that side's default. For a single name the other side
  keeps its in-session value, as now. Problems become the notice.
- `resolved(_:in:)` becomes
  `ThemeChoice.resolve(choice.configValue, in: library).theme(dark: systemDark)`.
  Every non-draft draw then goes through the text the Machine serves Mobile.
- `update(_:)` keeps its readability guard for draft previews only
  (`unreadableEditsKeepTheLastAppearanceAndDisableApply` stays green).
- Notice copy. Unknown: `No theme named “Onxy”: using Loopflow Dark. Fix
  theme: in <config> with a built-in name or a file in <themes>.` — the
  existing sentence with "keeping X" replaced, because nothing is kept any
  more. Unreadable: `Mine: <error>` per error, the `draftErrors` format.

## Delete — do not maintain

- `AppearanceStore.selection(from:)` and its `Result<_, ThemeError>` — the
  reject-whole-declaration path and "keeps the last good choice" doc comment.
- The `readable` closure and `switch` in `MachineThemeAnswer.resolved()`.
- The `(light:dark:)` tuple in `MachineConnection`.
- Test `outsideEditsReloadAndUnknownNamesKeepTheLastGoodTheme`'s last-good
  expectation; it becomes the Loopflow-default expectation below.
- README line "Mobile uses Loopflow Light or Loopflow Dark for that side" is
  rewritten as one rule for both surfaces, placed above the Mobile section.

Must survive: `ThemeChoice.parse` and `tests/fixtures/dto/theme_choices.json`
(Rust's `names` mirrors it to pick files); the wire shape of `config.theme`;
in-session memory of both sides' names; draft preview behaviour.

## Constraints

- No wire, Rust, or migration change. No `release/unreleased/` note.
- No new views or controls. The notice stays the existing `Text` in
  `ThemeChooser`.
- Built-ins are asserted readable at load, so a fallback always draws.

## Demo

On Desktop, with system appearance dark, hand-edit `~/.lf/config.yaml` to
`theme: light:Folio,dark:Onxy`. Within a second the window draws Loopflow
Dark and Settings → Appearance says no theme is named “Onxy”. Switch the
system to light: Folio. Open Loopflow Mobile paired to that Machine: the same
two themes in the same two appearances. Today Desktop ignores Folio.

## How to verify

```bash
cd swift && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  swift test --filter 'ThemeChoiceTests|MachineThemeAnswerTests|ThemeTests' < /dev/null
```

- `ThemeChoiceTests` (new, pure, no server): one table over rules 1–6 —
  declaration, library → `light.name`, `dark.name`, `followsSystem`,
  `problems`. Includes a dark name in the light slot and `light:A,dark:A`.
- Parity (in `ThemeTests`, next to the existing `MachineThemeAnswer` decode
  at `catppuccinLattePreviewsAndSavesItsRepairs`): for `Onxy`,
  `light:Folio,dark:Onxy`, an unreadable personal file as single and as one
  side, and `Fig`, load an `AppearanceStore` at `systemDark` false and true
  and expect `effectiveTheme == answer.resolved().theme(dark:)` from the same
  server's `config.theme`. This test fails on main for the first four.
- The renamed unknown-name test expects Loopflow Dark at `systemDark: true`,
  the notice naming “Onxy” and the config path, and recovery on the next
  valid edit.

## Slices

1. `ThemeChoice.resolve` plus `ThemeChoiceTests`. All risk in the rule lives
   here.
2. Mobile onto it; `MachineThemeAnswerTests` unchanged and green.
3. Desktop onto it, deletions, the parity test, notice copy.
4. `swift/LoopflowDesign/Themes/README.md`: one fallback rule for both
   surfaces.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed.
- **Hierarchy.** Unchanged; the notice remains one line of existing text
  above the chooser.
- **Surfaces and themes.** No new primitives. The only visible change is
  which bundled theme draws when a declared name cannot.
- **Visual verification.** Screenshot Settings → Appearance with
  `theme: light:Folio,dark:Onxy` in both system appearances and inspect the
  PNGs (Loopflow Dark with the notice; Folio with the notice) before
  publishing.

## Placement

Already under LOO-1270 in Wave `flow`. No follow-ups to file.
