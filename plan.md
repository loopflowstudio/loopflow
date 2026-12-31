# Finish the cross-surface Notice: one failure shape, local unconfirmed errors, iPhone hold

Task `c3c5ce` · follow-up to `16a527` (PR #2468) · running on the `desktop` flow, with one iPhone Simulator capture.
Swift only. No wire change, no protocol bump, no SQLite migration, no `release/unreleased/` note.

**Indivisible change, one PR.** The three parts share `Notice.swift`, `FailureText.swift`, and `leavesWriteUnconfirmed`; landing them together avoids a half-migrated predicate or half-flattened Notice surface.

## Outcome & demo

### What a person sees

- Every failure Notice names **what failed** on line 1 (with any recovery sentence joined by punctuation) and shows the verbatim diagnostic in monospace beneath it — right-click **Copy** on Desktop, selectable on iPhone. Today 16 posters (20 call sites) plus `NoticeCenter.read` and `WorkStore.reportTriageFailure` flatten both into one truncated line (e.g. `Attend · database is locked`).
- When this app (not a Machine) gave up waiting, the Notice reports the local fact in a full sentence (`Note may not have been saved. Loopflow stopped retrying after a day.`), without fabricating a wire `ServerError`.
- The same failed write reads the same on both surfaces: Desktop triage and attend say `Release checklist couldn’t be completed` / `Release checklist may not have been completed.`, the sentence iPhone already uses, instead of `Complete Release checklist · …`.
- On iPhone, resting a finger on a diagnostic Notice holds it open; lifting or cancelling restarts the six-second timer, matching Desktop hover without interfering with the Copy long-press or the action button.

### Headless acceptance demo

```bash
swift test --package-path swift --filter 'FailureTextTests|PendingChangesTests|WorkStoreTests|WorkDesktopTests|WorkDesktopNavigationTests|WorkReviewTests|DesktopCheckpointSteerTests|MobileReadyTests|ServerClientTests|WorkPaletteTests|DesignDisciplineTests|DesignRatchetTests' < /dev/null
uv run python scripts/check_swift_multiplatform_boundaries.py
uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests
```

Expected:
- All focused macOS Swift tests and `check_swift_multiplatform_boundaries.py` pass with zero discipline violations.
- `WorkActionsTests` passes on the iPhone Simulator, proving `NoticeTouchHoldRecognizer` is non-cancelling, simultaneous with UIKit long-press/tap, and drives `NoticeCenter.setHeld(_:for:)` across `.began` / `.ended` / `.cancelled`.
- `.lf/scratch/screenshots/notice-diagnostic-{Loopflow Dark,Loopflow Light,Terracotta}.png` show an iPhone Work list with a two-row Notice (`LOO-2 may not have been completed. … Inspect the affected work before retrying.` over mono `database is locked`), unclipped at 390 pt.

## Verified probes (at `7d3d4b1f1d`)

1. **Multiplatform boundary check (`scripts/check_swift_multiplatform_boundaries.py`):** Adding `import UIKit` directly to `swift/Loopflow/Services/Notice.swift` fails CI because `Notice.swift` is not wholly platform-gated. `swift/Loopflow/Services/NoticePresentation.swift` *is* already wholly platform-gated (`#if os(macOS) ... #else ... #endif`), so placing `NoticeHold` (macOS `.onHover` / iOS `import UIKit` + `UIGestureRecognizerRepresentable`) in `NoticePresentation.swift` passes the boundary check with zero new files and no `Package.swift`/`project.yml`/`ios.yml` edits.
2. **iOS touch-hold idiom (`ChatComposerInputIOS.swift:365`, `MobileDeckView.swift:385`):** The codebase already uses `UIGestureRecognizerRepresentable` (`iOS 18+`) with a `UILongPressGestureRecognizer` subclass (`cancelsTouchesInView = false`, `shouldRecognizeSimultaneouslyWith -> true`) specifically to coexist with UIKit's text-selection Copy menu. Using `minimumPressDuration = 0`, `allowableMovement = .greatestFiniteMagnitude`, `delaysTouchesBegan = false`, `delaysTouchesEnded = false` avoids `DragGesture`'s stuck-held bug when a system gesture cancels touches without firing `onEnded`.
3. **Every flattening poster & `ServerError(` site:**
   - Grep over `Loopflow`, `LoopflowMac`, `LoopflowiOS`, `LoopflowMobile` found exactly 20 `Notice(` lines using `.localizedDescription` or `.line` across 14 files, plus `WorkStore.reportTriageFailure` (`WorkWindow:120,137,157,167`, `WorkStore:482`) and `NoticeCenter.read` (`WorkListView:15`).
   - `LoopflowApp:254` is `selectLaunchRepo` (lead `"Repository couldn’t be opened"`), and `WorkWindow:445` is inside `openFileLink` alongside `:383` (lead `"File couldn’t be shown"`).
   - `ServerError(` has only 5 non-test call sites: 2 protocol/frame sites (`ServerProtocol.swift:19,496`), 1 malformed-frame site (`ServerLink.swift:140`), and the 3 local `outcome_unknown` sites (`PendingChanges.swift:175`, `CheckpointReply.swift:224`, `LiveWorkTransport.swift:324`).
4. **StructuredError & `machineConnectionMessage`:** `MachineConnection.swift:193` currently checks `error is RegistryQueryError || error is ServerError`, which would swallow `UnconfirmedWrite` into a generic Tailscale connection error. Widening `StructuredError` to `public` lets `machineConnectionMessage` check `if let structured = error as? any StructuredError { return structured.failure }` once.
5. **Existing test impact:** `ServerClientTests:378-408` catches `ServerError` for `LiveWorkTransport.answer`'s `retryingSteer && error.isDefiniteRefusal` break path (now `UnconfirmedWrite`). `WorkStoreTests`, `WorkDesktopTests`, `WorkDesktopNavigationTests`, `WorkReviewTests`, `DesktopCheckpointSteerTests`, `MobileReadyTests`, and `PendingChangesTests` assert exact Notice text strings that gain the structured lead or period.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `Notice` | `survives` | Window/app event or standing condition (`text`, `machine`, `key`, `action`, `kind`). Gains `init(_ lead:failure:key:action:)`. |
| `NoticeCenter` | `survives` | Single event over standing conditions, 6 s `posted` timer, `held` pause flag, `read` deduplication. `read` moves from `String?` to `FailureText?`. |
| `NoticePill` | `survives` | Renders 1-line or 2-line pill with `MachineDiagnostic` and optional action. |
| `NoticePresentation` | `survives` | Wholly platform-gated (`#if os(macOS) ... #else ... #endif`) AppKit panel / iOS pass-through adapter. |
| `NoticeHold` + `NoticeTouchHoldRecognizer` | `survives` (new, internal in `NoticePresentation.swift`) | Platform hold adapter: `.onHover` on macOS, non-cancelling simultaneous `UILongPressGestureRecognizer` (`minimumPressDuration = 0`) on iOS. |
| `FailureText` | `survives` | Separates recovery `sentence` from verbatim `machine` bytes. Gains `led(by:)` sharing separator helper with `line`. |
| `StructuredError` | `survives` (widened to `public`) | Single protocol for `ServerError`, `RegistryQueryError`, `ServerWatchUnavailable`, and `UnconfirmedWrite`; consumed by `FailureText(_:)` and `machineConnectionMessage(_:)`. |
| `UnconfirmedWrite` | `survives` (new `StructuredError` in `FailureText.swift`) | Thrown only by the three resend loops, which alone know the write was sent and no answer came. Tested collapsing into `RegistryQueryError(sentence)`: that type is also thrown before anything is sent (`This write requires a Machine server`), so it cannot mean unconfirmed. Not justified by `linkReturned()`: no production `send` reaches `PendingChanges.deliver` with a synthesized error (line 175 throws outside the `do`; `LiveWorkTransport` does not feed `PendingChanges`). |
| `Error.leavesWriteUnconfirmed` | `survives` (new property) | `self is UnconfirmedWrite`, or a `ServerError` that is not `isDefiniteRefusal`. For a Machine answer the two predicates partition: an unfamiliar code is unconfirmed everywhere, as the steer composer and `CheckpointReply.submit` already treat it. Errors of any other type stay `false` here (never sent, or unknown). |
| `ServerError.mayHaveHappened` | `survives` | Machine-reported `outcome_unknown` only. Read by `isDefiniteRefusal` and `TerminalLink`. |
| `ServerError.isDefiniteRefusal` | `survives` | Machine-reported non-`outcome_unknown` known refusal. |
| `CheckpointReplyResult.unconfirmedCheckpoint` | `deleted` | Replaced inline by `UnconfirmedWrite("The Machine did not confirm your reply.")`. |
| `Notice.write(_:_:unconfirmed:failure:key:action:)` | `survives` (new, `Notice.swift`) | The one owner of `<subject> couldn’t be <verb>` / `<subject> may not have been <verb>.`. Called by `PendingChanges.make` and `WorkStore`. |
| `WorkStore.reportTriageFailure(detail: String)` | `collapsed` | Becomes `reportTriageFailure(_ verb:work:failure:unconfirmed:notices:)` posting `Notice.write(title, verb, …)`; absorbs `setAttended`'s `"Attend · ..."` / `"Unattend · ..."` branch. |
| `setAttended(failureAction:)` | `deleted` | The verb follows `attended` (`attended` / `unattended`); the title always leads. |
| `WorkTriageAction` | `survives` | Gains `verb` (`unattended`, `paused`, `completed`) beside the menu title raw value. |
| `NoticeCenter.read(..., from: String?, to: String?, ...)` | `collapsed` | Collapsed into `FailureText?` parameters calling `Notice("\(what) couldn't be read", failure: ...)`. |
| `PendingChanges.make` inline string join | `collapsed` | Collapsed into `Notice.write(subject, verb, unconfirmed:failure:…)`. |

Migration-only pieces: none.

## Source of truth & affected surfaces

### Types & APIs

```swift
// FailureText.swift
public protocol StructuredError: LocalizedError {
    var failure: FailureText { get }
}

extension FailureText {
    /// "Lead: sentence" or "Lead. sentence", by the lead's own punctuation. Shared with `line`.
    public func led(by lead: String) -> String
}

/// This app stopped waiting for a write's answer. No Machine said so.
public struct UnconfirmedWrite: StructuredError, Sendable, Equatable {
    public let failure: FailureText
    public init(_ sentence: String) { self.failure = .sentence(sentence) }
}

// ServerProtocol.swift
extension Error {
    /// This app stopped waiting, or a Machine answered without establishing a refusal.
    public var leavesWriteUnconfirmed: Bool {
        self is UnconfirmedWrite || (self as? ServerError).map { !$0.isDefiniteRefusal } == true
    }
}

// Notice.swift
public extension Notice {
    /// `lead` names what failed. The failure's sentence joins it; its diagnostic goes below.
    init(_ lead: String, failure: FailureText, key: String? = nil, action: Action? = nil) {
        self.init(failure.led(by: lead), machine: failure.machine, key: key, action: action)
    }

    /// A write a Machine refused, or one nobody confirmed. `failure` is nil for a cancelled send.
    static func write(_ subject: String, _ verb: String, unconfirmed: Bool, failure: FailureText?,
                      key: String? = nil, action: Action? = nil) -> Notice {
        // Keep today's `PendingChanges` bytes for both leads; only the lone unconfirmed lead gains its period.
        let lead = unconfirmed ? "\(subject) may not have been \(verb)." : "\(subject) couldn't be \(verb)"
        return failure.map { Notice(lead, failure: $0, key: key, action: action) } ?? Notice(lead, key: key, action: action)
    }
}
```

### Canonical error sources & consumers

- **Wire errors:** `ServerError` decoded in `ServerProtocol.swift` (and frame errors in `ServerProtocol.swift` / `ServerLink.swift`). `mayHaveHappened` stays Machine-only.
- **Local unconfirmed errors:**
  - `PendingChanges.deliver` (24 h window): `UnconfirmedWrite("Loopflow stopped retrying after a day.")`
  - `CheckpointReplyResult.read` (lost link or unreadable reply): `UnconfirmedWrite("The Machine did not confirm your reply.")`
  - `LiveWorkTransport.answer` (60 s resend limit or refused steer retry): `UnconfirmedWrite("The link to the Machine was lost before the change was confirmed.")`
  - Local sentences do **not** duplicate Rust's `Inspect the affected work before retrying.` (see `.lf/scratch/questions.md` #2).
- **Unconfirmed branches:**
  - `PendingChanges.make`: `let unconfirmed = error.leavesWriteUnconfirmed || cancelled`; then posts `Notice.write(subject, verb, unconfirmed: unconfirmed, failure: cancelled ? nil : failureText(for: error), key: requestID, action: show)`. `deliver`'s link reporting is untouched: its expiry already throws outside the `do`.
  - `WorkStore.setAttended`: branches on `error.leavesWriteUnconfirmed` (**must land in the same pass as `LiveWorkTransport.answer`** so a timed-out attend is marked unconfirmed instead of silently restored as refused).
  - `WorkWindow.triage` / `undoTriage`: passes `unconfirmed: error.leavesWriteUnconfirmed` into `reportTriageFailure`, which posts `Notice.write(title, verb, …)`.
  - An unfamiliar `ServerError` code is now unconfirmed in `PendingChanges.make` and `setAttended` (was: reported as refused and rolled back without a reread).
  - All other consumers (`TerminalLink`, `CheckpointReply.submit`, `MobileSubmissions`, `SessionContinuityController`, `ChatDraftFile`, `WorkSessionComposerView`) already test `ServerError.isDefiniteRefusal` / `!mayHaveHappened` and treat every other error as unconfirmed; they stay as they are (see `## Deferred findings` d1).
  - `LoopflowMobile.machineConnectionMessage(_:)`: returns `structured.failure` for any `StructuredError` (including `UnconfirmedWrite`), falling back to `URLError` Tailscale guidance.
- **All 16 poster sites + `NoticeCenter.read`:**

| Site | Lead | Failure input | Key |
|---|---|---|---|
| `AppearanceStore.swift:314` | `"Theme change couldn’t be undone"` | `failure` | `"theme"` |
| `CheckpointReply.swift:121` | `"Reply couldn’t be sent"` | `refusal.failure` | nil |
| `CheckpointReply.swift:170` | `"Reply status couldn’t be read"` | `FailureText(error)` | `noticeKey` |
| `MobileReviewView.swift:215` | `"Work couldn’t be opened"` | `machineConnectionMessage(error)` | `"review-open"` |
| `WorkPanelsView.swift:266` | `"Sessions couldn’t be read"` | `machineConnectionMessage(error)` | `"task-sessions-\(work.id.rawValue)"` |
| `WorkStore.swift:318,482,484` | `Notice.write(title, verb, unconfirmed: error.leavesWriteUnconfirmed, …)` with verb `attended` / `unattended` / `paused` / `completed` / `reopened` | `FailureText(error)` | nil |
| `WorkWindow.swift:120,157` | `Notice.write(title, verb, unconfirmed: false, …)` → `Release checklist couldn't be completed: Work is unavailable for this action.` | `.sentence("Work is unavailable for this action.")` | nil |
| `WorkSessionComposerView.swift:127` | `"Review notes couldn’t be staged"` | `FailureText(error)` | nil |
| `WorkSessionComposerView.swift:146` | `"Steer couldn’t be sent"` | `FailureText(error)` | nil |
| `WorkSessionComposerView.swift:169` | `"Steer couldn’t be followed"` | `FailureText(error)` | nil |
| `WorkSessionComposerView.swift:182` | `"Steer couldn’t be retracted"` | `FailureText(error)` | nil |
| `LoopflowApp.swift:254` | `"Repository couldn’t be opened"` | `FailureText(error)` | nil |
| `WorkWindow.swift:383,445` | `"File couldn’t be shown"` | `FailureText(error)` | nil |
| `WorkWindow.swift:393` | `"Link couldn’t be opened"` | `FailureText(error)` | nil |
| `MobileDeckView.swift:325` | `"Link couldn’t be opened"` | `machineConnectionMessage(error)` | `"work-link"` |
| `RepositoriesStore.swift:201` | `"Run couldn’t be continued"` | `FailureText(error)` | nil |
| `ScopedSettings.swift:131` | `"Settings file couldn’t be opened"` | `FailureText(error)` | nil |
| `ScopedSettingsModel.swift:226` | `"Setting couldn’t be changed"` | `FailureText(error)` | `declaration.catalogKey` |
| `MobileSubmissions.swift:215` | `"Saved request couldn’t be removed"` | `FailureText(error)` | nil |
| `MobileSubmissions.swift:258` | `"Refusal couldn’t be saved"` | `FailureText(error)` | nil |
| `NoticeCenter.read` (`WorkListView.swift:15`) | `"\(what) couldn't be read"` | `FailureText` | `"read-\(part)"` |

Lead punctuation rule: a lead that states a definite failure carries no period (`led(by:)` joins its sentence with `: `); only the unconfirmed lead from `Notice.write` ends in one. A lead must read as a failure alone, because a machine-only error leaves it alone on line 1.

### Absent & error states

- **Machine-only error (`POSIXError`):** `failure.sentence == nil`, `failure.machine != nil` -> `lead` alone on line 1, verbatim mono diagnostic below.
- **Sentence-only error (`UnconfirmedWrite`, `RegistryQueryError` without machine):** `lead` + joined `sentence` on line 1, no diagnostic row, no hover/touch hold.
- **Sentence + machine (`ServerError` with stderr/SQLite error):** `lead` + joined `sentence` on line 1, verbatim mono diagnostic below, held on Desktop hover and iPhone touch.
- **Unfamiliar Machine code (`ServerError.code == nil`):** unconfirmed lead, reread; never rolled back as refused.
- **Cancelled write (`CancellationError` in `PendingChanges.make`):** lone lead `"<subject> may not have been <verb>."`, no diagnostic, rereads.
- **`LaunchRefusals.take`:** stays ahead of Notice posting in `PendingChanges`, `CheckpointReply`, and `RepositoriesStore`.

## Boundaries & security

- **Timing & recovery limits:**
  - `NoticeCenter.eventLifetime` = 6 s; hover (macOS) or touch-down (iOS) pauses expiry for diagnostic Notices (`notice.machine != nil`) only; leave/release/cancel/disappear clears `held` and increments `posted` for a fresh 6 s window.
  - Retry bounds unchanged: 60 s wall-clock in `LiveWorkTransport.answer`, 24 h in `PendingChanges.deliver`, 10 s offline-to-away in `PendingChanges.awayAfter`.
  - Line caps unchanged: lead 1 line (plain) / 2 lines (with diagnostic), diagnostic 3 lines, wrapped within `bounds.width - Spacing.xl * 2` on Desktop and 390 pt viewport on iPhone.
- **Platform & toolchain boundaries:**
  - `import UIKit` stays strictly inside `#else` of whole-file-gated `NoticePresentation.swift` (`scripts/check_swift_multiplatform_boundaries.py`).
  - No macOS 26 / Xcode 26-only APIs; `UIGestureRecognizerRepresentable` is iOS 18+ and already used in `Loopflow` and `LoopflowiOS`.
- **Security & privacy:** Swift error formatting and UI gesture handling only. Does not touch auth, secrets, credential forwarding, outbound telemetry, Tailscale server auth, or release/install paths. `lf security-review` is not needed.

## Visual Intent

- **Chrome budget.** None added or folded. The Notice stays one pill with at most a lead row and a diagnostic row. No `WindowHeader`, `PaneHeader`, composer, or pane chrome is touched.
- **Hierarchy.** Lead in `Typography.text` and primary ink dominates; the verbatim diagnostic recedes in mono `textSecondary`; the single optional action stays trailing. Notices without a diagnostic remain one line.
- **Surfaces and themes.** Reuses `NoticePill`, `MachineDiagnostic`, `LoopflowButtonStyle(.quiet)`, `.ground(.surfaceElement)`, `CornerRadius.row`, and `palette.border`. Zero new palette tokens (`DesignRatchetTests` stays flat); failure Notices remain neutral in all 24 themes.
- **Visual verification.**
  - iPhone: `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests` -> inspect `.lf/scratch/screenshots/notice-diagnostic-{Loopflow Dark,Loopflow Light,Terracotta}.png`.
  - Desktop: `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` (Memory failed-save) -> inspect affected PNGs across `Loopflow Dark`, `Loopflow Light`, `Terracotta`.

## What goes

**Deleted in the same change:**
- All three Swift-synthesized `ServerError(code: "outcome_unknown" / .outcomeUnknown.rawValue, ...)` constructions (`PendingChanges.swift:175`, `CheckpointReply.swift:224`, `LiveWorkTransport.swift:324`).
- `CheckpointReplyResult.unconfirmedCheckpoint`.
- `WorkStore.reportTriageFailure(_:work:detail:notices:)` and `WorkStore.setAttended`'s `"Attend · ..."` / `"Unattend · ..."` flattened branch.
- Inline lead/sentence joining in `PendingChanges.make`, `setAttended`'s `failureAction:` parameter, and the action-name leads (`Complete <title> · …`).
- `NoticeCenter.read`'s `String?` parameters and `"couldn't be read: \(reason)"` interpolation.
- `#if os(macOS)` around `.onHover` / `.onDisappear` in `Notice.swift`.
- Test assertions expecting `.code == .outcomeUnknown` on `LiveWorkTransport.answer`'s local break path (`ServerClientTests:408` for `"unavailable"`), and old flattened `"·"` / unled Notice text expectations in `WorkStoreTests`, `WorkDesktopTests`, `WorkDesktopNavigationTests`, `WorkReviewTests`, `DesktopCheckpointSteerTests`, `MobileReadyTests`, and `PendingChangesTests`.

**Must survive / explicitly excluded:**
- `Notice(_ text: String, machine: String? = nil, key: String? = nil, action: Action? = nil, kind: Kind = .event)` for plain events and standing conditions.
- `PendingChanges`' `describe:` hook.
- `MobileSubmissions` persisted refusal `String` (`PendingCreation.State.refused`/`unconfirmed`) on disk — schema stays untouched.
- `CheckpointReply.checkStatus` without a `describe:` hook (see `.lf/scratch/questions.md` #10).
- Desktop non-key `NSPanel` and right-click Copy context menu (`16a527`).
- Machine-returned `outcome_unknown` protocol fixtures and tests.

## Passes (riskiest first)

### Pass 1: iPhone touch-hold + Simulator capture

- In `swift/Loopflow/Services/NoticePresentation.swift`, add `NoticeHold: ViewModifier`:
  - `#if os(macOS)`: `.onHover { if active { onChange($0) } }`.
  - `#else`: `import UIKit` + `NoticeTouchHoldRecognizer: UILongPressGestureRecognizer` (`minimumPressDuration = 0`, `allowableMovement = .greatestFiniteMagnitude`, `cancelsTouchesInView = false`, `delaysTouchesBegan = false`, `delaysTouchesEnded = false`, delegate returning `true` for `shouldRecognizeSimultaneouslyWith`) wrapped in `UIGestureRecognizerRepresentable`. Calls `onChange(true)` on `.began` (when `active`), `onChange(false)` on `.ended`/`.cancelled`/`.failed`.
- In `swift/Loopflow/Services/Notice.swift`, apply `.modifier(NoticeHold(active: notice.machine != nil) { center.setHeld($0, for: notice.id) })` and shared `.onDisappear { center.setHeld(false, for: notice.id) }`.
- Extend `HeldServer.refuse(_:code:machine:)` in `swift/LoopflowiOSTests/WorkFeedTests.swift`.
- In `swift/LoopflowiOSTests/WorkActionsTests.swift`, add:
  - Touch-hold test hosting `NoticeView` in `withWindow`: verify `NoticeTouchHoldRecognizer` is non-cancelling, simultaneous with `UILongPressGestureRecognizer` and `UITapGestureRecognizer`, holds expiry across `.began` -> `expire`, releases on `.ended` / `.cancelled`, and does not hold plain (non-diagnostic) Notices.
  - Screenshot test capturing `notice-diagnostic-{Loopflow Dark,Loopflow Light,Terracotta}` on `MobileDeckView` (Work list) after `feed.complete(...)` hits `outcome_unknown` with `database is locked`.
- Verify with `uv run python scripts/check_swift_multiplatform_boundaries.py` and `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests`, and inspect all 3 PNGs.

### Pass 2: `UnconfirmedWrite`, `leavesWriteUnconfirmed`, and `public StructuredError`

- In `swift/Loopflow/Services/FailureText.swift`: widen `StructuredError` to `public`; add `UnconfirmedWrite`.
- In `swift/Loopflow/Services/ServerProtocol.swift`: add `Error.leavesWriteUnconfirmed`.
- In `swift/LoopflowMobile/MachineConnection.swift`: replace `error is RegistryQueryError || error is ServerError` with `if let structured = error as? any StructuredError { return structured.failure }`.
- Replace all three local `outcome_unknown` sites together:
  - `PendingChanges.swift:175` -> `UnconfirmedWrite("Loopflow stopped retrying after a day.")`; `make` reads `error.leavesWriteUnconfirmed || cancelled`.
  - `CheckpointReply.swift:224` -> `UnconfirmedWrite("The Machine did not confirm your reply.")`; delete `unconfirmedCheckpoint`.
  - `LiveWorkTransport.swift:324` -> `UnconfirmedWrite("The link to the Machine was lost before the change was confirmed.")`.
- Update `WorkStore.setAttended` (`WorkStore.swift:473`) to branch on `error.leavesWriteUnconfirmed` in the same pass.
- Update `ServerClientTests.workSteerRetriesALostLinkWithOneKeyAndStopsOnAnUnconfirmedReply` and add tests in `PendingChangesTests` (a `ServerError` with an unfamiliar code posts the unconfirmed lead and calls `answered`), `WorkStoreTests` (attend failing with `UnconfirmedWrite` marks unconfirmed, not restored), `FailureTextTests` (`leavesWriteUnconfirmed` is true for `UnconfirmedWrite`, `outcome_unknown` and an unfamiliar code; false for a known refusal and for `URLError`), and `ChatCheckpointTests` (`CheckpointReplyResult.read` throws `UnconfirmedWrite`).
- Verify focused Swift tests pass.

### Pass 3: `Notice(_:failure:)`, `FailureText.led(by:)`, all 16 posters, `NoticeCenter.read`, and discipline rules

- Add `FailureText.led(by:)` (sharing `join` with `line`) in `FailureText.swift`, and `Notice(_:failure:key:action:)` and `Notice.write(_:_:unconfirmed:failure:key:action:)` in `Notice.swift`.
- Switch `NoticeCenter.read` to `FailureText?` and update `WorkListView.swift:15`.
- Switch `PendingChanges.make` and `WorkStore.reportTriageFailure(_ verb:work:failure:unconfirmed:notices:)` to `Notice.write`, give `WorkTriageAction` its `verb`, drop `setAttended(failureAction:)`, and move the other poster sites per the table above.
- Update affected test assertions across `PendingChangesTests`, `WorkStoreTests`, `WorkDesktopTests`, `WorkDesktopNavigationTests`, `WorkReviewTests`, `DesktopCheckpointSteerTests`, `MobileReadyTests`, and `FailureTextTests`.
- Add two rules to `DesignDisciplineTests.failureCalloutsUseFailureText` over `["Loopflow", "LoopflowMac", "LoopflowiOS", "LoopflowMobile"]`:
  1. `Notice\(.*(\.localizedDescription\b|\.line\b)` -> pass `failure:` to `Notice(_:failure:)`.
  2. `ServerError\(\s*code:\s*("outcome_unknown"|(?:ServerErrorCode)?\.outcomeUnknown\.rawValue)` -> throw `UnconfirmedWrite` for local unconfirmed writes.
- Verify the full focused Swift test filter passes.

### Pass 4: Desktop visual verification & doc check

- Run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` and inspect rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.
- Docs updated ahead of implementation (verify wording stays aligned with final code):
  - `docs/surfaces.md`
  - `docs/server.md`
  - `swift/README.md`
- Re-run focused Swift tests, `check_swift_multiplatform_boundaries.py`, and `scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests` as final verification.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **d1 · Two defaults for an error that is not the Machine's.** `PendingChanges.make` and `WorkStore.setAttended` read `leavesWriteUnconfirmed` (a foreign error counts as refused: say `couldn't be`, roll back). Six other consumers read `isDefiniteRefusal` (a foreign error counts as unconfirmed: keep the draft, reread). Each default loses less for its caller, and no real foreign error after send was found beyond the three resend loops, which now throw `UnconfirmedWrite`. Separate outcome if one appears: have every write transport throw `UnconfirmedWrite` for a sent-but-unanswered write and move all eight consumers to the one predicate. Cost: about a day, mostly tests.
- **d2 · Two resend windows.** `LiveWorkTransport.answer` gives up after 60 s; `PendingChanges.deliver` after 24 h. Desktop triage and attend get the short one, Desktop Memory and every iPhone write the long one. Deliberate per the comment at `LiveWorkTransport.swift:305`; note only.
- **d3 · Local unconfirmed sentences carry no next step** (questions #2). A Desktop one-minute timeout Notice ends at the fact; a Machine `outcome_unknown` adds Rust's inspect sentence. Kept: a Swift copy would drift.
- **d4 · `NoticeCenter.read` straight apostrophe** (`couldn't be read`) beside curly leads elsewhere. Copy-only; fold into any later copy pass.
