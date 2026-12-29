# Open questions

## Assumptions taken (reversible)

- **macOS helper clears all four flags, including automatic spelling correction.** `ChatComposerInputMac` already cleared four and `VerbatimTyping` three. One list means `VerbatimTyping` gains the fourth at layout. SwiftUI rewrites that flag on focus anyway, so `.autocorrectionDisabled()` stays on `InputField`.
- **The terminal find field loses automatic spelling correction too, not only text replacement.** The brief names text replacement. The AppKit probe showed spelling correction is also on in that editor and rewrites queries the same way. Calling `keepTypedText()` clears all four; clearing only replacement would require a second list.
- **Hook stays `controlTextDidBeginEditing`, as the brief says.** It fires on the first keystroke before `stringValue` changes, which is early enough for word-boundary substitutions (measured). A cell subclass overriding `setUpFieldEditorAttributes` would act at focus but adds a class for no observable difference.
- **iOS keeps `NativeInput` file-private and exposes only `UITextView.keepTypedText()`.** `UITextField.keepTypedText()` was dropped at concept review: nothing calls it, since SwiftUI-backed `UITextField`s are reached by the probe through the private helper. The earlier design candidate exported `public protocol VerbatimInput: UIView`; narrowing it to `private protocol NativeInput` inside `VerbatimTyping.swift` keeps the flag list in one place while adding zero new public types to `LoopflowDesign` (matching `public extension NSTextView` on macOS).
- **Desktop verbatim typing tests live together in headless `VerbatimTypingTests.swift` (`@Suite("Verbatim typing", .serialized)`).** Putting the `TerminalSearchBar` test in `GhosttyTerminalInputTests` would skip it under headless `scripts/test_desktop.sh` / CI because that suite carries `.requiresDisplay`, and spreading `UserDefaults.argumentDomain` mutations across non-serialized suites would risk parallel test flakes.
- **Mobile fields with their own autocorrection-off keep it.** `InputField.search`, `InputField.code`, and the Machine address field are unchanged apart from the three punctuation traits.
- **Terminal Find keeps its palette timing.** The requirement to keep `applyEditorPalette()` covers its behavior. Theme changes still update the current editor’s colors. Editing begins with one lookup for both the palette and typing flags.
- **Probe files stay uncommitted in `.lf/scratch/probes/`** (`ios-probe.txt`, `ios-field-probe.patch`, `search/main.swift`, and earlier `candidate.patch`).

## Genuinely open

- None blocks implementation.
