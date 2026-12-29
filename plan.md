# 3ff70f — Pass machine errors via `machine:` in WorkSessionDeckView, LandedDetail, and WorkShellDock

## Outcome & demo

Every `InlineCallout` carrying RPC, `gh`, or transport error text renders Loopflow's human sentence in `Typography.textStrong` (tone ink) and the verbatim machine error beneath in selectable `Typography.mono` (`machine:`), matching `DESIGN.md`'s error anatomy. In `WorkSessionDeckView` / `WorkDetailView`, session notices name the session by its human `SessionStatus.title` (not raw `address.id`), distinguish clean feed closure (`EOF` → `.neutral`, `machine: nil`) from thrown stream errors (`.failure`, `machine: error.localizedDescription`), and derive display notices from observed feed state in `WorkPage.body`.

**Headless acceptance check:**
1. Focused tests pass, including new assertions that `WorkPage`/`WorkDetailView`, `LandedDetail` (both PR summary fetch failure and follow-up creation failure), and `WorkShellDockView` populate `InlineCallout`'s `machine` field (and leave `detail` `nil`, with `machine: nil` and `tone == .neutral` on clean session feed EOF, `machine != nil` and `tone == .failure` on thrown session stream error, and human session title instead of raw `address.id` in `sentence`):
   ```bash
   scripts/test_desktop.sh --filter 'WorkReviewTests|WorkShellDockTests|WorkDesktopTests|DesignDisciplineTests|DesignRatchetTests'
   ```
2. Offscreen screenshots render cleanly and show `"PR summary unavailable"` + mono `"Offline"` (`.failure`) in `work-review-revert`, and both `.failure` + mono `machine:` (`"Connection unavailable"` / `"Stream closed."`) and clean `.neutral` single-sentence fact (`"Session feed closed"`) in the Design Catalog across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`:
   ```bash
   uv run python scripts/loopflow-dev.py screenshots --catalog
   uv run python scripts/loopflow-dev.py screenshots
   ```

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `InlineCallout` (`sentence`, `detail`, `machine`, `tone`) | **survives** | Canonical `LoopflowDesign` signal primitive; `detail:` still serves 9 callers with Loopflow-authored human guidance (e.g., `ThemeEditor`, `MissingCheckoutCallout`, `ReviewList`, `WorkOutlinerView`, `ScopedSettings`). |
| `SessionNotice` (`id: WorkTreeProjection.SessionAddress`, `title: String`, `reason: Reason`) with nested `Reason` (`.closed`, `.failed(String)`) | **survives** (new, `internal` in `WorkSessionDeckView.swift`, `Identifiable`) | Single typed concept carrying real `SessionAddress` identity, live human session `title`, and stream interruption `reason`, with a computed `callout`. Decouples SwiftUI `ForEach` identity from display prose and keeps raw `LfSessionId` out of Atkinson headlines. |
| `WorkPage.feeds: [Address: Feed]` | **survives** (replaces `readings` + `errors`) | Keeps the last reading alongside the stream observation (`.closed` on EOF, `.failed(error.localizedDescription)` on throw). `WorkPage.body` derives `[SessionNotice]` against the live projection so session renames refresh notices automatically. |
| `WorkTreeProjection.wakeableSession(at:)` | **survives** (replaces `hasWakeableSession(_:)`) | Returns `SessionStatus?` directly (matching `liveSession(at:)`), avoiding a second dictionary lookup when building `SessionNotice`. |
| `WorkPage.errors: [Address: String]` | **deleted** | Conflated clean EOF and thrown errors into one untyped string map. |
| `"Session \(id) unavailable · \(error)"` interpolation | **deleted** | Conflated Loopflow's human sentence, raw `LfSessionId`, and machine error bytes, and mislabeled EOF as unavailable. |
| `"Session feed closed."` stored as error string | **deleted** | Replaced by `SessionNotice.Reason.closed` (`.neutral`, `machine: nil`). |
| `LandedDetail.failure` / `FollowUpForm.failure` | **survives** | Unchanged data flow; call sites switch parameter label `detail:` → `machine:`. |
| `WorkShellDockStore.Viewer.Close.failed(String)` | **survives** | Unchanged state enum; `WorkShellDockView` switches `detail:` → `machine:`. |

Migration-only pieces: none (pure Swift UI change, no schema/wire/storage changes).

## Source of truth & affected surfaces

All four sites render client-observed error text from existing Swift state; no Rust wire DTOs or storage tables change.

| Surface | Target | Source of string | Absent / error semantics |
|---|---|---|---|
| `swift/LoopflowMac/Work/WorkSessionDeckView.swift` (`WorkPage`, `WorkSessionPane`) | `LoopflowMac` | `window.store.observeSession(address)` async stream + live `projection.wakeableSession(at: address)?.title` | Stream yields a `Session` → replace the reading and clear any interruption. Stream ends cleanly (EOF) → `interruption = .closed` → `SessionNotice` renders `"Session “\(title)” feed closed"` (or `"Session feed closed"` if title is blank), `machine: nil`, `tone: .neutral`. Stream throws → `interruption = .failed(error.localizedDescription)` → `SessionNotice` renders `"Session “\(title)” unavailable"` (or `"Session unavailable"` if title is blank), `machine: error`, `tone: .failure`. Filtered through `candidates.compactMap` behind `wakeableSession(at: address)` and pruned on `candidates` change. |
| `swift/LoopflowMac/Work/WorkDetailView.swift` (`WorkDetailView.brief`) | `LoopflowMac` | `sessionNotices: [SessionNotice]` passed from `WorkPage` when `conversations.isEmpty` | Empty array renders nothing; each `SessionNotice` (keyed by `Identifiable` `id: SessionAddress`) renders `notice.callout`. |
| `swift/Loopflow/Views/LandedDetail.swift` line 115 (`LandedDetail`) | `Loopflow` (shared by Desktop `WorkReviewView` and Mobile `MobileReviewView`) | `PrBody.unavailable(reason)` from Rust `observe_landed_pr_by_url` or `readError = error.localizedDescription` | `failure == nil` renders nothing; non-nil renders `InlineCallout("PR summary unavailable", machine: failure, tone: .failure)` with existing `Retry` button. |
| `swift/Loopflow/Views/LandedDetail.swift` line 214 (`FollowUpForm`) | `Loopflow` (shared by Desktop `WorkReviewView` and Mobile `MobileReviewView`) | `error.localizedDescription` caught in `submit()` | `failure == nil` renders nothing; non-nil renders `InlineCallout("Could not confirm creation", machine: failure, tone: .failure)`. |
| `swift/LoopflowMac/Work/WorkShellDock.swift` line 178 (`WorkShellDockView`) | `LoopflowMac` | `Close.failed(error.localizedDescription)` from `store.transport.closeShell` | Only `.failed(let error)` renders `InlineCallout("Could not confirm shell closure", machine: error, tone: .failure)` with existing `Retry` button. |

**Sibling audit (probed across all `InlineCallout` sites in `Loopflow/`, `LoopflowMac/`, and `LoopflowiOS/`):**
- `ThemeEditor.swift:75` (`InlineCallout("Theme cannot be applied", detail: $0, tone: .failure)`): verified `AppearanceStore.draftErrors` produces Loopflow-authored contrast/readability sentences (`theme.readabilityErrors`), not raw parser/machine bytes. Stays on `detail:`.
- `MachineThemeNoticeView.swift:19` (`LoopflowiOS`): `refreshTheme()` returns `machineConnectionMessage(error)` (mostly human guidance prose; `ServerError`/`RegistryQueryError` pass-through noted below). Out of scope and unchanged.
- Other `detail:` callers carry human guidance. Both Desktop and Mobile share the two `LandedDetail.swift` fixes.

## Visual Intent

Use the existing `LoopflowDesign.InlineCallout` with no additional chrome. The human sentence stays in strong tone ink, with selectable verbatim machine text on a separate mono line. Clean EOF is a single neutral line. Keep the existing Retry buttons. The catalog shows the neutral feed closure beside a failed connection, and the Review revert screenshot exercises the actual PR summary failure.

## Boundaries & security

No changes to wire formats, storage, network access, authentication, or untrusted input handling. Session addresses identify notices independently of titles. `Text(verbatim:)` displays machine text without Markdown or URL interpretation.

## What goes

The old `WorkPage.errors` string map, raw session ID interpolation and stored EOF sentence are gone. Retry for session streams, padding changes and the sibling callouts below remain separate work.

## Passes

Pass 1 complete in `1454708e43`, compressed in `65924317a7`. All four callouts use `machine:`, both session surfaces share `SessionNotice.callout`, and built `concept-review` on `65924317a7` verified alignment across code, tests, and rendered screenshots (Loopflow Dark, Loopflow Light, and Terracotta) with zero blocking findings. CI covers iOS.

## Deferred findings

Findings from `concept-review` kept outside this Task's scope for `ship-review` disposition:

1. **Session notice recovery & adjacent pane callout polish (separate outcome, small):** Failed session stream notices in `WorkSessionPane` / `WorkDetailView` have no **Retry** button (`read(_:)` only restarts on `window.store.observationGeneration`). In the same views, `WorkSessionDeckView.swift:502` renders viewer/note errors as bare `Text(message).font(Typography.meta)` instead of `InlineCallout(..., machine:, tone: .failure)`, and `WorkShellDock.swift:178` renders its callout flush inside `VStack(spacing: 0)` with zero inset.
2. **Sibling `StateView` and `WorkRoutingMatrixView` machine-error anatomy drift (separate outcome, medium):** `StateView` has the same `sentence:` vs `machine:` split as `InlineCallout`, but `ReadingView.swift:35`, `WorkShellDock.swift:183`, `WorkWorkflowView.swift:52`, `SessionChatView.swift:340`, and iOS error views pass raw failure strings into `sentence:` instead of `machine:`. `WorkRoutingMatrixView.swift:43-44` renders `Text("Routing unavailable · \(routingError)")` / `Text("Spend unavailable · \(usageError)")` without `InlineCallout`.
3. **Minor adjacent callout notes (low priority):** `WorkSessionDeckView.swift:198-202` does not filter `sessionNotices` by `reading?.workspaceId` on `.workspace` selection when a Machine has multiple workspaces (pre-existing); `MachineConnections.swift:53` feeds both raw unreachable reasons and two Loopflow-authored sentences into `.error(String)` → `machine:`; `RepositoriesWindowView.swift:243` passes `repo.path` as `sentence:`; iOS `MachineThemeNoticeView.swift:19` passes `machineConnectionMessage(error)` into `sentence:` where `ServerError` / `RegistryQueryError` pass through verbatim.

## Implementation findings

- Only the revert scene requests a PR, so the success seed was removed. The scene waits for both Offline and the explicitly seeded receipt. The test transport reads supplied proof before looking in the active Work list.
- The async Review tests verify the rendered mono font on the accessibility tree. Session and Shell tests inspect the callout fields directly. The three focused Review and proof tests passed again after the fixture change.
