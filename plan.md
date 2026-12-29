# Unify verbatim typing across Mobile InputFields, Chat composers, and TerminalSearchBar

Follow-up to PR #2374 (`b8b62c2730`), covering ship-review items `f1 + f2 + q3` (`1a + 2a + 3a`). Land as one indivisible PR (~60 production lines plus tests).

## Outcome & demo

After this change, typed commands arrive intact in every Loopflow text input on Desktop and Mobile, driven by one shared helper per platform in `LoopflowDesign`.

- **Mobile:** every `InputField` (`.one`, `.growing`, `.editor`, `.search`, `.code`) keeps straight quotes, double hyphens, and spacing (`smartQuotesType`, `smartDashesType`, `smartInsertDeleteType` all `.no`). Prose fields keep phone autocorrection on; `InputField.search`, `InputField.code`, and the Machine address field keep their own autocorrection-off.
- **Desktop:** `"Find in terminal"` (`TerminalSearchBar`, behind `GHOSTTY_ENABLED`) disables macOS text replacement, automatic spelling correction, smart quotes, and smart dashes in `controlTextDidBeginEditing`. It is the last editable AppKit input outside `InputField` and `ChatComposerInputMac`.
- **One definition per platform:** `keepTypedText()` in `swift/LoopflowDesign/Controls/VerbatimTyping.swift` owns the macOS four-flag list and the iOS three-trait list for `VerbatimTyping`, both Chat composers, and `TerminalSearchBar`.
- **What the name covers:** on macOS `keepTypedText()` is the whole rule (punctuation, text replacement, spelling correction). On Mobile it is the punctuation half only; autocorrection is a second, per-field rule that stays with `InputField.search`, `InputField.code`, and the Machine address field.

### Demo

- **Interactive — Mobile:** open a terminal Session, tap `"Reply"` (`.growing`), and type `lf worktree create "auth probe" --stack`. Quotes stay straight and `--` stays two hyphens, while a misspelled prose word still autocorrects.
- **Interactive — Desktop:** with macOS text replacement enabled for `omw`, press `⌘F` in a terminal and type `omw `. The query stays `omw`.
- **Headless acceptance checks** (live OS text expansion and iOS keyboard curling require a real keyboard; these verify every trait and field-editor hook headlessly):
  ```bash
  scripts/test_desktop.sh --filter 'VerbatimTypingTests|DesignDisciplineTests'
  uv run python scripts/check_swift_multiplatform_boundaries.py
  uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests/testInputsKeepStraightPunctuationAndProseAutocorrection -only-testing:LoopflowiOSTests/SessionChatTests/testComposerKeepsTypedTextVerbatim
  ```

## Noun inventory

| Noun | Disposition | Reason |
| --- | --- | --- |
| `NSTextView.keepTypedText()` | **survives** | Canonical macOS method on existing AppKit type; clears all 4 substitution flags for `VerbatimTyping`, `ChatComposerInputMac`, and `TerminalSearchBar`. |
| `UITextView.keepTypedText()` | **survives** | The one public iOS spelling; its only outside caller is `ChatComposerInputIOS`. Forwards to the file-private `VerbatimInput.applyVerbatimTyping()` so `LoopflowDesign` exports zero new protocols. |
| `UITextField.keepTypedText()` | **deleted** (concept review) | No caller: the only `UITextField`s are SwiftUI-backed and reached by `VerbatimTyping.Probe` through the private helper. A public method nobody calls is a second spelling of the same rule. Add it when a hand-built `UITextField` exists. |
| `public protocol VerbatimInput` (from `design` candidate patch) | **collapsed** | Narrowed to `private protocol VerbatimInput: UIView` inside `VerbatimTyping.swift`. No external caller needs an existential; `ChatComposerInputIOS` already holds concrete `UITextView`. |
| `VerbatimTyping` & `VerbatimTyping.Probe` | **survives** | Zero-ink SwiftUI background probe that locates the covering backing `NSTextView`/`NSTextField` field editor or `UITextView`/`UITextField` and applies verbatim typing. |
| `VerbatimTyping.Probe.apply()` (iOS) | **deleted** | Collapsed into `VerbatimInput.applyVerbatimTyping()`. |
| `NativeTextView` typealias in `VerbatimTyping.swift` | **collapsed** | Renamed to `NativeInput` (`NSTextView` on macOS, `any VerbatimInput` on iOS). |
| `if lines == .editor` gate in `InputField.input` (iOS) | **deleted** | Every Mobile `InputField` mounts `VerbatimTyping`. |
| Inline substitution flag lists (`ChatComposerInputMac`, `ChatComposerInputIOS`, `VerbatimTyping.Probe`) | **deleted** | Replaced by `keepTypedText()` / `applyVerbatimTyping()`. |
| `InputField` `.autocorrectionDisabled()` (macOS) | **survives** | SwiftUI rewrites `isAutomaticSpellingCorrectionEnabled` on focus, so layout-time `keepTypedText()` alone is insufficient for macOS `InputField`. |
| `InputField.search` / `InputField.code` autocorrection & autocapitalization modifiers (iOS) | **survives** | Distinct from punctuation traits; prose fields keep autocorrection on. |
| `TerminalSearchBar.controlTextDidBeginEditing` | **survives** | Calls `(field.currentEditor() as? NSTextView)?.keepTypedText()` beside `applyEditorPalette()`. |
| `VerbatimTypingTests` (new headless macOS test suite) | **survives** | Consolidates all macOS verbatim typing tests (`InputField`, `ChatComposerInputMac`, `TerminalSearchBar`) in one `.serialized` headless suite with one `enableAutomaticSubstitutions()` helper, eliminating cross-suite `UserDefaults.argumentDomain` races and avoiding `.requiresDisplay`. |

Migration-only pieces: none.

## Source of truth & affected surfaces

Canonical API in `swift/LoopflowDesign/Controls/VerbatimTyping.swift`:

```swift
#if os(macOS)
private typealias NativeView = NSView
private typealias NativeInput = NSTextView

public extension NSTextView {
    /// Keeps the characters typed: no smart quotes, smart dashes, text
    /// replacement, or automatic spelling correction.
    func keepTypedText() {
        isAutomaticQuoteSubstitutionEnabled = false
        isAutomaticDashSubstitutionEnabled = false
        isAutomaticTextReplacementEnabled = false
        isAutomaticSpellingCorrectionEnabled = false
    }
}
#else
private typealias NativeView = UIView
private typealias NativeInput = any VerbatimInput

@MainActor private protocol VerbatimInput: UIView {
    var smartQuotesType: UITextSmartQuotesType { get set }
    var smartDashesType: UITextSmartDashesType { get set }
    var smartInsertDeleteType: UITextSmartInsertDeleteType { get set }
}
extension UITextField: VerbatimInput {}
extension UITextView: VerbatimInput {}

private extension VerbatimInput {
    func applyVerbatimTyping() {
        guard smartQuotesType != .no || smartDashesType != .no || smartInsertDeleteType != .no else { return }
        smartQuotesType = .no
        smartDashesType = .no
        smartInsertDeleteType = .no
        if isFirstResponder { reloadInputViews() }
    }
}

public extension UITextView {
    /// Keeps the characters typed: straight quotes, double hyphens, and the
    /// spaces as entered. Autocorrection stays with the caller.
    func keepTypedText() { applyVerbatimTyping() }
}
#endif
```

### Affected consumers (complete audit of editable text inputs in `swift/`)

`DesignDisciplineTests.everyTextInputIsAnInputField` guarantees every SwiftUI text input goes through `InputField`. The only native AppKit/UIKit editable inputs outside `InputField` are the two Chat composers and `TerminalSearchBar`.

| Surface | File | Change |
| --- | --- | --- |
| SwiftUI inputs (Desktop + Mobile) | `swift/LoopflowDesign/Controls/VerbatimTyping.swift` | macOS `Probe.layout()` calls `editor?.keepTypedText()`; iOS `Probe` calls `editor?.applyVerbatimTyping()` and matches `UITextField` alongside editable `UITextView`. |
| Mobile `InputField` | `swift/LoopflowDesign/Controls/Controls.swift` | Drop `if lines == .editor`; attach `.background { verbatim }` to all iOS `InputField` variants. |
| Desktop Chat composer | `swift/Loopflow/Views/Chat/ChatComposerInputMac.swift` | Replace 4 inline flags in `makeNSView` with `editor.keepTypedText()`. |
| Mobile Chat composer | `swift/Loopflow/Views/Chat/ChatComposerInputIOS.swift` | Replace 3 inline traits in `makeUIView` with `view.keepTypedText()`. |
| Desktop terminal find bar | `swift/LoopflowMac/Services/Ghostty/TerminalSearchBar.swift` | In `controlTextDidBeginEditing`, call `(field.currentEditor() as? NSTextView)?.keepTypedText()` after `applyEditorPalette()`. |
| Design system doc | `DESIGN.md` | Updated in place (docs step): every Mobile `InputField` keeps straight quotes, double hyphens, and spacing while prose fields keep autocorrection (alongside the macOS bullet so the two platforms differ only in autocorrection), `InputField.search` notes Mobile autocorrection/autocapitalization off, and native editors outside `InputField` document `keepTypedText()`. |

### Behavior deltas from unifying the list

- **macOS `VerbatimTyping`:** also clears `isAutomaticSpellingCorrectionEnabled` at layout. `InputField` keeps `.autocorrectionDisabled()` because SwiftUI resets spelling correction on focus.
- **Mobile `InputField`:** gains `smartInsertDeleteType = .no` (matches `ChatComposerInputIOS`; pasting a word no longer inserts or deletes neighboring spaces).
- **`TerminalSearchBar`:** clears `isAutomaticSpellingCorrectionEnabled` alongside text replacement, quotes, and dashes.

### Absent / error states

- If `VerbatimTyping.Probe` has empty bounds or cannot locate a covering `NSTextView`/`NSTextField`/`UITextView`/`UITextField` (for example if a future OS changes SwiftUI's backing hierarchy), `editor` returns `nil` and safely no-ops rather than crashing; the UI tests assert the traits on every `InputField` mode to catch any hierarchy regression.
- If `TerminalSearchBar.field.currentEditor()` is `nil` or not an `NSTextView`, optional chaining safely no-ops.

### Verified probe results (2026-12-28)

- **iOS 26.5 Simulator** (`.lf/scratch/probes/ios-probe.txt`):
  - Raw `TextField` (`UITextField`) and raw `TextField(axis: .vertical)` (`VerticalTextView`): all traits stay `.default` (no bleed from adjacent `InputField` probes).
  - `InputField` `.one` (`UITextField`), `.growing(1...6)` (`VerticalTextView`), and `.editor` (`UITextView`): `smartQuotesType = .no`, `smartDashesType = .no`, `smartInsertDeleteType = .no`; `autocorrectionType = .default`.
  - `InputField.search` (`UITextField`): all three `.no` plus `autocorrectionType = .no`.
  - Traits stay `.no` across `becomeFirstResponder()`, `insertText(...)`, and the SwiftUI binding update that follows.
- **macOS 26 AppKit probe** (`.lf/scratch/probes/search/main.swift`):
  - `NSSearchField` uses the window's field editor; with all four `NSAutomatic*Enabled` defaults forced on it starts with `repl=true spell=true quote=false dash=false`.
  - `controlTextDidBeginEditing` fires on the first edit before `field.stringValue` changes (`text=""`), clearing all four flags before any word-boundary substitution can run, and the cleared flags persist across resign/refocus.

## Boundaries & security

- **Performance & layout stability:** `keepTypedText()` is O(1) property assignment. On iOS, `applyVerbatimTyping()` returns early when all three traits are already `.no`, so repeated `layoutSubviews()` / `updateUIView` passes never call `reloadInputViews()` spuriously. `VerbatimTyping` adds one empty zero-ink `.allowsHitTesting(false).accessibilityHidden(true)` `UIView` per `.one`/`.growing` Mobile `InputField`.
- **Module & build boundaries:** `#if os(macOS) ... #else ... #endif` stays in `VerbatimTyping.swift` (zero new platform imports or unbalanced `#if` blocks); `TerminalSearchBar` stays behind `#if GHOSTTY_ENABLED`; the new `swift/LoopflowTests/VerbatimTypingTests.swift` is wholly wrapped in `#if os(macOS) ... #endif` (matching `TerminalPolishTests.swift`) so `scripts/check_swift_multiplatform_boundaries.py` passes cleanly.
- **Headless test isolation:** `GhosttyTerminalInputTests` is tagged `.requiresDisplay` and skipped in headless `scripts/test_desktop.sh` / CI. `TerminalSearchBar` needs no Metal surface or WindowServer (`GhosttyMetalView(terminal:)` mounts in an `NSWindow` headlessly, as in `TerminalPolishTests`), so testing it inside headless `VerbatimTypingTests` (`#if canImport(GhosttyKit)`) guarantees it executes in CI. Moving the two existing `SettingsWorkflowTests` verbatim tests into `@Suite("Verbatim typing", .serialized)` alongside the composer and find-bar tests keeps every `UserDefaults.argumentDomain` mutation serialized in one suite.
- **Security and privacy:** local OS keyboard traits only. No auth, secrets, network traffic, wire DTOs, schema, or untrusted input paths change. No `lf security-review` needed.

## What goes

### Deleted in this change

- `VerbatimTyping.Probe.apply()` on iOS and its inline guard (`swift/LoopflowDesign/Controls/VerbatimTyping.swift`).
- Inline substitution flag lists in `ChatComposerInputMac.swift:275-278`, `ChatComposerInputIOS.swift:89-91`, and both halves of `VerbatimTyping.swift`.
- `if lines == .editor` in `InputField.input` (`swift/LoopflowDesign/Controls/Controls.swift:311`).
- Outdated `DESIGN.md` sentence `"`.one` and `.growing` keep the keyboard's punctuation settings."`
- `enableAutomaticSubstitutions()`, `fieldsKeepTypedTextVerbatimWhenFocused`, and `editorsKeepTypedTextVerbatimAndOnlyCodeUsesMono` from `SettingsWorkflowTests.swift` (moved whole into `VerbatimTypingTests.swift`, preserving every assertion including `editor === shared`).

### Must survive

- `.autocorrectionDisabled()` on macOS `InputField`.
- iOS `InputField.search` and `InputField.code` autocorrection and autocapitalization modifiers.
- `applyEditorPalette()` in `TerminalSearchBar`.
- `DesignDisciplineTests.everyTextInputIsAnInputField` unchanged.

### Exclusions

- `.lf/scratch/probes/*` stay uncommitted scratch artifacts (note: `candidate.patch` used `public protocol VerbatimInput`; implement with `private protocol VerbatimInput` per the API above rather than applying `candidate.patch` verbatim).
- No changes to Rust, wire DTOs, SQLite schema, or spell-check underlines (`isContinuousSpellCheckingEnabled`).

## Passes

### Pass 1 — Shared `keepTypedText()` helper + Mobile widening & tests

Start with the highest-risk surface (iOS `UITextField` matching across `.one`, `.growing`, `.search`, `.editor`, and `.code`).

- Update `swift/LoopflowDesign/Controls/VerbatimTyping.swift` with `NSTextView.keepTypedText()`, file-private `VerbatimInput` (conformed by `UITextField` and `UITextView`), public `UITextView.keepTypedText()` only, and `UITextField` matching in `Probe.editor(in:)`.
- Remove `if lines == .editor` in `swift/LoopflowDesign/Controls/Controls.swift`.
- Wire `ChatComposerInputIOS.makeUIView` to `view.keepTypedText()`.
- Rename/extend `MachineThemeTests.testEditorsKeepStraightPunctuationAndProseAutocorrection` → `testInputsKeepStraightPunctuationAndProseAutocorrection` to cover raw `TextField`, raw vertical `TextField`, `InputField` `.one`, `.growing(1...6)`, `.editor`, `InputField.search`, and `InputField.code` after `becomeFirstResponder()` and `insertText(...)`, asserting all three traits (`smartQuotesType`, `smartDashesType`, `smartInsertDeleteType`) and `autocorrectionType`.
- Add `SessionChatTests.testComposerKeepsTypedTextVerbatim` via `hostEditor` asserting all three traits are `.no`.
- Run `uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MachineThemeTests -only-testing:LoopflowiOSTests/SessionChatTests/testComposerKeepsTypedTextVerbatim`.

### Pass 2 — Desktop wiring, headless `VerbatimTypingTests`, `DESIGN.md`, and visual verification

- Wire `ChatComposerInputMac.makeNSView` to `editor.keepTypedText()`.
- Wire `TerminalSearchBar.controlTextDidBeginEditing` to call `(field.currentEditor() as? NSTextView)?.keepTypedText()` after `applyEditorPalette()`.
- Create `swift/LoopflowTests/VerbatimTypingTests.swift` (`#if os(macOS)`, `@Suite("Verbatim typing", .serialized) @MainActor`) containing:
  - Moved `fieldsKeepTypedTextVerbatimWhenFocused` (`.one` and `.growing(1...6)`, keeping `editor === shared` and `isContinuousSpellCheckingEnabled`) and `editorsKeepTypedTextVerbatimAndOnlyCodeUsesMono`.
  - New `composerKeepsTypedTextVerbatim` mounting `ChatComposerInputMac` with automatic substitutions enabled in `UserDefaults.argumentDomain` and asserting all four flags are `false`.
  - New `#if canImport(GhosttyKit)` `terminalFindBarKeepsTypedTextVerbatim` mounting `GhosttyMetalView` + `TerminalSearchBar` headlessly in an `NSWindow`, focusing `terminal-find-field`, setting all four substitution flags `true` on `field.currentEditor()`, calling `insertText("omw", ...)`, and asserting all four flags are `false` and `terminal.searchBar.query == "omw"`.
- Verify `DESIGN.md` still matches the built code (edited in place during `write-docs`).
- Run:
  - `scripts/test_desktop.sh --filter 'VerbatimTypingTests|SettingsWorkflowTests|DesignDisciplineTests|DesignRatchetTests'`
  - `uv run python scripts/check_swift_multiplatform_boundaries.py`
  - Screenshot inspection across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (Visual Intent below).

## Visual Intent

- **Chrome budget.** Nothing added, folded, or removed. `WindowHeader`, `PaneHeader`, the Chat composer, and `TerminalSearchBar` keep their exact heights and control counts.
- **Hierarchy.** Unchanged; `VerbatimTyping` draws zero ink, takes no hits, and stays accessibility-hidden.
- **Surfaces and themes.** Reuses `InputField`, `VerbatimTyping`, `ChatComposerInput*`, and `TerminalSearchBar`. Zero new primitives, tokens, colors, or theme changes across all 24 themes.
- **Visual verification.** Expect pixel-identical captures; render and inspect Dark, Light, and Terracotta PNGs before publishing:
  - `uv run python scripts/loopflow-dev.py screenshots --catalog` (Design Catalog inputs)
  - `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/MachineThemeTests` (Mobile fields, follow-up form, New Work)

## Review targets

Set by the plan-stage concept review (2026-12-28); the built review checks each against `HEAD`.

1. **One flag list per platform.** Outside tests, `grep -rnE 'isAutomatic\w+Enabled = false|smart\w+Type = \.no' swift` matches only `swift/LoopflowDesign/Controls/VerbatimTyping.swift`.
2. **Every public spelling has a caller.** `LoopflowDesign` gains exactly `NSTextView.keepTypedText()` (called by `ChatComposerInputMac` and `TerminalSearchBar`) and `UITextView.keepTypedText()` (called by `ChatComposerInputIOS`). No public protocol, no `UITextField.keepTypedText()`.
3. **Every Mobile `InputField` mode is asserted.** `testInputsKeepStraightPunctuationAndProseAutocorrection` checks all three traits on `.one`, `.growing`, `.editor`, `.search`, `.code` after focus and `insertText`, and that a raw `TextField` beside them stays `.default`.
4. **The find-bar test runs headless.** `terminalFindBarKeepsTypedTextVerbatim` sits in a suite without `.requiresDisplay` and appears in `scripts/test_desktop.sh --filter VerbatimTypingTests` output.

## Edited docs

- `DESIGN.md`

## Deferred findings

For `ship-review`. None blocks this change.

- **Mobile "Reply" is classed as prose.** `TerminalView`'s `InputField("Reply", …, lines: .growing(1...6))` keeps autocorrection, so `lf` typed there can still be rewritten by the keyboard even though quotes and `--` survive. Recorded direction is that prose keeps autocorrection; a field that mostly receives commands may want `.autocorrectionDisabled()` at the call site. Separate outcome, one line, needs a decision on what Reply is for.
- **macOS single-line fields share one field editor per window.** `VerbatimTyping.Probe`, SwiftUI's `.autocorrectionDisabled()`, and `TerminalSearchBar` each write the same four flags on that shared `NSTextView`, at layout, at focus, and at first edit. A window-level field editor with the flags off would be one owner for every `NSTextField`; SwiftUI owns the window delegate, so the cost is unknown. Note only.
- **Review page `<textarea>` answers** (`data-question` in `TaskHTMLView` / `MobileReviewPage`) are web content and outside `InputField`. Whether WebKit applies smart punctuation there is unmeasured. Note only.
