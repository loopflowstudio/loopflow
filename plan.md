# One rule for typed text on every Loopflow input

Follow-up to PR #2374 (`b8b62c2730`). That PR made every Desktop `InputField` and Mobile `.editor` fields keep typed characters. Three gaps were left on purpose and are this Task.

## What to build

After this change a command typed anywhere in Loopflow arrives as typed.

- **Mobile:** every `InputField` keeps straight quotes, double hyphens, and spacing as entered. Today only `.editor` does, so `"Reply"` in the terminal (`.growing`, sent to a shell), `"Note for your next message"` (`.growing`, sent with a Chat message whose composer is already straight) and `"Find in transcript"` (`.one`, cannot match a straight-quoted string) still curl quotes and join dashes. Phone autocorrection stays on for prose; `InputField.search`, `InputField.code` and the Machine address field keep their own autocorrection-off.
- **Desktop:** `"Find in terminal"` stops applying macOS text replacement and automatic spelling correction. It is the last Desktop input that rewrites typing.
- **One definition per platform.** The flag list lives once in `LoopflowDesign` and is called by `VerbatimTyping`, the Chat composer, and (macOS) the terminal find field. Today macOS lists it twice and iOS lists it twice with different contents.

Shape: **indivisible change, one PR**, about 60 changed lines plus tests. No follow-ups planned.

## Demo

- **Mobile:** open a terminal Session, tap `"Reply"`, type `lf worktree create "auth probe" --stack`. Quotes stay straight and `--` stays two hyphens. A misspelled word is still corrected.
- **Desktop:** with a macOS text replacement for `omw` enabled, press ⌘F in a terminal and type `omw `. The query stays `omw`.

Both need a real keyboard. The headless checks below assert the traits that drive the keyboard.

## Data structures and key functions

All in `swift/LoopflowDesign/Controls/VerbatimTyping.swift`. A working candidate is saved at `.lf/scratch/probes/candidate.patch` (applies to `b8b62c2730`; covers everything except `TerminalSearchBar`, `DESIGN.md` and tests).

```swift
// macOS
public extension NSTextView {
    /// No smart quotes, smart dashes, text replacement, or automatic spelling correction.
    func keepTypedText()
}

// iOS — UITextField and UITextView declare the same traits separately,
// and UITextInputTraits' optional setters are not callable from Swift.
@MainActor public protocol VerbatimInput: UIView {
    var smartQuotesType: UITextSmartQuotesType { get set }
    var smartDashesType: UITextSmartDashesType { get set }
    var smartInsertDeleteType: UITextSmartInsertDeleteType { get set }
}
extension UITextField: VerbatimInput {}
extension UITextView: VerbatimInput {}
public extension VerbatimInput {
    /// Sets all three to `.no`; reloads the keyboard if this input is focused and anything changed.
    func keepTypedText()
}
```

Callers:

| Site | Before | After |
| --- | --- | --- |
| `VerbatimTyping.Probe` (macOS `layout()`) | three flags inline | `editor?.keepTypedText()` |
| `VerbatimTyping.Probe` (iOS `layoutSubviews()`, `updateUIView`) | quotes + dashes inline, `apply()` | `editor?.keepTypedText()`; `apply()` goes |
| `VerbatimTyping.Probe.editor(in:)` (iOS) | matches `UITextView` | also matches `UITextField` covering the probe's center; returns `any VerbatimInput` |
| `InputField.input` (iOS) | `.background { if lines == .editor { verbatim } }` | `.background { verbatim }` |
| `ChatComposerInputMac.makeNSView` | four flags inline | `editor.keepTypedText()` |
| `ChatComposerInputIOS.makeUIView` | three traits inline | `view.keepTypedText()` |
| `TerminalSearchBar.controlTextDidBeginEditing` | `applyEditorPalette()` | also `keepTypedText()` on `field.currentEditor()` |

`public` is required: the composers live in `Loopflow` and the find bar in `LoopflowMac`.

Behavior deltas that fall out of sharing the list:
- macOS `VerbatimTyping` now also clears `isAutomaticSpellingCorrectionEnabled` at layout. `InputField` keeps `.autocorrectionDisabled()`, because SwiftUI rewrites that flag on every focus.
- Mobile `InputField` gains `smartInsertDeleteType = .no` (ship-review answer 3a). Pasting a word no longer adds or removes a neighboring space, matching the Chat composer.

## Measured (2026-12-28)

**Mobile, iOS 26.5 Simulator, candidate patch applied** (`.lf/scratch/probes/ios-probe.txt`, probe test in `ios-field-probe.patch`):

| View | quotes / dashes / insert-delete | autocorrection |
| --- | --- | --- |
| raw `TextField` (`UITextField`) | default | default |
| raw `TextField(axis: .vertical)` (`VerticalTextView`) | default | default |
| `InputField` `.growing` (`VerticalTextView`) | `.no` / `.no` / `.no` | default |
| `InputField` `.one` (`UITextField`) | `.no` / `.no` / `.no` | default |
| `InputField.search` (`UITextField`) | `.no` / `.no` / `.no` | `.no` |

Identical after focusing each input, inserting text, and the binding-driven SwiftUI update that follows. SwiftUI does not rewrite these traits on `UITextField`, which was the open risk in the earlier review. The walk does not leak onto the raw neighbors. `testEditorsKeepStraightPunctuationAndProseAutocorrection` still passes.

**Desktop, macOS 26, standalone AppKit probe** (`.lf/scratch/probes/search/main.swift`; `swiftc -O main.swift -o probe && ./probe`):
- `NSSearchField` edits through the window's field editor. With all four `NSAutomatic*Enabled` defaults forced on it reads `repl=true spell=true quote=false dash=false`. Quotes and dashes were never the problem there; replacement and spelling correction are.
- `controlTextDidBeginEditing` does not fire on focus. It fires on the first keystroke, before the text changes (`stringValue == ""`). Replacement and correction act at a word boundary, so clearing on the first keystroke is early enough.
- Once cleared, the flags stay cleared across resign, refocus, and other raw AppKit fields in the same window. The find field is the only editable raw AppKit field in the app, so nothing else is affected.

## Constraints

- No visible change. `VerbatimTyping` stays a zero-ink background with `.allowsHitTesting(false).accessibilityHidden(true)`. Mobile `.one` and `.growing` fields gain one empty `UIView` each.
- `DesignDisciplineTests.everyTextInputIsAnInputField` stays as is: no new raw `TextField`.
- `scripts/check_swift_multiplatform_boundaries.py` must pass; the `#if os` split stays inside `VerbatimTyping.swift`, where it already is.
- `TerminalSearchBar` compiles only under `GHOSTTY_ENABLED`; its test goes with the existing terminal tests in `LoopflowTests`.
- Local keyboard traits only. No credentials, network, wire shapes, or schema. No security review needed.

## How to verify

```bash
# Desktop: fields, editors, composer, find bar
scripts/test_desktop.sh --filter 'SettingsWorkflowTests|SessionChatViewTests|GhosttyTerminalInputTests|DesignDisciplineTests'
uv run python scripts/check_swift_multiplatform_boundaries.py

# Mobile
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests
```

Tests to add or change (each fails if its feature breaks):
- **Mobile, `MachineThemeTests`:** extend `testEditorsKeepStraightPunctuationAndProseAutocorrection` (rename to cover fields) with raw `TextField`, `InputField` `.one`, `.growing(1...6)` and `InputField.search`. Assert the table above after `becomeFirstResponder()` and after `insertText`, including `smartInsertDeleteType` on the editors.
- **Mobile, `SessionChatTests`:** via the existing `hostEditor`, assert the composer's three traits are `.no`. This pins the composer to the shared helper.
- **Desktop, `SessionChatViewTests`:** assert the four flags are off on `ChatComposerInputMac.Editor` with defaults forced on. `enableAutomaticSubstitutions()` is private to `SettingsWorkflowTests`; lift it to a shared test helper rather than copying it.
- **Desktop, `GhosttyTerminalInputTests`:** open the find bar in a window, focus `terminal-find-field`, set replacement and spelling correction on in its editor, `insertText("omw")`, expect both off and the query `omw`.
- Existing `fieldsKeepTypedTextVerbatimWhenFocused` and `editorsKeepTypedTextVerbatimAndOnlyCodeUsesMono` keep passing unchanged.

Manual, not automated: live text-replacement expansion on macOS and live curling on an iOS keyboard.

## Delete — do not maintain

- `VerbatimTyping.Probe.apply()` on iOS and its inline guard. The helper owns the changed-then-reload logic.
- The inline flag lists in `ChatComposerInputMac.swift:275-278`, `ChatComposerInputIOS.swift:89-91`, and both halves of `VerbatimTyping.swift`.
- `if lines == .editor` in `InputField.input`.
- The `DESIGN.md` sentence "`.one` and `.growing` keep the keyboard's punctuation settings." Replace the Mobile bullet with: every Mobile `InputField` keeps straight quotes, double hyphens and spacing as typed, while prose autocorrection stays on.

Must survive: `.autocorrectionDisabled()` on macOS `InputField`; iOS `InputField.search` / `.code` autocorrection and capitalization modifiers; `applyEditorPalette()` in the find bar; the `editor === shared` assertion in `SettingsWorkflowTests`.

## Slices

1. **Shared helper + Mobile widening.** Apply `candidate.patch`, extend the Mobile test. Riskiest part; already measured green.
2. **Composer tests** on both platforms.
3. **Terminal find bar** hook and test.
4. **`DESIGN.md`** Mobile bullet.

Placement: this Task under LOO-1270, Wave `flow`, as filed.

## Visual Intent

- **Chrome budget.** Nothing added, folded, or removed. `WindowHeader`, `PaneHeader`, the composer and the terminal find bar keep their heights.
- **Hierarchy.** Unchanged; nothing new draws.
- **Surfaces and themes.** Reuses `InputField`, `VerbatimTyping` and the existing find bar. No new primitives, tokens, or colors in any theme.
- **Visual verification.** Expect pixel-identical captures; inspect Dark, Light and Terracotta:
  - `uv run python scripts/loopflow-dev.py screenshots --catalog` (Design Catalog inputs)
  - `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/MachineThemeTests` (Mobile fields, follow-up form, New Work)
