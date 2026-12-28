# Unify Revision Fences Across `WorkStore` Triage and Attendance

## Outcome & Demo

Desktop attendance (`Attend` / `Unattend`) and triage completion (`Complete` / `⌘Z` reopen) hold their written value behind one revision fence (`RevisionFencedWrites`) inside `LoopflowMac`, replacing `WorkStore.AttendanceChange` and the fence half of `WorkStore.confirmedEnded`. Desktop behaves as it does today in every window, with one named exception (see *Attendance*, step 2).

**Headless acceptance check:**
```bash
./scripts/test_desktop.sh --filter 'WorkStoreTests|WorkReviewTests|WorkDesktopNavigationTests'
```
*(Probe note: this checkout host runs macOS 15.5 / Xcode 16.4 with Swift 6.1.2, whereas `swift/Package.swift` declares `swift-tools-version: 6.2` and `macOS(.v26)`. `swift test` fails here on the tools version, so the acceptance check runs on a Swift 6.2 / macOS 26 host or CI. Repo-rule and architecture checks run locally via `uv run python scripts/check_repo_rules.py && uv run python scripts/check_architecture.py`.)*

## Concept (settled in concept review, 2026-12-28)

The domain rule is one sentence: **a value Desktop wrote stands in front of a reading until that reading covers the answer's revisions** (`Revisions.covers`). Attendance and completion differ only in *which* reading (one Machine's live `state.readAt` versus the Work list's `revisions`) and in how much of the write's life is shown (attendance shows it while sending; completion only once answered). Those differences belong to the two callers. The helper owns only what both share:

- the phase vocabulary (`sending`, `answered(Revisions)`, `unconfirmed`),
- supersession by request ID,
- "an answer with no revisions leaves nothing to hold",
- releasing entries a reading has caught up with, reporting whether anything changed.

`confirmedEnded` also carried a second, different rule: *Work this Desktop completed and the open-only list now omits is ended.* That is not a fence — it survives coverage — so it gets its own name (`completedWork`) and stays out of the helper.

## Noun Inventory

| Noun | Verdict | Why |
|---|---|---|
| `WorkStore.AttendanceChange` & `.Phase` | deleted | Becomes `RevisionFencedWrites.Entry` / `.Phase`. |
| `WorkStore.finishAttendance`, `releaseAnswered`, `reconcileAttendance` | deleted | Become `answer` / `markUnconfirmed` on the helper and one private `releaseAttendance(in:)` on `WorkStore`. |
| `WorkStore.confirmedEnded` | deleted | Two rules in one dictionary; split into `pendingEnded` and `completedWork`. |
| `RevisionFencedWrites<Key, Value>` (`swift/LoopflowMac/Work/RevisionFencedWrites.swift`) | new, survives | The one fence. Two type parameters, no `Scope`, no `Token`. |
| `RevisionFencedWrites.Scope` type parameter, `where Scope == Void` extension | **rejected before build** | Existed only so the caller without a scope could pass `Void`. Attendance's Machines are part of attendance's value. |
| `RevisionFencedWrites.Token` | **rejected before build** | A request ID plus the entry `begin` returns say the same thing without a type. |
| `Entry.isSending` (stored), `Entry.scope` beside `Phase.*(scope)` | **rejected before build** | One fact stored twice; `isSending` derives from `phase`. |
| `RevisionFencedWrites.confirm` / `.rollback(isCovered:)` / `.reconcile(isCovered:hasReported:)` | **collapsed** | `hold` is the unconditional answer; `restore` puts an entry back; one `release(where:)` takes the caller's rule for every phase. |
| `WorkStore.Attendance` (`attended: Bool`, `machines: Set<String>`) | new, survives | Attendance's fenced value: what is shown and which Machines' readings it waits on. |
| `WorkStore.pendingAttendance` (`RevisionFencedWrites<WorkId, Attendance>`) | survives, reshaped | Optimistic overlay; gates `canSetAttended` while sending. |
| `WorkStore.pendingEnded` (`RevisionFencedWrites<WorkId, Bool>`) | new, survives | Holds a confirmed complete/reopen until `projectionRevisions` covers it. |
| `WorkStore.completedWork` (`Set<WorkId>`) | new, survives | Desktop-completed Work that an open-only list omits reads as ended. Inserted on `confirm(ended: true)`, removed on `confirm(ended: false)`. **Never pruned by readings** — that matches today's `confirmedEnded`, which is never pruned either. |
| `completedWork` pruning rules (clear on newer list showing open; skip insert on late confirm) | **rejected before build** | New behavior in a refactor, and it widens PR #2335's known limit: after pruning, a Work completed here, reopened elsewhere, then completed elsewhere reads `nil` and falls back to the stale Review row. Read order (fence → list → memory) already makes stale membership harmless whenever the list names the Work. |
| `WorkStore.projectionRevisions`, `confirm(_:ended:at:)`, `ended(_:)` | survive unchanged | Store contract used by `WorkWindow`, `WorkReviewView`, `WorkReviewTests`. |
| `PendingChanges` (`swift/Loopflow/Services/PendingChanges.swift`) | survives, untouched | Third implementation of the same rule; see Deferred findings d1. |

**Migration-only pieces:** none. In-memory Desktop state; no SQLite, snapshot cache, or wire DTO changes.

## Design

### `RevisionFencedWrites<Key: Hashable, Value>`

A pure value type, about forty lines. This is a sketch; names may move, the constraints under it may not.

```swift
/// Values Desktop wrote, shown in place of a reading until that reading covers the write.
struct RevisionFencedWrites<Key: Hashable, Value> {
    enum Phase {
        case sending               // shown before the answer
        case answered(Revisions)   // held until the reading covers these
        case unconfirmed           // outcome unknown; held until the caller's reading reports anew
    }
    struct Entry {
        let requestID: String
        var value: Value
        var phase: Phase
        var isSending: Bool { if case .sending = phase { true } else { false } }
    }

    private(set) var entries: [Key: Entry] = [:]
    var isEmpty: Bool { entries.isEmpty }
    subscript(key: Key) -> Entry? { entries[key] }

    /// Show `value` now. Returns the entry it replaced, for `restore`.
    mutating func begin(_ key: Key, _ value: Value, requestID: String) -> Entry?
    /// Hold `value` until a reading covers `revisions`. Nil or empty revisions leave nothing to hold.
    mutating func hold(_ key: Key, _ value: Value, at revisions: Revisions?)
    /// `hold`, unless a later write for `key` superseded `requestID`.
    mutating func answer(_ key: Key, requestID: String, _ value: Value, at revisions: Revisions?)
    /// Keep the shown value with no revisions to wait for, unless superseded.
    mutating func markUnconfirmed(_ key: Key, requestID: String)
    /// Put back what `begin` replaced, unless superseded.
    mutating func restore(_ previous: Entry?, for key: Key, requestID: String)
    /// Drop entries the caller's reading has caught up with. True when any were dropped.
    @discardableResult mutating func release(where caughtUp: (Entry) -> Bool) -> Bool
}
```

Constraints:
- Two type parameters. No `Scope`, no `Token`, no `Void` extension, no coverage closures on `hold` / `answer` / `restore`.
- Every caller-specific rule (which reading, liveness, "reported anew") lives in the closure the caller passes to `release(where:)`. The caller runs its own release right after `answer` / `hold` / `restore` to drop an entry that is already covered.
- Completion uses `hold`, `subscript`, `release`. Attendance uses everything. If an operation ends up with no caller, delete it.

### Wiring in `WorkStore`

1. **Attendance** — `pendingAttendance = RevisionFencedWrites<WorkId, Attendance>()`, `struct Attendance { let attended: Bool; let machines: Set<String> }`.
   - `setAttended`: `let previous = pendingAttendance.begin(id, Attendance(attended, machines: attendedOwners(for: id)), requestID:)`.
   - Receipt: `pendingAttendance.answer(id, requestID:, Attendance(attended, machines: [receipt.attendance.machineId]), at: receipt.revisions)`, then `releaseAttendance(in: projection)`.
   - `mayHaveHappened`: `markUnconfirmed` when the captured `machines` is non-empty, else `restore(nil, …)`. Definite refusal: `restore(previous, …)` then `releaseAttendance(in: projection)`.
   - `releaseAttendance(in reading:)` is one private function, called from `setAttended` and from `rebuildProjection` before `projection = next`. Its closure: `.sending` → false; `.answered(revisions)` → some Machine in `value.machines` is live in `reading` and its `state.readAt` covers `revisions`; `.unconfirmed` → a Machine in `value.machines` is live in `reading` and either was not live before or its `observedAt` changed.
   - Readers: `isAttended` → `pendingAttendance[id]?.value.attended ?? …`; `attendedOwners(for:)` falls back to `pendingAttendance[id]?.value.machines`; `canSetAttended` checks `pendingAttendance[id]?.isSending`.
2. **The one behavior difference.** Today an answered attendance keeps the owners captured at tap time, which is empty for Work attended nowhere. After this change it carries the Machine that answered. Between the answer and that Machine's next reading, `attendanceHelp` names that Machine instead of "this Mac", and `canSetAttended` requires it to be live. Cover it with one `WorkStoreTests` case. If it turns out to break an existing test, keep the tap-time owners and carry the answering Machine as a third `Attendance` field instead.
3. **Completion / reopen** — `pendingEnded = RevisionFencedWrites<WorkId, Bool>()`, `completedWork: Set<WorkId> = []`.
   - `confirm(_ id:, ended:, at revisions:)`: `pendingEnded.hold(id, ended, at: revisions)`; release against `projectionRevisions`; `ended ? completedWork.insert(id) : completedWork.remove(id)`.
   - `ended(_ id:) -> Bool?`: `pendingEnded[id]?.value` → `projection.work(id).map { $0.ended != nil }` → `completedWork.contains(id) ? true : nil`.
   - `rebuildProjection`: release `pendingEnded` where `list?.revisions` covers the entry's revisions. Nothing touches `completedWork` here.

## Source of Truth & Affected Surfaces

- **Canonical sources of truth:**
  - Attendance: live `machines.state` (`MachineState.readAt`, `WorkExecution.attended`) projected into `WorkStore.projection.attendedOwners`.
  - Ended: `work.ls` (`WorkList.revisions`, `Work.ended`) projected into `WorkStore.projection.work(_:)` and `WorkStore.projectionRevisions`.
- **Consumers (unchanged interfaces):**
  - Attendance: `WorkStore.isAttended(_:)`, `attendedWork`, `canSetAttended(_:)`, `attendanceHelp(_:)`, `canApply(.unattend, to:)`, `WorkWindow.triage(.unattend)`, `WorkWindow.undoTriage()`.
  - Completion: `WorkStore.ended(_:)`, `WorkReviewView` (`ReviewGroups`), `WorkWindow.triage(.complete)`, `WorkWindow.undoTriage()`.
- **Sibling clients:** Loopflow Mobile (`TaskFeed`, `MobileReviewView`) and Desktop `WorkMemoryView` use `PendingChanges`. No changes.
- **Absent / error semantics:**
  - Attendance: `outcome_unknown` drops when no Machine was captured and otherwise holds `.unconfirmed` until one reports live anew; a definite refusal restores the previous entry and re-checks coverage; cached reports never release anything.
  - Completion / reopen: stays non-optimistic, so Review's `Complete` button remains mounted and disabled while `triaging` (`WorkReviewTests.inlineCompletionKeepsSelectionAndUndoRestoresTheOpenGroup`). Nil or empty revisions hold nothing, so the list wins at once when it names the Work and `completedWork` answers when it does not. Completion from outside Desktop with Done filtered off stays `nil` until Review reloads (unchanged from PR #2335).

## Boundaries & Security

- **No UI changes:** internal `WorkStore` state; no `Visual Intent` block or screenshot QA.
- **Swift 6.2.3 `-O` CopyPropagation crash:** the release closures in `WorkStore` must not bind `MachineReport` across the `state` read. Keep chained optional access (`reading.machines[id]?.stateReach.isLive == true && reading.machines[id]?.state?.readAt.covers(revisions) == true`). This host cannot compile Swift 6.2, so CI is the first place this shows.
- **`@Observable` mutation hygiene:** a `mutating func` on a stored struct of `@Observable WorkStore` fires `withMutation` even when nothing changes. In `rebuildProjection`, skip when `isEmpty`, release on a local copy, and assign back only when `release` returns `true`.
- **Project files:** `swift/Package.swift` and `swift/project.yml` discover `.swift` files under `swift/LoopflowMac/` and `swift/LoopflowTests/`; no manifest edits.
- **Security & privacy:** no auth, secrets, outbound data, untrusted input, or wire changes.

## What Goes

From `swift/LoopflowMac/Work/WorkStore.swift`:
- `private struct AttendanceChange` and `AttendanceChange.Phase`
- `private var confirmedEnded: [WorkId: (ended: Bool, at: Revisions?)]`
- `private func finishAttendance(_:requestID:phase:)`
- `private func releaseAnswered(_:in:)`
- `private func reconcileAttendance(with:)`

**Exclusions:** `PendingChanges`, `WorkTransport`, `LiveWorkTransport`, `WorkWindow`, `ReviewGroups`, Mobile targets, `docs/surfaces.md`.

## Passes

One pass.

1. **Add `RevisionFencedWrites` and rewire `WorkStore`** as above.
2. **Tests:**
   - `WorkStoreTests`: direct `RevisionFencedWrites` cases — begin/answer/release; a superseded request ID is ignored by `answer`, `markUnconfirmed`, and `restore`; nil and empty `Revisions` hold nothing; `restore` puts back an answered predecessor that the caller's release then drops; `release` returns `false` when nothing was dropped.
   - `WorkStoreTests`: the attendance difference in *Wiring* step 2.
   - `WorkReviewTests.confirmedChangesStandUntilTheWorkListCatchesUp` must pass unedited. It already pins the fence, the Done-filter round trip, and the unversioned confirmation.
3. **Checks:** `uv run python scripts/check_repo_rules.py`, `uv run python scripts/check_architecture.py`, and the acceptance filter on a Swift 6.2 host or CI.

## Review targets

Checkable at built review:

- `RevisionFencedWrites` has two type parameters and no `Token`, `Scope`, or `Void` extension; `git grep -n 'Scope\|Token' swift/LoopflowMac/Work/RevisionFencedWrites.swift` prints nothing.
- No helper operation is unused: each of `begin`, `hold`, `answer`, `markUnconfirmed`, `restore`, `release` has a production caller in `WorkStore.swift`.
- `completedWork` is written only in `WorkStore.confirm`; `rebuildProjection` does not mention it.
- `WorkReviewTests.confirmedChangesStandUntilTheWorkListCatchesUp` and `inlineCompletionKeepsSelectionAndUndoRestoresTheOpenGroup` are unedited and green.
- `git grep -n 'AttendanceChange\|confirmedEnded\|finishAttendance\|releaseAnswered\|reconcileAttendance' swift/` prints nothing.
- `WorkStore.swift` plus `RevisionFencedWrites.swift` add no more than about 40 net production lines over base. More than that means the helper grew past what the two callers share.

## Deferred findings

For `ship-review`. None blocks this work.

- **d1 — `PendingChanges` is the same rule a third time (challenges the recorded scope).** Desktop `Complete` sends the same `work.complete` write Mobile sends through `PendingChanges`, and reads one list from the local server, which is the single-reading shape `PendingChanges` serves. Routing Desktop completion through it would leave attendance as the only user of the new helper, and would make Desktop `Complete` optimistic with ordered Complete/Reopen. That changes visible behavior (the button test above pins non-optimistic) and brings link state and 24h retry with it. The recorded direction (ship-review f2, choice 2a on PR #2335) names `pendingAttendance` + `confirmedEnded` as the pair, so this plan follows it. Separate outcome, medium: `WorkWindow.triage`, `WorkStore`, two mounted tests, `docs/surfaces.md`.
- **d2 — `completedWork` and PR #2335's known limit share one root.** The open-only `work.ls` cannot say "ended" as distinct from "not here", so Desktop remembers its own completions and has no answer for completions made elsewhere while Done is off. A reading that names Work ended since it was last listed (or Desktop always reading ended Work and filtering in the projection) deletes `completedWork` and the limit together. Separate outcome: a wire shape in Rust and Swift with DTO fixtures, or a measured list-size cost.
- **d3 — note.** `completedWork` grows by one ID per completion for the life of the process. Not worth a rule until someone measures a problem.
- **d4 — note.** After this work "no revisions, nothing to hold" is written in two places (`RevisionFencedWrites.hold`, `PendingChanges.recordAnswer`). d1 or moving the helper into `Loopflow` would make it one.
