# 328222 — Mobile InputField literal by default, `.prose()` opt-in

Follow-up from c3a690 (PR #2387) ship-review f1 (choice 1a) and the third patch in the #2378 → #2385 → #2387 typing series. Indivisible change, one PR (~60 lines).

## Outcome & demo

Every Mobile `InputField` keeps words and capitalization as typed by default — matching macOS `InputField` and eliminating the trap where any new command, search, or address field silently rewrote `lf status` → `Lf status`. The four Mobile prose fields explicitly opt into iOS autocorrection and sentence capitalization via `.prose()`.

**Headless acceptance check:**
```bash
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/MachineThemeTests/testInputsAreLiteralUnlessProse \
  -only-testing:LoopflowiOSTests/MachineThemeTests/testFollowUpSelectionOnMobileStage \
  -only-testing:LoopflowiOSTests/MachineThemeTests/testDiffNoteSelectionIncludesTheCodeWell \
  -only-testing:LoopflowiOSTests/SessionChatTests/testFindAndCommandFieldsKeepTypedWords \
  -only-testing:LoopflowiOSTests/SessionTerminalTests/testReplyFieldDisablesAutocorrectionAndAutocapitalization \
  -only-testing:LoopflowiOSTests/MobileTaskCreationTests/testAgentChoiceAcrossThemesAndLargeText
scripts/test_desktop.sh --filter 'DesignDisciplineTests|VerbatimTypingTests'
rg -n '\basTyped\b' swift DESIGN.md   # exits 1 (zero matches)
```
All six iOS tests pass on a disposable Simulator (literal fields assert `autocorrectionType == .no` and `autocapitalizationType == .none`; `.prose()` fields assert `autocorrectionType == .default` and `autocapitalizationType == .sentences`, including mounted `FollowUpForm`, `ChatTurnDiffFile`, and `MobileNewTaskView`; all `InputField`s keep `smartQuotesType == .no`, `smartDashesType == .no`, `smartInsertDeleteType == .no`), Desktop discipline + verbatim tests pass, and exported Simulator screenshots are inspected across Light, Dark, and Terracotta.

## Noun inventory

| Noun | Disposition | Rationale |
|---|---|---|
| `InputField.asTyped()` | **deleted** | Replaced by the default behavior of `InputField`; deleting it removes the opt-in footgun and six caller lines. |
| `InputField.Role.prose` + `.prose() -> InputField` | **collapsed / survives** (new) | Collapses into existing `private enum Role { case plain, prose, search, code }` (no separate `Bool` flag, so `search + prose` and `code + prose` are unrepresentable). Public `.prose() -> InputField` opts a Mobile `InputField` back into UIKit default autocorrection and sentence capitalization; returning `InputField` makes the compiler enforce calling it before `View` modifiers, while `InputField.search`/`InputField.code` return `some View` and reject `.prose()`. |
| `InputField.search` / `InputField.code` | **collapsed** (drops `.asTyped()`) | Inherit literal typing from `InputField` default; `.search` keeps iOS `.submitLabel(.search)` and `.code` keeps `.editor` + `Typography.mono`. Both keep `-> some View` so `.prose()` cannot compile on them. |
| `VerbatimTyping` / `keepTypedText()` | **survives** | Distinct behavior: disables smart quotes, smart dashes, and smart insert/delete on UIKit (`UITextField`/`UITextView`) and automatic quote/dash/text-replacement/spelling-correction on AppKit (`NSTextView`), which SwiftUI modifiers alone do not control. On iOS, `UITextView.keepTypedText()` stays punctuation-only because its sole caller (`ChatComposerInputIOS`) is a prose composer. |
| `DesignDisciplineTests.everyTextInputIsAnInputField` | **survives** (message updated) | Still forbids raw `autocorrectionDisabled`/`textInputAutocapitalization` outside `Controls.swift`; error text updates from `"use InputField.asTyped()"` to `"InputField is literal by default; use .prose() for prose"`. |

Migration-only pieces: none (pure in-repo SwiftUI API change; no persisted data, wire DTO, or CLI migration).

## Source of truth & affected surfaces

**Canonical API:** `InputField` in `swift/LoopflowDesign/Controls/Controls.swift`.

### Implementation probe (iOS 26.2 SDK)

Inspecting `SwiftUI.swiftmodule/arm64-apple-ios-simulator.swiftinterface` confirms:
```swift
@_alwaysEmitIntoClient nonisolated public func autocorrectionDisabled(_ disable: Swift.Bool = true) -> some SwiftUICore.View {
    return disableAutocorrection(disable)
}
```
Calling `.autocorrectionDisabled(false)` passes `Optional(false)` instead of `nil`, which asks UIKit for explicit autocorrection rather than leaving `UITextAutocorrectionType.default` (respecting the device's iOS Auto-Correction setting). Therefore `Controls.swift` must branch on `role == .prose` instead of passing `role != .prose`:

```swift
private enum Role { case plain, prose, search, code }

@ViewBuilder private var input: some View {
    let field = platformControl
        .background { VerbatimTyping().allowsHitTesting(false).accessibilityHidden(true) }
    if let onSubmit, lines != .editor {
        field.onSubmit(onSubmit)
    } else {
        field
    }
}

@ViewBuilder private var platformControl: some View {
    #if os(macOS)
    control.autocorrectionDisabled()
    #else
    if role == .prose {
        control.textSelectionTint()
    } else {
        control
            .textSelectionTint()
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
    }
    #endif
}

/// Keep iOS autocorrection and sentence capitalization for words written to people.
/// macOS keeps automatic correction off for every field.
public func prose() -> InputField {
    var field = self
    field.role = .prose
    return field
}
```

- `role` is static per call site (never mutated via `@State`), so branching in `platformControl` never changes view identity at runtime.
- Keeping `prose` inside `Role` makes `search + prose` and `code + prose` unrepresentable at the data-model level as well as the return-type level.
- On iOS with `role == .prose`: untouched UIKit defaults (`autocorrectionType == .default`, `autocapitalizationType == .sentences`), with `VerbatimTyping` still keeping straight quotes/dashes/spacing.
- On iOS with `role != .prose`: `autocorrectionType == .no`, `autocapitalizationType == .none`, and `VerbatimTyping` off.
- On macOS: `control.autocorrectionDisabled()` unconditionally; `.prose()` is a no-op.

### Every consumer & sibling surface

**Opt into `.prose()` (4 Mobile/shared prose `InputField` sites):**
- `swift/Loopflow/Views/Chat/ChatPageCard.swift:26` — Review page question answers
- `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift:196` — diff note for next message
- `swift/Loopflow/Views/LandedDetail.swift:211` — follow-up / revert reason (`FollowUpForm`)
- `swift/LoopflowiOS/MobileNewTaskView.swift:28` — Work instructions (dictation-heavy; place `.prose()` directly after `InputField(...)`, before `.font(Typography.lede)`)

**Drop `.asTyped()` (6 sites, now literal by default):**
- `swift/LoopflowDesign/Controls/Controls.swift:350` — `InputField.search` (keeps `#if os(iOS) .submitLabel(.search) #endif`)
- `swift/LoopflowDesign/Controls/Controls.swift:360` — `InputField.code` (keeps `-> some View`)
- `swift/Loopflow/Views/Chat/ChatReadingControls.swift:65` — Find in transcript
- `swift/Loopflow/Views/Chat/ChatReadingControls.swift:136` — Find a Chat command
- `swift/LoopflowiOS/TerminalView.swift:139` — terminal Reply
- `swift/LoopflowiOS/MachineConnectionView.swift:207` — Machine address (keeps `.textContentType(.URL)`, `.keyboardType(.URL)`, `.submitLabel(.continue)`)

**Unchanged sibling surfaces:**
- `InputField.search` callers (`PaletteShell`, `HarnessModelSwitcherView`, `MobileListHeading`, macOS views): stay literal by default.
- macOS-only `InputField` callers (`swift/LoopflowMac/**`, `DesignCatalogView.swift`): macOS keeps automatic correction off everywhere; `.prose()` is a no-op there so no macOS-only sites need changes.
- Native editors calling `keepTypedText()` (`ChatComposerInputIOS`, `ChatComposerInputMac`, `TerminalSearchBar`): unchanged. `ChatComposerInputIOS` is a prose-primary `UITextView` that already disables smart punctuation while preserving iOS prose autocorrection.

**Tests & docs:**
- `swift/LoopflowiOSTests/MachineThemeTests.swift`: rename `testInputsKeepStraightPunctuationAndProseAutocorrection` → `testInputsAreLiteralUnlessProse`; `"Title"` expects `.no` / `.none`; `"Note"` and `"Work instructions"` call `.prose()` and assert `.default` / `.sentences`. Also assert `.default` / `.sentences` on the mounted `FollowUpForm` (`testFollowUpSelectionOnMobileStage`) and `ChatTurnDiffFile` (`testDiffNoteSelectionIncludesTheCodeWell`) so production prose sites are directly verified.
- `swift/LoopflowiOSTests/MobileTaskCreationTests.swift`: in `testAgentChoiceAcrossThemesAndLargeText`, assert `autocorrectionType == .default`, `autocapitalizationType == .sentences`, and smart punctuation traits `.no` on the mounted `MobileNewTaskView` `UITextView` inside `capture(sheet, ...)` so the dictation-heavy Work instructions editor is verified in production.
- `swift/LoopflowTests/VerbatimTypingTests.swift`: add `.prose()` on the macOS `"Note"` editor to prove macOS keeps automatic correction off even when `.prose()` is applied.
- `swift/LoopflowTests/DesignDisciplineTests.swift:144`: update reason string; rule itself unchanged.
- `DESIGN.md` (updated in `write-docs`):
  - `InputField` section (lines 208–221): drop `.asTyped()` from Reply, add `.prose()` to Work instructions, state the literal-by-default / `.prose()` opt-in rule (dropping the modifier-ordering prose caveat now enforced by the compiler), and clarify line 220 so `keepTypedText()` no longer claims "the same platform rule" across both platforms — on macOS `NSTextView.keepTypedText()` applies the full macOS literal rule; on Mobile `UITextView.keepTypedText()` preserves straight punctuation and spacing while leaving autocorrection to the editor (used by `ChatComposerInputIOS` for prose).
  - Ground-stacking snippet (line 72): add `.prose()` to `InputField("Note for your next message", ...)` so the prose example matches `ChatTurnDiffCard.swift:196` and the new rule.

### Docs edited

- `DESIGN.md`

## Boundaries & security

- **Latency / scale / recovery:** Zero runtime overhead, zero persistence, zero network or IPC impact.
- **Security and privacy:** No auth, secrets, outbound data, credential forwarding, or untrusted input paths change. `lf security-review` is not needed.

## What goes

- `InputField.asTyped()` method and doc comment in `swift/LoopflowDesign/Controls/Controls.swift`.
- All six `.asTyped()` call-site lines across `Controls.swift`, `ChatReadingControls.swift`, `TerminalView.swift`, and `MachineConnectionView.swift`.
- `DESIGN.md`'s `.asTyped()` example line and `"call .asTyped() before other modifiers"` prose rule.
- `"use InputField.asTyped()"` string in `swift/LoopflowTests/DesignDisciplineTests.swift`.

**Exclusions:** `ChatComposerInputIOS` (native `UITextView`), macOS autocorrection behavior (stays off on every `InputField`), and `DesignCatalogView` (macOS-rendered).

## Visual Intent

- **Chrome budget:** Unchanged — zero chrome added, removed, or resized. `InputField` geometry, wells, borders, and hit targets do not change.
- **Hierarchy:** Unchanged — same typography, surfaces, and focus rings across Desktop and Mobile.
- **Surfaces and themes:** Reuses `InputField` from `LoopflowDesign` across all 24 bundled themes. No color, ground, or selection-tint changes. The only user-visible behavioral difference is the iOS software keyboard's QuickType suggestion bar and initial shift state: present on the four `.prose()` fields, absent on literal fields.
- **Visual verification:** Run `uv run python scripts/test_ios.py --screenshots` on the affected iOS tests (`MachineThemeTests`, `SessionChatTests`, `SessionTerminalTests`) and inspect exported PNGs across `Loopflow Light`, `Loopflow Dark`, and `Terracotta` (plus `Terracotta Light` in `MachineThemeTests`) to confirm zero layout, selection-tint, or focus-ring regressions.

## Passes

Pass 1 complete in `60e257b567` (docs `68bb4d3236`, compress `d684d163b6`). All six Simulator and 18 Desktop tests passed, no `asTyped` references remain in Swift or DESIGN.md, and all 24 captures in `.lf/scratch/screenshots/` were inspected. UIKit traits verify keyboard behavior because the captures omit the system keyboard. Built `concept-review` against `d684d163b6` found all domain and code concepts aligned (`advance`, zero blocking findings).

## Deferred findings

- **`UITextView.keepTypedText(prose:)` unification (separate outcome, only if needed):** `UITextView.keepTypedText()` currently disables smart punctuation only, while `NSTextView.keepTypedText()` disables spelling correction too. Because `ChatComposerInputIOS` is the sole iOS caller and is prose-primary, adding a `prose: Bool = false` parameter now would leave the `false` branch with zero production callers. Revisit only if a literal native `UITextView` is introduced on iOS.
- **`ChatPageCard` mounted iOS trait test (separate outcome, low cost):** `ChatPageCard` question inputs are currently unit-tested in macOS `ChatPageCardTests` (`ReviewComments` state) without a mounted iOS `UIWindow` trait check. Three of the four Mobile prose sites (`FollowUpForm`, `ChatTurnDiffFile`, `MobileNewTaskView`) are verified mounted on iOS; adding a mounted `ChatPageCard` iOS test can wait for a broader Review-page iOS test pass.
- **`SessionChatTests.testComposerKeepsTypedTextVerbatim` prose trait assertion (separate outcome, trivial note):** Currently asserts the three smart-punctuation traits on `ChatComposerInputIOS`; reusing `assertTyping(editor, .prose)` would also pin `autocorrectionType == .default` and `autocapitalizationType == .sentences` in one line.
- **macOS-only prose `InputField`s (`WorkChangesView`, `WorkSessionComposerView`, `WorkMemoryView`):** No changes needed today because macOS ignores `.prose()`. If any of these views are later moved into shared `swift/Loopflow/` for Mobile, add `.prose()` during that move.
