# Open questions

## Assumptions taken (reversible)

- **macOS helper clears all four flags, including automatic spelling correction.** `ChatComposerInputMac` already cleared four and `VerbatimTyping` three. One list means `VerbatimTyping` gains the fourth at layout. SwiftUI rewrites that flag on focus anyway, so `.autocorrectionDisabled()` stays on `InputField`.
- **The terminal find field loses automatic spelling correction too, not only text replacement.** The brief names text replacement. The probe showed spelling correction is also on in that editor, and it rewrites a query the same way. Calling the shared helper clears both; clearing only replacement would need a second list.
- **Hook stays `controlTextDidBeginEditing`, as the brief says.** It fires on the first keystroke rather than on focus, which is early enough for word-boundary substitutions (measured). A cell subclass overriding `setUpFieldEditorAttributes` would act at focus but costs a class for no observable difference.
- **iOS helper is a small public protocol (`VerbatimInput`) adopted by `UITextField` and `UITextView`.** UIKit declares the three traits on each class separately, and Swift cannot call `UITextInputTraits`' optional setters, so one list needs a shared protocol. The alternative is two one-line public wrappers over a private function.
- **Mobile fields with their own autocorrection-off keep it.** `InputField.search`, `InputField.code` and the Machine address field are unchanged apart from the three punctuation traits.
- **Probe files stay in `.lf/scratch/probes/`** for the implement step: `candidate.patch`, `ios-field-probe.patch`, `ios-probe.txt`, `search/main.swift`. None is committed.

## Genuinely open

- None blocks implementation.
