# Unify Revision Fences Across `WorkStore` Triage and Attendance

## Outcome & Demo

Desktop attendance (`Attend` / `Unattend`) and triage completion (`Complete` / `⌘Z` reopen) share one revision-fenced write helper (`RevisionFencedWrites`) inside `LoopflowMac`, replacing the two separate fence implementations (`WorkStore.pendingAttendance` / `AttendanceChange` and `WorkStore.confirmedEnded`). All user-visible Desktop behavior stays identical across every window, while obsolete confirmed-completion memory is now pruned once a newer `WorkList` shows the Work open again.

**Headless acceptance check:**
```bash
./scripts/test_desktop.sh --filter 'WorkStoreTests|WorkReviewTests|WorkDesktopNavigationTests'
```
*(Probe note: this checkout host runs macOS 15.5 / Xcode 16.4 with Swift 6.1.2, whereas `swift/Package.swift` declares `swift-tools-version: 6.2` and `macOS(.v26)`. Running `swift test` locally fails immediately with tools-version mismatch; the acceptance check must run on a Swift 6.2 / macOS 26 host or CI. Repo-rule and architecture checks run locally via `uv run python scripts/check_repo_rules.py && uv run python scripts/check_architecture.py`.)*

## Noun Inventory

| Noun | Disposition | Role / Replacement |
|---|---|---|
| `WorkStore.AttendanceChange` & `AttendanceChange.Phase` | `deleted` | Replaced by `RevisionFencedWrites.Entry` & `.Phase`. |
| `WorkStore.finishAttendance`, `releaseAnswered`, `reconcileAttendance` | `deleted` | Collapsed into `RevisionFencedWrites.answer`, `.markUnconfirmed`, `.rollback`, and `.reconcile`. |
| `WorkStore.confirmedEnded` | `deleted` | Split cleanly into its two distinct behaviors: active revision fence (`pendingEnded`) and open-only tree omission memory (`completedWork`). |
| `RevisionFencedWrites<Key, Value, Scope>` (`swift/LoopflowMac/Work/RevisionFencedWrites.swift`) | `survives` (new) | Single revision-fenced write state machine (`sending`, `answered(scope:revisions:)`, `unconfirmed(scope:)`, rollback-to-previous, non-optimistic `confirm`, and `reconcile`). |
| `WorkStore.pendingAttendance` (`RevisionFencedWrites<WorkId, Bool, Set<String>>`) | `survives` (reshaped) | Optimistic per-Machine attendance overlay; uniquely owns `isSending` gating (`canSetAttended`), rollback on definite refusal, and `.unconfirmed` owner-report fallback on `outcome_unknown`. |
| `WorkStore.pendingEnded` (`RevisionFencedWrites<WorkId, Bool, Void>`) | `survives` (replaces fence half of `confirmedEnded`) | Planning-tree revision fence for `completeWork` / `reopenWork` so stale `work.ls` frames cannot flicker Review rows before `projectionRevisions` catches up. |
| `WorkStore.completedWork` (`Set<WorkId>`) | `survives` (extracted from `confirmedEnded` fallback) | Remembers Desktop-confirmed completions omitted by open-only `work.ls(includeEnded: false)` after the revision fence releases (including across Done-filter toggles); cleared once a newer `WorkList` shows the Work open with no active fence. |
| `WorkStore.projectionRevisions` (`Revisions?`) | `survives` | Canonical `Revisions` of the published `projection` (and backs `publishedWorkTree`). |
| `WorkStore.confirm(_:ended:at:)` & `WorkStore.ended(_:)` | `survives` | Unchanged internal store contract used by `WorkWindow`, `WorkReviewView`, and `WorkReviewTests`. |
| `PendingChanges` (`swift/Loopflow/Services/PendingChanges.swift`) | `survives` (untouched; passed over) | Single-Machine `ServedWrite` queue with 24h retry and `.connected`/`.blip`/`.away` link state for Mobile (`TaskFeed`) and `WorkMemoryView`. Passed over for `WorkStore` because `WorkStore` observes multi-Machine `machines.state` plus planning `work.ls` behind `WorkTransport` (whose `LiveWorkTransport` already owns 60s retry). |

**Migration-only pieces:** none. In-memory Desktop state only; no SQLite tables, migrations, snapshot cache formats, or wire DTOs change.

## Design

### `RevisionFencedWrites<Key: Hashable, Value, Scope>`

A small pure value type in `swift/LoopflowMac/Work/RevisionFencedWrites.swift`:

- **`Entry`**: `requestID: String`, `value: Value`, `phase: Phase`, `isSending: Bool`, `scope: Scope`.
- **`Phase`**:
  - `.sending(Scope)` — optimistic in-flight write.
  - `.answered(scope: Scope, revisions: Revisions)` — confirmed write held until the reading for `scope` covers `revisions`.
  - `.unconfirmed(Scope)` — uncertain write (`outcome_unknown`) held until `scope` reports live again.
- **`Token`**: `key: Key`, `requestID: String`, `fileprivate let previous: Entry?`. Returned by `begin(...)` so `answer`, `markUnconfirmed`, and `rollback` ignore superseded writes (`entries[token.key]?.requestID == token.requestID`) and definite refusals restore `token.previous`.
- **Operations**:
  - `value(for:) -> Value?`, `isSending(_:) -> Bool`, `subscript(_:) -> Entry?`, `var isEmpty: Bool`, `var entries: [Key: Entry]`.
  - `begin(_ key:, value:, scope:, requestID:) -> Token` — inserts `.sending(scope)` and captures `previous`.
  - `confirm(_ key:, value:, scope:, at revisions:, isCovered:)` — non-optimistic confirmation; removes any prior entry and stores `.answered` only when `revisions` is non-nil, `!revisions.domains.isEmpty`, and `!isCovered(scope, revisions)`.
  - `answer(_ token:, scope:, revisions:, isCovered:)` — transitions matching `.sending` entry to `.answered`, or drops it immediately when `revisions` is nil/empty or already covered.
  - `markUnconfirmed(_ token:, keep: Bool)` — transitions matching entry to `.unconfirmed(entry.scope)` when `keep` is true, otherwise drops it.
  - `rollback(_ token:, isCovered:)` — restores `token.previous` and immediately drops it if it is `.answered` and already covered.
  - `@discardableResult reconcile(isCovered:, hasReported:) -> Bool` — drops `.answered` entries satisfied by `isCovered` and `.unconfirmed` entries satisfied by `hasReported`; returns `true` iff any entry was removed.
- **`where Scope == Void` extension**: zero-boilerplate `confirm(_:value:at:isCovered:)` and `reconcile(isCovered:)` overloads for planning-tree writes.

### Wiring in `WorkStore`

1. **Attendance (`pendingAttendance = RevisionFencedWrites<WorkId, Bool, Set<String>>()`)**:
   - `setAttended`: calls `pendingAttendance.begin(id, value: attended, scope: owners)`. On receipt, calls `pendingAttendance.answer(token, scope: [receipt.attendance.machineId], revisions: receipt.revisions)` with live-machine coverage check (replacing `owners` with `[receipt.attendance.machineId]` also gives `attendedOwners(for:)` the answering Machine on immediate follow-up Unattend before fleet ticks). On error, calls `markUnconfirmed(token, keep: !owners.isEmpty)` for `mayHaveHappened == true` or `rollback(token, isCovered:)` on definite refusal.
   - `rebuildProjection`: runs `reconcile` before `projection = next` so `.unconfirmed` can compare `next.machines[id]` against `self.machines[id]` (`!isLive(id) || nextObservedAt != prevObservedAt`).
2. **Triage completion / reopen (`pendingEnded = RevisionFencedWrites<WorkId, Bool, Void>()` + `completedWork: Set<WorkId> = []`)**:
   - `confirm(_ id:, ended:, at revisions:)`:
     - Calls `pendingEnded.confirm(id, value: ended, at: revisions) { projectionRevisions?.covers($0) == true }`.
     - If `ended`: inserts `id` into `completedWork` unless `revisions` was non-empty, already covered by `projectionRevisions`, AND `projection.work(id)` is observably open (`work.ended == nil`) — preventing a late `completeWork` reply from re-remembering a Work already reopened at a newer revision.
     - If `!ended`: removes `id` from `completedWork`.
   - `ended(_ id:) -> Bool?`:
     1. If `let fenced = pendingEnded.value(for: id)` -> return `fenced`.
     2. If `let listed = projection.work(id).map({ $0.ended != nil })` -> return `listed`.
     3. Return `completedWork.contains(id) ? true : nil`.
   - `rebuildProjection`:
     - Reconciles `pendingEnded` against `list?.revisions`.
     - When `list?.revisions != projectionRevisions && !completedWork.isEmpty` (a new `WorkList` arrived, not merely a fleet tick), removes any `id` from `completedWork` where `pendingEnded.value(for: id) == nil` and `next.work(id)` is present with `ended == nil`.

**Why `completedWork` is separate from `RevisionFencedWrites`:**
A revision fence overrides a stale reading until the reading reaches `revisions`. Open-only `work.ls(includeEnded: false)` omits ended Work *even after* `projectionRevisions` covers the write (and again when the user toggles the Done filter off, as verified by `WorkReviewTests.confirmedChangesStandUntilTheWorkListCatchesUp`). Keeping that post-fence absence fallback out of `RevisionFencedWrites` preserves one clean abstraction for revision fencing instead of leaking `work.ls` filter semantics into the fence helper.

## Source of Truth & Affected Surfaces

- **Canonical sources of truth:**
  - Attendance: live `machines.state` (`MachineState.readAt`, `WorkExecution.attended`) projected into `WorkStore.projection.attendedOwners`.
  - Ended state: `work.ls` (`WorkList.revisions`, `Work.ended`) projected into `WorkStore.projection.work(_:)` and `WorkStore.projectionRevisions`.
- **Consumers (unchanged interfaces):**
  - Attendance: `WorkStore.isAttended(_:)`, `attendedWork`, `canSetAttended(_:)`, `attendanceHelp(_:)`, `canApply(.unattend, to:)`, `WorkWindow.triage(.unattend)`, `WorkWindow.undoTriage()`.
  - Triage completion: `WorkStore.ended(_:)`, `WorkReviewView` (`ReviewGroups`), `WorkWindow.triage(.complete)`, `WorkWindow.undoTriage()`.
- **Sibling clients:**
  - **Loopflow Mobile (`TaskFeed`, `MobileReviewView`, `MobileTaskList`)** and **Desktop `WorkMemoryView`** use `PendingChanges` against a single Machine's `ServedWrite` stream and share `Revisions.covers(_:)`. No changes needed.
- **Absent / error semantics:**
  - Attendance: `outcome_unknown` drops when `owners.isEmpty` and holds `.unconfirmed(owners)` until an owner reports live anew; definite refusal restores `previous` and re-checks coverage; cached reports never clear `.answered` or `.unconfirmed`.
  - Completion / reopen: stays non-optimistic so the Review `Complete` button remains mounted and disabled while `triaging` (required by `WorkReviewTests.inlineCompletionKeepsSelectionAndUndoRestoresTheOpenGroup`); `revisions == nil` or empty `Revisions([:])` sets no revision fence so `listed` wins immediately when present while `completedWork` falls back when `listed == nil`; outside completion with Done filtered off remains `nil` until Review reloads (unchanged from PR #2335).

## Boundaries & Security

- **No UI changes:** pure internal `WorkStore` state refactor; no `Visual Intent` block or Desktop screenshot QA required.
- **Swift 6.2.3 `-O` CopyPropagation crash:** coverage and report closures in `WorkStore` must not bind `MachineReport` across the `state` read — keep chained optional access (`reading.machines[id]?.stateReach.isLive == true && reading.machines[id]?.state?.readAt.covers(revisions) == true`).
- **`@Observable` mutation hygiene:** calling a `mutating func` directly on a `struct` stored property of `@Observable WorkStore` fires `withMutation` even on a no-op. In `rebuildProjection`, check `!isEmpty`, reconcile a local copy, and assign back only when `reconcile` returns `true`; likewise mutate `completedWork` only when elements actually change.
- **Project files:** both `swift/Package.swift` and `swift/project.yml` auto-discover all `.swift` files under `swift/LoopflowMac/` and `swift/LoopflowTests/`, so adding `swift/LoopflowMac/Work/RevisionFencedWrites.swift` requires no manifest edits.
- **Security & privacy:** no auth, secrets, outbound data, untrusted input, or wire protocol changes (`lf security-review` not needed).

## What Goes

Deleted from `swift/LoopflowMac/Work/WorkStore.swift`:
- `private struct AttendanceChange` (and `AttendanceChange.Phase`)
- `private var confirmedEnded: [WorkId: (ended: Bool, at: Revisions?)]`
- `private func finishAttendance(_:requestID:phase:)`
- `private func releaseAnswered(_:in:)`
- `private func reconcileAttendance(with:)`

**Exclusions:** no changes to `PendingChanges`, `WorkTransport`, `LiveWorkTransport`, `WorkWindow`, `ReviewGroups`, Mobile targets, or `docs/surfaces.md`.

## Passes

Single end-to-end pass (small, self-contained refactor):

1. **Extract `RevisionFencedWrites` and rewire `WorkStore`:**
   - Add `swift/LoopflowMac/Work/RevisionFencedWrites.swift`.
   - Replace `AttendanceChange`, `pendingAttendance`, `confirmedEnded`, `finishAttendance`, `releaseAnswered`, and `reconcileAttendance` in `swift/LoopflowMac/Work/WorkStore.swift` with `RevisionFencedWrites` + `completedWork`, preserving `@Observable` no-op guards and non-binding `MachineReport` access.
2. **Verify and cover edge cases in tests:**
   - Add direct unit tests for `RevisionFencedWrites` in `swift/LoopflowTests/WorkStoreTests.swift` (optimistic lifecycle, stale token rejection, empty/nil `Revisions`, already-covered answer, rollback restoring and pruning covered predecessor, `reconcile` change flag).
   - Extend `WorkReviewTests.confirmedChangesStandUntilTheWorkListCatchesUp` (or add a companion test in `WorkReviewTests.swift`) to verify that:
     - a late `confirm(id, ended: true, at: R)` after `work.ls` has already advanced past `R` with `id` open does not poison `completedWork`;
     - an external reopen clears `completedWork` so a later open-only absence (`listed == nil`) returns `nil` instead of stale `true`;
     - a fleet tick during an unversioned `confirm(id, ended: true, at: nil)` does not prematurely drop `completedWork`.
   - Run `uv run python scripts/check_repo_rules.py`, `uv run python scripts/check_architecture.py`, and `./scripts/test_desktop.sh --filter 'WorkStoreTests|WorkReviewTests|WorkDesktopNavigationTests'` (on a Swift 6.2 host / CI).
