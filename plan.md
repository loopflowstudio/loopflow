# 328222 — Mobile InputField literal by default, `.prose()` opt-in

Indivisible change, one PR (~60 lines). Follow-up to c3a690 / #2387 ship-review f1, choice 1a.

## Problem (observed)

#2387 made literal typing opt-in: `InputField.asTyped()` on iOS disables autocapitalization and
autocorrection, and four call sites plus `.search`/`.code` remember to call it. A new plain field on
iPhone still rewrites `lf status` → `Lf status` unless its author remembers. macOS already disables
automatic correction on every `InputField` (`Controls.swift` `input`), so the platforms disagree on the
default. Literal is the common case on Mobile (find, commands, Reply, Machine address, search, YAML);
prose is the exception: four sites.

## What to build

Flip the default. On iOS, every `InputField` disables autocapitalization and autocorrection unless the
caller opts in with `.prose()`. `asTyped()` is deleted — the behavior it named becomes the absence of a call.

### Data structure

One stored flag on `InputField` (next to `role`):

```swift
private var prose = false
```

Applied inside `input`, iOS branch only:

```swift
#if os(macOS)
.autocorrectionDisabled()
#else
.textSelectionTint()
.textInputAutocapitalization(prose ? .sentences : .never)
.autocorrectionDisabled(!prose)
#endif
```

(`.sentences` is UIKit's default for text fields, so prose fields see no change from today.)

### Key function

```swift
/// Keep autocorrection and sentence capitalization on Mobile for words written to people.
/// macOS keeps automatic correction off for every field.
public func prose() -> InputField { var field = self; field.prose = true; return field }
```

Returns `InputField`, not `some View`, so it must come first in the modifier chain — the compiler
enforces the ordering rule DESIGN.md currently states in prose ("call `.asTyped()` before other modifiers").
`.search` and `.code` drop their `asTyped()` call; `.search` keeps `.submitLabel(.search)`.

### Call sites

Opt in (`.prose()` directly after the initializer):
- `swift/Loopflow/Views/Chat/ChatPageCard.swift:26` — Review page question answers
- `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift:196` — diff note for the next message
- `swift/Loopflow/Views/LandedDetail.swift:211` — follow-up / revert reason
- `swift/LoopflowiOS/MobileNewTaskView.swift:28` — Work instructions (dictation-heavy; prose matters most here)

Drop `.asTyped()`:
- `swift/Loopflow/Views/Chat/ChatReadingControls.swift:65, :136` — find bar, command list
- `swift/LoopflowiOS/TerminalView.swift:139` — terminal Reply
- `swift/LoopflowiOS/MachineConnectionView.swift:207` — Machine address (keeps `.textContentType(.URL)`, `.keyboardType(.URL)`)

macOS-only callers (`swift/LoopflowMac/**`) compile and behave unchanged; none need `.prose()`
because macOS ignores it. The design catalog's "Reply" sample (`DesignCatalogView.swift:203`) is
prose-shaped but macOS-rendered; leave it.

## Delete — do not maintain

- `InputField.asTyped()` and its doc comment (`Controls.swift`), all six callers' `.asTyped()` lines.
- DESIGN.md's `.asTyped()` example line and the "call `.asTyped()` before other modifiers" sentence.
- `DesignDisciplineTests.swift:144` message `"use InputField.asTyped()"` → `"InputField is literal by default; use .prose()"`.
  The rule itself (no raw `autocorrectionDisabled`/`textInputAutocapitalization` outside `Controls.swift`) survives.

Must survive: macOS `.autocorrectionDisabled()` on every field; `VerbatimTyping` (smart quotes/dashes
off everywhere); `.search` submit label; the #2387 UI test in `SessionChatTests` (find + command list
traits off), which now passes through the default instead of `asTyped()`.

## DESIGN.md (`InputField` bullet, ~line 206–219)

- Example block: drop `.asTyped()` under Reply; add `.prose()` to the Work instructions line.
- Replace the Mobile sentence with: "On Mobile, every `InputField` preserves straight quotes, double
  hyphens, and spacing, and keeps words and capitalization as typed. For words written to people —
  instructions, notes, answers, reasons — call `.prose()` first to keep autocorrection and sentence
  capitalization."

## Tests

`swift/LoopflowiOSTests/MachineThemeTests.swift` `testInputsKeepStraightPunctuationAndProseAutocorrection`:
- `"Title"` plain field now expects `autocorrection: .no` (and autocapitalization `.none`) — the new default.
- `"Note"` and `"Work instructions"` gain `.prose()` and keep expecting `.default` autocorrection; add an
  assertion that prose autocapitalization is `.sentences`.
- Rename to `testInputsAreLiteralUnlessProse`.

This is the test that breaks if the feature breaks: drop the default and `Title` fails; drop `.prose()`
and `Note`/`Work instructions` fail.

## Verify

```bash
uv run python scripts/test_ios.py      # iOS Simulator suite (ios suite in scripts/test.py)
```
Expected: `MachineThemeTests.testInputsAreLiteralUnlessProse` and `SessionChatTests` find/command trait
test pass. Plus `DesignDisciplineTests` in the macOS suite (`uv run python scripts/test.py --list` names it).
`grep -rn asTyped swift DESIGN.md` → nothing.

## Demo

iPhone Simulator: open New Work, dictate or type "fix the login bug" — sentence-capitalized, autocorrect
suggestions shown. Open a Session's terminal Reply and type `lf status` — stays lowercase, no
suggestion bar. Screenshots of both keyboards via `uv run python scripts/loopflow-dev.py screenshots`
(or Simulator) before publishing.

## Visual Intent

1. **Surface:** none changes — keyboard behavior only; no layout, color, or control change.
2. **Controls:** existing `InputField` only; `.prose()` is a modifier on it, no new control.
3. **Hierarchy:** unchanged.
4. **Motion/feedback:** the only visible difference is the iOS keyboard's suggestion bar and shift
   state: present on the four prose fields, absent elsewhere.

## Slices (one PR)

1. `Controls.swift`: `prose` flag, `.prose()`, iOS traits inside `input`, delete `asTyped()`; drop it from `.search`/`.code`.
2. Call sites: four `.prose()`, six `.asTyped()` removals.
3. Tests + DESIGN.md + discipline message.

Placement: Wave `flow` (already assigned).
