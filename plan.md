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
| `SessionNotice` (`id: WorkTreeProjection.SessionAddress`, `title: String`, `reason: Reason`) with nested `Reason` (`.closed`, `.failed(String)`) | **survives** (new, `internal` in `WorkSessionDeckView.swift`, `Identifiable`, `Hashable`, `Sendable`) | Single typed concept carrying real `SessionAddress` identity, live human session `title`, and stream interruption `reason`, with a computed `callout`. Decouples SwiftUI `ForEach` identity from display prose and keeps raw `LfSessionId` out of Atkinson headlines. |
| `WorkPage.feedInterruptions: [Address: SessionNotice.Reason]` | **survives** (replaces `errors`) | Records only the raw stream observation inside `read(_:)` (`.closed` on EOF, `.failed(error.localizedDescription)` on throw). `WorkPage.body` derives `[SessionNotice]` against the live projection so session renames refresh notices automatically. |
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
| `swift/LoopflowMac/Work/WorkSessionDeckView.swift` (`WorkPage`, `WorkSessionPane`) | `LoopflowMac` | `window.store.observeSession(address)` async stream + live `projection.sessionStatus(at: address)?.value.title` | Stream yields a `Session` → clear interruption (`feedInterruptions.removeValue(forKey: address)`). Stream ends cleanly (EOF) → `feedInterruptions[address] = .closed` → `SessionNotice` renders `"Session “\(title)” feed closed"` (or `"Session feed closed"` if title is blank), `machine: nil`, `tone: .neutral`. Stream throws → `feedInterruptions[address] = .failed(error.localizedDescription)` → `SessionNotice` renders `"Session “\(title)” unavailable"` (or `"Session unavailable"` if title is blank), `machine: error`, `tone: .failure`. Filtered through `candidates.compactMap` behind `hasWakeableSession(address)` and pruned on `candidates` change. |
| `swift/LoopflowMac/Work/WorkDetailView.swift` (`WorkDetailView.brief`) | `LoopflowMac` | `sessionNotices: [SessionNotice]` passed from `WorkPage` when `conversations.isEmpty` | Empty array renders nothing; each `SessionNotice` (keyed by `Identifiable` `id: SessionAddress`) renders `notice.callout`. |
| `swift/Loopflow/Views/LandedDetail.swift` line 115 (`LandedDetail`) | `Loopflow` (shared by Desktop `WorkReviewView` and Mobile `MobileReviewView`) | `PrBody.unavailable(reason)` from Rust `observe_landed_pr_by_url` or `readError = error.localizedDescription` | `failure == nil` renders nothing; non-nil renders `InlineCallout("PR summary unavailable", machine: failure, tone: .failure)` with existing `Retry` button. |
| `swift/Loopflow/Views/LandedDetail.swift` line 214 (`FollowUpForm`) | `Loopflow` (shared by Desktop `WorkReviewView` and Mobile `MobileReviewView`) | `error.localizedDescription` caught in `submit()` | `failure == nil` renders nothing; non-nil renders `InlineCallout("Could not confirm creation", machine: failure, tone: .failure)`. |
| `swift/LoopflowMac/Work/WorkShellDock.swift` line 178 (`WorkShellDockView`) | `LoopflowMac` | `Close.failed(error.localizedDescription)` from `store.transport.closeShell` | Only `.failed(let error)` renders `InlineCallout("Could not confirm shell closure", machine: error, tone: .failure)` with existing `Retry` button. |

**Sibling audit (probed across all `InlineCallout` sites in `Loopflow/`, `LoopflowMac/`, and `LoopflowiOS/`):**
- `ThemeEditor.swift:75` (`InlineCallout("Theme cannot be applied", detail: $0, tone: .failure)`): verified `AppearanceStore.draftErrors` produces Loopflow-authored contrast/readability sentences (`theme.readabilityErrors`), not raw parser/machine bytes. Stays on `detail:`.
- `MachineThemeNoticeView.swift:19` (`LoopflowiOS`): `refreshTheme()` returns `machineConnectionMessage(error)` (mostly human guidance prose; `ServerError`/`RegistryQueryError` pass-through noted under `## Deferred findings`). Out of scope and unchanged.
- All other `detail:` callers carry human prose/guidance; all other error callouts already pass `machine:` with `tone: .failure`.
- `LandedDetail` is shared by `WorkReviewView` (Desktop) and `MobileReviewView` (iOS), so the two `LandedDetail.swift` fixes automatically align both platforms.

## Visual Intent

- **Chrome budget:** Zero chrome added or removed. `WindowHeader`, `PaneHeader`, and `Composer` heights and control budgets are untouched.
- **Hierarchy:** Loopflow's human sentence (`Typography.textStrong` in tone ink) stays the primary read; verbatim machine text drops onto its own selectable `Typography.mono` secondary line beneath (`Heading > Content > Control/Metadata` preserved). Session notices with a thrown error move from one concatenated middot string with a raw 40-char ID to two clear lines (human title sentence in `.failure` ink + mono machine bytes); clean feed-closed notices render as one `.neutral` line with no `machine:` bytes.
- **Surfaces and themes:** Uses only the existing `LoopflowDesign.InlineCallout` primitive (`.surface` ground, `CornerRadius.container`, `1 pt` `palette.border`, zero left stripe). Tones follow `DESIGN.md`: `.failure` for failed operations (`LandedDetail`, `WorkShellDock`, thrown session stream errors), `.neutral` for clean session feed closure (`EOF`). No new tokens, colors, or controls; preserves contrast across all 24 bundled themes.
- **Visual verification:**
  - `uv run python scripts/loopflow-dev.py screenshots` captures the existing `work-review-revert` surface (`WorkFixtureTransport.workReviewPr` throws `RegistryQueryError("Offline")` by default, exercising `LandedDetail`'s `"PR summary unavailable"` + mono `"Offline"` callout directly in `WorkWindowView`).
  - Add a clean neutral single-sentence fact (`InlineCallout("Session feed closed", tone: .neutral)`) right below the existing `.failure` + mono `machine:` callout (`InlineCallout("Connection unavailable", machine: "Stream closed.", tone: .failure)`) in `swift/LoopflowTests/DesignCatalog/DesignCatalogView.swift` so `uv run python scripts/loopflow-dev.py screenshots --catalog` renders both halves of `SessionNotice` cleanly without a contradictory `.neutral` error example.
  - Inspect the rendered `work-review-revert` and catalog PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Boundaries & security

- **Scope & limits:** Display-only Swift UI anatomy fix; zero latency, concurrency, persistence, or network behavior changes. `ForEach(sessionNotices)` uses `Identifiable` (`id: WorkTreeProjection.SessionAddress`), so row identity is guaranteed unique across candidates regardless of session titles.
- **Security:** No auth, secrets, outbound data, or untrusted-input parsing changes. `InlineCallout` renders `Text(verbatim:)` (no Markdown/URL interpretation on `machine:`). `lf security-review` is not needed.

## What goes

- **Deleted:**
  - `WorkPage.errors: [Address: String]` state in `WorkSessionDeckView.swift`.
  - `"Session \(address.id) unavailable · \(error)"` string interpolation in `WorkSessionDeckView.swift`.
  - `"Session feed closed."` stored as an error string in `WorkSessionDeckView.swift`.
- **Excluded (left untouched):**
  - Adding a `Retry` action to `SessionNotice` or changing `WorkShellDock`/`WorkSessionPane` callout padding (tracked in `## Deferred findings`).
  - `ThemeEditor.swift:75` and all other human-prose `detail:` callers.
  - Sibling `StateView` and `WorkRoutingMatrixView` error-anatomy drift (tracked in `## Deferred findings`).

## Passes

Pass 1 complete in `1454708e43`. All four callouts use `machine:`, and both session surfaces share `SessionNotice.callout`. Five focused suites passed, four optional display diagnostics skipped. Inspected both catalog densities and both Review widths across all three themes in `.lf/scratch/screenshots/`. CI covers iOS.

## Deferred findings`). Out of scope and unchanged.
- All other `detail:` callers carry human prose/guidance; all other error callouts already pass `machine:` with `tone: .failure`.
- `LandedDetail` is shared by `WorkReviewView` (Desktop) and `MobileReviewView` (iOS), so the two `LandedDetail.swift` fixes automatically align both platforms.

## Visual Intent

- **Chrome budget:** Zero chrome added or removed. `WindowHeader`, `PaneHeader`, and `Composer` heights and control budgets are untouched.
- **Hierarchy:** Loopflow's human sentence (`Typography.textStrong` in tone ink) stays the primary read; verbatim machine text drops onto its own selectable `Typography.mono` secondary line beneath (`Heading > Content > Control/Metadata` preserved). Session notices with a thrown error move from one concatenated middot string with a raw 40-char ID to two clear lines (human title sentence in `.failure` ink + mono machine bytes); clean feed-closed notices render as one `.neutral` line with no `machine:` bytes.
- **Surfaces and themes:** Uses only the existing `LoopflowDesign.InlineCallout` primitive (`.surface` ground, `CornerRadius.container`, `1 pt` `palette.border`, zero left stripe). Tones follow `DESIGN.md`: `.failure` for failed operations (`LandedDetail`, `WorkShellDock`, thrown session stream errors), `.neutral` for clean session feed closure (`EOF`). No new tokens, colors, or controls; preserves contrast across all 24 bundled themes.
- **Visual verification:**
  - `uv run python scripts/loopflow-dev.py screenshots` captures the existing `work-review-revert` surface (`WorkFixtureTransport.workReviewPr` throws `RegistryQueryError("Offline")` by default, exercising `LandedDetail`'s `"PR summary unavailable"` + mono `"Offline"` callout directly in `WorkWindowView`).
  - Add a clean neutral single-sentence fact (`InlineCallout("Session feed closed", tone: .neutral)`) right below the existing `.failure` + mono `machine:` callout (`InlineCallout("Connection unavailable", machine: "Stream closed.", tone: .failure)`) in `swift/LoopflowTests/DesignCatalog/DesignCatalogView.swift` so `uv run python scripts/loopflow-dev.py screenshots --catalog` renders both halves of `SessionNotice` cleanly without a contradictory `.neutral` error example.
  - Inspect the rendered `work-review-revert` and catalog PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Boundaries & security

- **Scope & limits:** Display-only Swift UI anatomy fix; zero latency, concurrency, persistence, or network behavior changes. `ForEach(sessionNotices)` uses `Identifiable` (`id: WorkTreeProjection.SessionAddress`), so row identity is guaranteed unique across candidates regardless of session titles.
- **Security:** No auth, secrets, outbound data, or untrusted-input parsing changes. `InlineCallout` renders `Text(verbatim:)` (no Markdown/URL interpretation on `machine:`). `lf security-review` is not needed.

## What goes

- **Deleted:**
  - `WorkPage.errors: [Address: String]` state in `WorkSessionDeckView.swift`.
  - `"Session \(address.id) unavailable · \(error)"` string interpolation in `WorkSessionDeckView.swift`.
  - `"Session feed closed."` stored as an error string in `WorkSessionDeckView.swift`.
- **Excluded (left untouched):**
  - Adding a `Retry` action to `SessionNotice` or changing `WorkShellDock`/`WorkSessionPane` callout padding (tracked in `## Deferred findings`).
  - `ThemeEditor.swift:75` and all other human-prose `detail:` callers.
  - Sibling `StateView` and `WorkRoutingMatrixView` error-anatomy drift (tracked in `## Deferred findings`).

## Passes

### Pass 1 — Align all four callouts, verify with tests and screenshots (single indivisible PR)

1. **`WorkSessionDeckView.swift` & `WorkDetailView.swift`:**
   - Add `struct SessionNotice: Identifiable, Hashable, Sendable` beside `WorkPage`:
     - `enum Reason: Hashable, Sendable { case closed; case failed(String) }`
     - `let id: WorkTreeProjection.SessionAddress`, `let title: String`, `let reason: Reason`
     - Computed `sentence` (`"Session “\(name)” feed closed"` / `"Session “\(name)” unavailable"`, falling back to `"Session feed closed"` / `"Session unavailable"` when `title` trims empty), `machine` (`nil` on `.closed`, error string on `.failed`), and `tone` (`.neutral` on `.closed`, `.failure` on `.failed`).
   - Replace `@State private var errors: [Address: String]` with `@State private var feedInterruptions: [Address: SessionNotice.Reason]`.
   - Update `read(_:)` to record `.closed` on clean EOF and `.failed(error.localizedDescription)` on thrown error, clearing `feedInterruptions.removeValue(forKey: address)` on received values.
   - Derive `sessionNotices: [SessionNotice]` in `WorkPage.body` via `candidates.compactMap` behind `window.store.projection.hasWakeableSession(address)` reading `window.store.projection.sessionStatus(at: address)?.value.title ?? ""`.
   - Prune `feedInterruptions` on `onChange(of: candidates)`.
   - Update `canvas(...)` / `WorkSessionPane` / `WorkDetailView` parameter types (`[String]` → `[SessionNotice]`), and update both `ForEach(sessionNotices)` renderers to call `InlineCallout(notice.sentence, machine: notice.machine, tone: notice.tone)`.
2. **`LandedDetail.swift` & `WorkShellDock.swift`:**
   - `LandedDetail.swift:115`: `InlineCallout("PR summary unavailable", machine: failure, tone: .failure)`
   - `LandedDetail.swift:214`: `InlineCallout("Could not confirm creation", machine: failure, tone: .failure)`
   - `WorkShellDock.swift:178`: `InlineCallout("Could not confirm shell closure", machine: error, tone: .failure)`
3. **Catalog & focused tests:**
   - Add `InlineCallout("Session feed closed", tone: .neutral)` right below line 292 in `swift/LoopflowTests/DesignCatalog/DesignCatalogView.swift`.
   - Add focused tests asserting `machine != nil && detail == nil` on the affected callouts (via `@testable import LoopflowDesign` / `ViewInspector` in `WorkReviewTests`, `WorkShellDockTests`, and `WorkDesktopTests` covering both EOF — `machine == nil`, `tone == .neutral`, human session title — and thrown stream error — `machine != nil`, `tone == .failure`, human session title — for `WorkDetailView`/`WorkSessionDeckView`).
   - Run `scripts/test_desktop.sh --filter 'WorkReviewTests|WorkShellDockTests|WorkDesktopTests|DesignDisciplineTests|DesignRatchetTests'`.
   - Run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`, and inspect the rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.
   - Check `uv run python scripts/test.py --list` once `swift/Loopflow/Views/LandedDetail.swift` is modified (shared with iOS) so iOS compilation/tests are accounted for by gate/CI.

## Deferred findings

Findings from `concept-review` kept outside this Task's scope for `ship-review` disposition:

1. **Session notice recovery & adjacent pane callout polish (separate outcome, small):** Failed session stream notices in `WorkSessionPane` / `WorkDetailView` have no **Retry** button (`read(_:)` only restarts on `window.store.observationGeneration`). In the same views, `WorkSessionPane.swift:476` renders viewer/note errors as bare `Text(message).font(Typography.meta)` instead of `InlineCallout(..., machine:, tone: .failure)`, and `WorkShellDock.swift:178` renders its callout flush inside `VStack(spacing: 0)` with zero inset.
2. **Sibling `StateView` and `WorkRoutingMatrixView` machine-error anatomy drift (separate outcome, medium):** `StateView` has the same `sentence:` vs `machine:` split as `InlineCallout`, but `ReadingView.swift:35`, `WorkShellDock.swift:183`, `WorkWorkflowView.swift:52`, `SessionChatView.swift:340`, and iOS error views pass raw failure strings into `sentence:` instead of `machine:`. `WorkRoutingMatrixView.swift:43-44` renders `Text("Routing unavailable · \(routingError)")` / `Text("Spend unavailable · \(usageError)")` without `InlineCallout`.
3. **Minor adjacent callout notes (low priority):** `MachineConnections.swift:53` feeds both raw unreachable reasons and two Loopflow-authored sentences into `.error(String)` → `machine:`; `RepositoriesWindowView.swift:243` passes `repo.path` as `sentence:`; iOS `MachineThemeNoticeView.swift:19` passes `machineConnectionMessage(error)` into `sentence:` where `ServerError` / `RegistryQueryError` pass through verbatim.

## Implementation findings

- `OffscreenSnapshotHarnessTests.seedReview` replaces the default Offline response with an available summary. The revert scene now skips that seed and waits for both Offline and the explicitly seeded receipt. The test transport reads supplied proof before looking in the active Work list.
- The async Review tests verify the rendered mono font on the accessibility tree. Session and Shell tests inspect the callout fields directly. The three focused Review and proof tests passed again after the fixture change.
