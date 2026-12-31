# Finish the cross-surface Notice: one failure shape, local unconfirmed errors, iPhone hold

Task `c3c5ce` · follow-up to `16a527` (PR #2468) · running on the `desktop` flow, with one iPhone Simulator capture.
Swift only. No wire change, no protocol bump, no migration, no `release/unreleased/` note.

**Indivisible change, one PR**, built in the slices below. The three parts share `Notice.swift` and the unconfirmed predicate; splitting them would leave the predicate half-moved.

## What a person sees

- Every Notice that reports a failure says **what failed** on line 1 and shows the verbatim diagnostic in mono beneath it, copyable (Desktop right-click) or selectable (iPhone). Today sixteen posters flatten both into one truncated line, e.g. `Attend · database is locked`.
- When this app (not a Machine) gave up waiting, the Notice says so in a full sentence: `Note may not have been saved. Loopflow stopped retrying after a day.`
- On iPhone, a finger on a diagnostic Notice keeps it open; six seconds restart when the finger lifts. Same rule as the Desktop pointer.

## Observations (verified at `7d3d4b1f1d`)

- `Notice(...)` posters that flatten an error: the six named files **plus** `LoopflowApp:254`, `RepositoriesStore:201`, `WorkWindow:383,393,445`, `ScopedSettings:131`, `ScopedSettingsModel:226`, `MobileSubmissions:215,258`, `MobileDeckView:325`. "Six remaining" was a count of files checked, not of flatteners.
- Swift builds **three** `outcome_unknown` `ServerError`s, not two: `PendingChanges.deliver` (24 h), `CheckpointReply.swift:224`, and `LiveWorkTransport.answer:324` (Desktop's one-minute resend limit).
- `PendingChanges.deliver` runs `linkReturned()` on any `ServerError` ("the Machine answered"). On Desktop (`transportReportsLink == false`) the LiveWorkTransport error therefore reports the link back after a minute of it being lost.
- `WorkStore.setAttended:473` treats anything that is not `ServerError.mayHaveHappened` as a definite refusal and restores the previous attendance. Every other consumer defaults the safe way (`isDefiniteRefusal` else unconfirmed).
- `setHeld` and the `onDisappear` release are `#if os(macOS)`. iPhone `Text.textSelection` is a long-press Copy menu, not range selection.

## Data structures

```swift
// Notice.swift — the only way a failure becomes a Notice
extension Notice {
    /// `lead` names what failed. The failure's sentence joins it; its diagnostic goes below.
    public init(_ lead: String, failure: FailureText, key: String? = nil, action: Action? = nil)
}

// FailureText.swift
extension FailureText {
    /// "Lead: sentence" or "Lead. sentence", by the lead's own punctuation. Used by `line` too.
    func led(by lead: String) -> String
}

/// This app stopped waiting for a write's answer. No Machine said so.
public struct UnconfirmedWrite: StructuredError, Sendable, Equatable {
    public let failure: FailureText
    public init(_ sentence: String)
}

extension Error {
    /// A Machine answered `outcome_unknown`, or this app stopped waiting.
    public var leavesWriteUnconfirmed: Bool
}
```

- `lead` is required. A machine-only failure (`POSIXError`) then still has a first line, like `InlineCallout(_:failure:)`.
- `led(by:)` reuses the separator rule `FailureText.line` has now: a lead ending in `.!?` joins with a space, otherwise `": "`. `PendingChanges.make` passes `"Note may not have been saved."` or `"Note couldn’t be saved"` and drops its own join. Visible change: a cancelled write's lone lead gains its period.
- `ServerError.mayHaveHappened` stays and now means only what a Machine said. `isDefiniteRefusal` is unchanged.
- `UnconfirmedWrite` sentences state the local fact with a period and do **not** repeat Rust's `Inspect the affected work before retrying.` (see questions 2).

## Key changes

**Posters** (lead in quotes; `failure:` is `FailureText(error)`, or `machineConnectionMessage(error)` on iPhone):

| Site | Lead |
|---|---|
| `AppearanceStore:314` | "Theme change couldn’t be undone" |
| `CheckpointReply:121` / `:170` | "Reply couldn’t be sent" / "Reply status couldn’t be read" |
| `MobileReviewView:215` | "Work couldn’t be opened" |
| `WorkPanelsView:266` | "Sessions couldn’t be read" |
| `WorkStore.reportTriageFailure` | takes `failure: FailureText`; lead `"\(action) \(title)"`, and for an unconfirmed attend `"\(action) \(title) may not have gone through."` |
| `WorkSessionComposerView:127,146,169,182` | "Review notes couldn’t be staged" / "Steer couldn’t be sent" / "Steer couldn’t be followed" / "Steer couldn’t be retracted" |
| `LoopflowApp:254`, `MobileDeckView:325`, `WorkWindow:393,445` | "Link couldn’t be opened" |
| `WorkWindow:383` | "File couldn’t be shown" |
| `RepositoriesStore:201` | "Run couldn’t be continued" |
| `ScopedSettings:131` / `ScopedSettingsModel:226` | "Settings file couldn’t be opened" / "Setting couldn’t be changed" |
| `MobileSubmissions:215,258` | existing sentences, with the period, as the lead |

`WorkWindow:120,157` pass `.sentence("Work is unavailable for this action.")`. `NoticeCenter.read` takes `FailureText?` instead of `String?`; `WorkListView:15` stops calling `.line`.

**Unconfirmed errors:**

- `PendingChanges.deliver` throws `UnconfirmedWrite("Loopflow stopped retrying after a day.")`; `make` reads `error.leavesWriteUnconfirmed || cancelled`.
- `CheckpointReplyResult.read` throws `UnconfirmedWrite("The Machine did not confirm your reply.")`.
- `LiveWorkTransport.answer` throws `UnconfirmedWrite("The link to the Machine was lost before the change was confirmed.")`. `deliver` no longer reports the link returned for it.
- `WorkStore.setAttended` branches on `error.leavesWriteUnconfirmed`. **This must land with the LiveWorkTransport change** or a timed-out attend silently reads as refused.

**iPhone hold:** in `NoticePill`, iOS gets a touch-down/up observer calling the same `center.setHeld(_:for:)` for Notices with a diagnostic; the `onDisappear` release becomes shared. First try `.simultaneousGesture(DragGesture(minimumDistance: 0))`. If it blocks the Copy long-press or the action button, use a `UIGestureRecognizerRepresentable` that neither cancels nor delays touches. `NoticeCenter` does not change.

## Constraints

- Compose from existing controls only: `MachineDiagnostic`, `LoopflowButtonStyle`. No dismiss chrome, no pin affordance, no new palette references (`DesignRatchetTests` stays flat).
- The Desktop panel stays non-key; Copy stays a context-menu item (recorded choice in `16a527`).
- No Swift copy of the Rust inspect sentence.
- Line caps stay: lead 2 lines with a diagnostic, diagnostic 3.

## Visual Intent

- **Chrome budget.** None added or folded. The Notice stays one pill, at most a lead row and a diagnostic row. No header, composer or pane chrome is touched.
- **Hierarchy.** Lead in `Typography.text` and primary ink dominates; the diagnostic recedes in mono `textSecondary`; the single action stays trailing. Notices without a diagnostic stay one line.
- **Surfaces and themes.** Reuses `NoticePill`, `MachineDiagnostic`, `LoopflowButtonStyle(.quiet)`, `.ground(.surfaceElement)`. No colour carries state; failure Notices stay neutral in all themes.
- **Visual verification.** Desktop: `uv run python scripts/loopflow-dev.py screenshots --catalog` and `… screenshots` (Memory failed-save). iPhone: the new Simulator capture below. Inspect each PNG in `Loopflow Dark`, `Loopflow Light`, `Terracotta`.

## Verify

```bash
swift test --package-path swift --filter 'PendingChangesTests|FailureTextTests|WorkStoreTests|WorkPaletteTests|DesignDisciplineTests|DesignRatchetTests|CheckpointReply'
uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkActionsTests
```

Expected: all pass, and `.lf/scratch/screenshots/notice-diagnostic-{Loopflow Dark,Loopflow Light,Terracotta}.png` show an iPhone Work list with a two-row Notice (`… may not have been completed. … Inspect the affected work before retrying.` over mono `database is locked`), unclipped at 390 pt.

Tests that break when the feature breaks:

- `DesignDisciplineTests.failureCalloutsUseFailureText` gains two rules over the four Swift targets: `Notice(` with `localizedDescription` or `.line` on the same call, and `ServerError(code: "outcome_unknown"` / `.outcomeUnknown.rawValue` outside `ServerProtocol.swift`.
- `PendingChangesTests`: expiry and a thrown `UnconfirmedWrite` give the "may not have been" lead and call `answered`; on a transport that does not report its link, `UnconfirmedWrite` leaves `link` lost.
- `WorkStoreTests`: an attend failing with `UnconfirmedWrite` is marked unconfirmed, not restored.
- iPhone: the gesture's down/up drives `setHeld` (ViewInspector), and `expire` keeps the Notice while held.

## Delete — do not maintain

- All three Swift `ServerError(code: outcome_unknown …)` constructions and `CheckpointReplyResult.unconfirmedCheckpoint`.
- `reportTriageFailure(detail: String)` and the `"·"`-joined Notice strings in `WorkStore`.
- The lead/sentence join inside `PendingChanges.make`.
- `NoticeCenter.read`'s `String?` parameters and its inline `"couldn't be read: \(reason)"` join.
- `#if os(macOS)` around the `onDisappear` release.
- Tests asserting `.code == .outcomeUnknown` for these three local errors (Machine-returned fixtures stay).

**Must survive:** `Notice(_ text:, machine:)` for plain events and for `PendingChanges`-style callers that already hold both parts; `PendingChanges`' `describe:` hook; `LaunchRefusals.take` running before any Notice; the `key:` each poster uses.

## Slices, riskiest first

1. **iPhone hold + capture.** Wire the touch observer, add `notice-diagnostic-*` to `WorkActionsTests`, run the Simulator command, look at the PNGs. Riskiest: gesture coexistence with the Copy long-press can only be judged on a Simulator.
2. **`UnconfirmedWrite` + `leavesWriteUnconfirmed`**, all three throw sites and both `mayHaveHappened` branches together, with the `PendingChanges`/`WorkStore` tests.
3. **`Notice(_:failure:)` + `led(by:)`**, move `PendingChanges.make`, then the six named files.
4. **The other ten posters, `NoticeCenter.read`, and the discipline rules.**
5. Desktop screenshots; update the Notice paragraph in `docs/surfaces.md` (~line 1283) for the iPhone hold.
