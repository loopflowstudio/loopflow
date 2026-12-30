# Carry errors as FailureText at the remaining Desktop callouts

Follow-up to PR #2423 (`d16c01`). Indivisible change, one PR, Swift only, on the `desktop` flow.

## Outcome & demo

One rule, applied everywhere it is cheap: **a caught `Error` reaches its view as `FailureText`; `InlineCallout(_, machine:, tone: .failure)` takes only text that was never a Swift `Error`** (a wire string, a validation list, a path).

Nineteen direct-catch Desktop failure surfaces (including `SessionChatView.turnDiffFailure` and `LandedDetail`, which are shared with Loopflow Mobile) stop flattening caught errors into `String` (`error.localizedDescription`) and carry `FailureText` end to end instead. The Task's line list was an approximation of "remaining direct-catch sites"; the six it missed are the same three-line retype and include a write (`RepositoryCheckout`) where the uncertain-outcome guidance matters most. One catch-fed surface stays behind: `AppearanceStore` (see **Deferred findings**).

What a person sees:
- Raw server / OS errors: unchanged (title, selectable Spline Sans Mono diagnostic, same actions).
- Authored guidance (`RegistryQueryError("…")`): renders in Atkinson `meta` under the title instead of mono.
- Uncertain writes (`ServerError` with `outcome_unknown`), most visibly **Could not confirm shell closure** and **Could not confirm creation**: `"It may have happened; refresh before retrying."` renders in Atkinson `meta` above the raw message alone in selectable mono (previously concatenated into one mono string).

Concrete headless acceptance check (run with `LF_*` unset):

```bash
swift build --build-tests --package-path swift < /dev/null
swift test --skip-build --package-path swift --filter 'WorkDesktopTests|WorkShellDockTests|FailureTextTests|RepositoriesTests|SessionChatViewTests|SettingsWorkflowTests|DesignDisciplineTests|DesignRatchetTests' < /dev/null
uv run python scripts/loopflow-dev.py screenshots --skip-build
```

Expected:
- All filtered tests pass (including `DesignDisciplineTests` and `DesignRatchetTests`).
- In `.lf/scratch/screenshots/`, `session-failure-pane-*.png` shows `"The Machine closed this Session’s feed."` in Atkinson `meta` above mono `transport: stream reset`, and `shell-close-failure-pane-*.png` shows `"It may have happened; refresh before retrying."` in Atkinson `meta` above mono `transport: connection lost` — inspected directly in Loopflow Dark, Loopflow Light, and Terracotta.
- Closing grep `grep -rn 'machine: .*tone: .failure' swift/LoopflowMac swift/Loopflow` reports exactly the never-an-`Error` callers listed under **What goes**, plus `ThemeChooser.swift:20,23` (`AppearanceStore`, deferred).
- Closing grep `grep -rn 'localizedDescription' swift/LoopflowMac/Views/MachineConnections.swift swift/LoopflowMac/Views/SettingsTargetPicker.swift swift/LoopflowMac/Views/MobileSettings.swift swift/LoopflowMac/Repositories/RepositoryCheckout.swift` reports nothing.

## Noun inventory

No new types, helpers, wire fields, or view modifiers. Every existing concept is reshaped in place or kept only where it carries distinct behavior.

| Noun | Disposition | Role / replacement |
|---|---|---|
| `FailureText` (`swift/Loopflow/Services/FailureText.swift`) | survives | Canonical error carrier splitting authored `.sentence` (Atkinson `meta`) from verbatim `.machine` (Spline Sans Mono). |
| `InlineCallout(_:failure:actions:)` & `FailureText.inlineText` (`swift/Loopflow/Design/FailureText+Views.swift`) | survives | Existing callout and inline-stack renderers for `FailureText`. |
| `InlineCallout(_:detail:machine:tone:actions:)` (`swift/LoopflowDesign/`) | survives | Non-error `machine:` callers (recovery directory, scan paths, theme validation list, Design Catalog) and deferred sites. |
| `ScopedSettingsModel.RowError.message` | deleted | Replaced by `RowError.failure: FailureText`; `RowError.isConflict` survives to gate the **Refresh** button on conflict. |
| `SessionNotice.Reason.failed(String)` | collapsed | Retyped in place to `.failed(FailureText)`. |
| `PaneNotice.openViewerFailed(String)` / `.insertNotesFailed(String)` | collapsed | Retyped in place to hold `FailureText`. |
| `WorkShellDockStore.Viewer.Close.failed(String)` | collapsed | Retyped in place to `.failed(FailureText)` (`Equatable` holds since `FailureText` is `Hashable`). |
| `SessionTranscriptStore.pagingFailure: String?` | collapsed | Retyped in place to `FailureText?`. |
| `RepositoriesStore.curationError: String?` | collapsed | Retyped in place to `FailureText?`. |
| `RepositorySettings.saveError: String?` | collapsed | Retyped in place to `FailureText?`. |
| `WorkDetailView.detailError: String?` | collapsed | Retyped in place to `FailureText?`. |
| `LandedDetail.readError: String?` / `failure: String?` | collapsed | Retyped in place to `FailureText?`. |
| `FollowUpForm.failure: String?` (`LandedDetail.swift`) | collapsed | Retyped in place to `FailureText?`. |
| `SessionChatView.turnDiffFailure: String?` | collapsed | Retyped in place to `FailureText?` and rendered with `FailureText.inlineText`. |
| `WorkspaceOpeningFeedback.error` / `LoopflowApp.openingError: String?` | collapsed | Retyped in place to `FailureText?`. |
| `RepositoryCheckout.failure: String?` | collapsed | Retyped in place to `FailureText?`. |
| `SettingsTargetPicker.error: String?` | collapsed | Retyped in place to `FailureText?`. |
| `MachineConnectionChecks.failure: String?` | collapsed | Retyped in place to `FailureText?`. |
| `MachineConnectionHealth.error(String)` | collapsed | Retyped in place to `.error(FailureText)`; the two Desktop-authored reasons become `.sentence`, the wire `unreachable` reason `.machine`, the catch `FailureText(error)`. |
| `MobileSetup.error: String?` | collapsed | Retyped in place to `FailureText?`; the `catch let failure as RegistryQueryError { error = failure.message }` arm is deleted (it hand-flattens what `FailureText(error)` already splits). |
| `ScopedSettingsModel.fileAccess: Result<FileAccess?, Error>?` | survives | Already holds typed `Error`; `MachineFileAccess` wraps `FailureText(error)` at render time. |

Migration-only pieces: none.

## Source of truth & affected surfaces

Canonical representation is `FailureText(error)` (`swift/Loopflow/Services/FailureText.swift`), which maps `RegistryQueryError`, `ServerWatchUnavailable`, `ServerError` (splitting `outcome_unknown` into `.sentence(ServerError.uncertainOutcome, machine: error.message)`), and falls back to `.machine(error.localizedDescription)` for all other errors.

Every migrated site carries `FailureText` from catch to view:

| View site (current line at `56770f7d16`) | State / carrier | Producer(s) |
|---|---|---|
| `swift/LoopflowMac/Work/WorkDetailView.swift:217` "Work details unavailable" | `@State detailError: FailureText?` (`:21`) | `:199` |
| `swift/LoopflowMac/Work/WorkSessionDeckView.swift:167` "Session … unavailable" | `SessionNotice.Reason.failed(FailureText)` (`:152`) | `:419` |
| `swift/LoopflowMac/Work/WorkSessionDeckView.swift:443,445` viewer / notes | `PaneNotice.openViewerFailed(FailureText)`, `.insertNotesFailed(FailureText)` (`:435-436`) | `:510`, `:854` |
| `swift/LoopflowMac/Work/WorkSessionDeckView.swift:667` "Could not load more transcript." | `SessionTranscriptStore.pagingFailure: FailureText?` (`SessionTranscriptStore.swift:94`) | `SessionTranscriptStore.swift:309,347` |
| `swift/Loopflow/Views/LandedDetail.swift:115` "PR summary unavailable" | `@State readError: FailureText?` (`:74`), computed `failure: FailureText?` (`:84-87`) | `:85`, `:164` |
| `swift/Loopflow/Views/LandedDetail.swift:214` "Could not confirm creation" | `FollowUpForm.@State failure: FailureText?` (`:195`) | `:245` |
| `swift/LoopflowMac/Repositories/RepositoriesWindowView.swift:122` membership | `RepositoriesStore.curationError: FailureText?` (`RepositoriesStore.swift:136`) | `RepositoriesStore.swift:219` |
| `swift/LoopflowMac/Repositories/RepositorySetup.swift:73` "Couldn’t save setting" | `RepositorySettings.saveError: FailureText?` (`RepositorySettings.swift:30`) | `RepositorySettings.swift:70` |
| `swift/LoopflowMac/Views/ScopedSettingRow.swift:48`, `SettingsSearch.swift:261` | `ScopedSettingsModel.RowError.failure: FailureText` (`ScopedSettingsModel.swift:39`) | `ScopedSettingsModel.swift:43` |
| `swift/LoopflowMac/Views/MachineFileAccess.swift:30` "File access unavailable" | none — `InlineCallout("File access unavailable", failure: FailureText(error))` directly | `ScopedSettingsModel.fileAccess` |
| `swift/LoopflowMac/Work/WorkShellDock.swift:178` "Could not confirm shell closure" | `WorkShellDockStore.Viewer.Close.failed(FailureText)` (`:10`) | `:78` |
| `swift/Loopflow/Views/Chat/SessionChatView.swift:439-445` checkout snapshots | `@State turnDiffFailure: FailureText?` (`:174`) | `:384` |
| `swift/LoopflowMac/LoopflowApp.swift:347` "Work did not open." | `@State openingError: FailureText?`, `WorkspaceOpeningFeedback.@Binding error` | `:300` |
| `swift/LoopflowMac/Repositories/RepositoryCheckout.swift:50` "Couldn’t update checkout" | `@State failure: FailureText?` | `:117` (a write: `outcome_unknown` gets the guidance line) |
| `swift/LoopflowMac/Views/SettingsTargetPicker.swift:59` "Launch targets unavailable" | `@State error: FailureText?` | `:68`, `:77` |
| `swift/LoopflowMac/Views/MachineConnections.swift:73` "Connections unavailable" | `MachineConnectionChecks.failure: FailureText?` | `:131` |
| `swift/LoopflowMac/Views/MachineConnections.swift:53` "Connection error" | `MachineConnectionHealth.error(FailureText)` (`:20`) | `:32` `.sentence("Not answering; last read …")`, `:33` `.machine(reason)`, `:34` `.sentence("Machine \(id) is no longer registered")`, `:126` `FailureText(error)` |
| `swift/LoopflowMac/Views/MobileSettings.swift:54` "Mobile access needs attention" | `MobileSetup.error: FailureText?` (`:84`); view reads `setup.error ?? setup.status?.error.map(FailureText.machine)` | `:152-153` collapse to one `catch { self.error = FailureText(error) }` |

Cross-platform reach:
- `LandedDetail.swift` (`swift/Loopflow/Views/`) is rendered by Desktop Review and by `MobileReviewView.swift:193` on iOS.
- `SessionChatView.swift` (`swift/Loopflow/Views/Chat/`) is rendered by Desktop `WorkSessionDeckView` and by `SessionChatContainerView.swift:46` on iOS.
- Both iOS surfaces gain the same Atkinson/mono split automatically with zero iOS-specific edits.

Wire-string producers (not caught `Error` values; both carry raw Machine output and map to `.machine`):
- `SessionTranscriptStore.swift:309` — `.unreadable(let reason, _)` maps to `.machine(reason)`, matching `SessionChatModel.apply` (`SessionChatModel.swift:289`).
- `LandedDetail.swift:85` — `PrBody.unavailable(let reason)` maps to `.machine(reason)` (raw error from `observe_landed_pr_by_url`, `rust/loopflow-execution/src/ops/work.rs:124`).

`SessionChatView` turn-diff failure layout, mirroring `ProofOfWorkStrip.swift:56-60`:

```swift
if link == .connected, let turnDiffFailure {
    VStack(alignment: .leading, spacing: Spacing.xxs) {
        Text("Could not read checkout snapshots.").font(Typography.meta)
        turnDiffFailure.inlineText
    }
    .foregroundStyle(palette.textSecondary)
    .padding(.horizontal, density.textInset)
    Button("Retry checkout snapshots") { Task { await refreshTurnDiffs() } }
        .buttonStyle(LoopflowButtonStyle())
}
```

Absent/error semantics:
- `nil` failure means no active error (cleared on retry, reload, edit, or dismiss, preserving existing lifecycles).
- Non-nil `FailureText` renders optional `sentence` in Atkinson `meta` and optional `machine` in selectable Spline Sans Mono.
- `ScopedSettingsModel.report` continues posting single-line `Notice(error.localizedDescription, key: ...)` unchanged.

## Boundaries & security

- No auth, secrets, network, wire DTO, persistence, or Rust/Python changes. `lf security-review` is not needed.
- Trust boundary for error text: wire strings (`PrBody.unavailable`, transcript `.unreadable`) and untrusted subprocess/OS error strings must enter via `.machine(...)` (or `FailureText(error)`), never `.sentence(...)`, so raw output stays visually distinct in selectable mono and never masquerades as Loopflow guidance.
- Never add a `String`-accepting convenience overload on the failure path; the type boundary prevents accidental re-flattening.
- No changes to `InlineCallout`, `FailureText`, `StateView`, or `DesignCatalogView`.

## What goes

Deleted in the same change:
- `ScopedSettingsModel.RowError.message` (replaced by `failure: FailureText`).
- The `"Could not read checkout snapshots. \(turnDiffFailure)"` string interpolation in `SessionChatView.swift`.
- Every `String`-typed copy of the retyped error properties/associated values (no parallel `String` mirrors).

Explicitly excluded (unchanged):
- `ThemeChooser.swift:20,23` / `AppearanceStore` — the one catch-fed surface left on `String` (see **Deferred findings**).
- Wire strings that were never a Swift `Error`, correctly on `machine:`: `WorkMemoryView.swift:147` (`WorkMemory.planError`), `RepositorySetup.swift:117` (`hub.error`), and `MachineMobileStatus.error` (wrapped `.machine` at `MobileSettings.swift:54`).
- Other never-an-`Error` `InlineCallout(machine:)` callers: `WorkFilesView.swift:245` (recovery directory), `RepositoriesWindowView.swift:240,243` (scan paths), `ThemeEditor.swift:73` (validation errors list), `DesignCatalogView.swift:292` (catalog example).

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. Every `InlineCallout` keeps its existing slot, padding, and action buttons; `SessionChatView` keeps the existing retry button and horizontal inset (`density.textInset`).
- **Hierarchy.** Title (`textStrong`, failure ink) > authored guidance (`meta`, `textSecondary`) > verbatim diagnostic (`mono`, `textSecondary`, selectable) > actions. A diagnostic-only failure renders identically to before.
- **Surfaces and themes.** Reuses existing `InlineCallout(_:failure:actions:)` and `FailureText.inlineText` only. No new colors, surfaces, borders, pills, bars, or nested cards across all 24 built-in themes.
- **Visual verification.** Update two existing offscreen snapshot fixtures so rendered PNGs prove the guidance/diagnostic split:
  - `sessionFailureSnapshots` (`OffscreenSnapshotHarnessTests.swift:771`): throw `RegistryQueryError("The Machine closed this Session’s feed.", machine: "transport: stream reset")`.
  - `.shellCloseFailure` (`OffscreenSnapshotHarnessTests.swift:420`): throw `ServerError(code: "outcome_unknown", message: "transport: connection lost", data: .null)`.
  Render via `uv run python scripts/loopflow-dev.py screenshots --skip-build` and inspect `session-failure-pane-*.png` and `shell-close-failure-pane-*.png` in Loopflow Dark, Loopflow Light, and Terracotta. `SessionChatView.turnDiffFailure` reuses the already-rendered `ProofOfWorkStrip` layout and adds no new snapshot scene.

## Passes

1. **Session deck, transcript paging, shell dock, pinned tests, and snapshot fixtures.**
   - Migrate `WorkSessionDeckView` (`SessionNotice.Reason.failed`, `PaneNotice.openViewerFailed`, `PaneNotice.insertNotesFailed`), `SessionTranscriptStore.pagingFailure`, and `WorkShellDockStore.Viewer.Close.failed` + `WorkShellDockView`.
   - Update `WorkDesktopTests.swift:827,843-857` (pass `.machine(...)`, plus add an authored `.sentence("Install Ghostty.", machine: error)` case asserting `detail == "Install Ghostty."` and `machine == error` — the regression guard against re-flattening).
   - Update `WorkShellDockTests.swift:43` (`.failed(.machine("Offline"))`, plus add an `outcome_unknown` close assertion checking `detail == ServerError.uncertainOutcome` and `machine == "Offline"`).
   - Update the two snapshot fixtures in `OffscreenSnapshotHarnessTests.swift:420,771`.
   - Run targeted tests to verify the highest-risk pinned sites first.

2. **Settings, Repositories, WorkDetail, LandedDetail, MachineFileAccess, and SessionChatView.**
   - Migrate `ScopedSettingsModel.RowError` (`message` → `failure`) + `ScopedSettingRow` + `SettingsSearch`.
   - Migrate `RepositoriesStore.curationError` + `RepositoriesWindowView`, `RepositorySettings.saveError` + `RepositorySetup`.
   - Migrate `WorkDetailView.detailError`, `LandedDetail` (`readError`, `failure`, `FollowUpForm.failure`), and `MachineFileAccess`.
   - Migrate the six sites the Task list missed: `LoopflowApp.openingError` + `WorkspaceOpeningFeedback`, `RepositoryCheckout.failure`, `SettingsTargetPicker.error`, `MachineConnectionChecks.failure`, `MachineConnectionHealth.error`, `MobileSetup.error` (no test pins any of their strings; `SettingsWorkflowTests:425-445` and `MobilePairingTests` exercise the types).
   - Migrate `SessionChatView.turnDiffFailure` onto `FailureText` + `FailureText.inlineText` (preserving `SessionChatViewTests.failedDiffRefreshKeepsThePreviousCardUntilRetry`).

3. **Full verification, screenshot inspection, and closing grep.**
   - Build and run `WorkDesktopTests|WorkShellDockTests|FailureTextTests|RepositoriesTests|SessionChatViewTests|SettingsWorkflowTests|DesignDisciplineTests|DesignRatchetTests`.
   - Render screenshots with `uv run python scripts/loopflow-dev.py screenshots --skip-build` and inspect `session-failure-pane-*.png` and `shell-close-failure-pane-*.png` in Loopflow Dark, Loopflow Light, and Terracotta.
   - Run `grep -rn 'machine: .*tone: .failure' swift/LoopflowMac swift/Loopflow` and confirm only the never-an-`Error` callers and `ThemeChooser.swift:20,23` remain; run the `localizedDescription` grep from **Outcome & demo**.

## Deferred findings

For `ship-review`. None blocks this change.

- **`AppearanceStore` still flattens caught errors (separate outcome, ~1 pass).** `readFailure` is fed by `ServerClient` reads (`AppearanceStore.swift:167,304,316`), so authored `RegistryQueryError` prose renders in mono at `ThemeChooser.swift:20`. Left out because the same strings also feed the one-line title-bar notice (`LoopflowApp.swift:373`), `Notice(failure, key: "theme")`, a path-prefixed migration failure (`:152`), and theme tests — a retype there is its own change, not a three-line one. After it, `InlineCallout(machine:tone:.failure)` has no catch-fed caller and a `DesignDisciplineTests` rule could hold the line.
- **Two flatteners for one error (separate outcome, small).** `ServerError.errorDescription` renders `"<message>. It may have happened; …"` while `FailureText.line` renders `"It may have happened; … <message>"`. `ScopedSettingsModel.report` posts `Notice(error.localizedDescription)` beside a row that now shows `FailureText`, so the same uncertain save reads in two orders. ~70 `localizedDescription` uses remain across `LoopflowMac`/`Loopflow`; most feed Notices and logs. Candidate rule: one-line surfaces use `FailureText(error).line`.
- **`fileAccess: Result<FileAccess?, Error>` stores the `Error`; every other site stores `FailureText` (note).** Harmless — the view wraps at render — but it is the one place the stored type differs. `RowError` survives for the same reason `fileAccess` keeps its `Error`: `isConflict` needs the `ServerError` code that `FailureText` drops.
- **`SessionChatView` and `ProofOfWorkStrip` hand-build title + `inlineText` + Retry (note).** Recorded direction for this Task is `inlineText`; whether those two quiet in-flow failures should be `InlineCallout(_:failure:)` is a visual decision, not a type one.
- **`PrBody.unavailable(reason)` and transcript `.unreadable(reason)` are tagged `.machine` by assumption.** If the Machine starts authoring those as sentences the wire should carry the split rather than Swift guessing.
