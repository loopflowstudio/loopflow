# Each sidebar triage action is gated by the Machine it really uses

Task `85c362`. Single indivisible PR, Swift only (Desktop) + `docs/surfaces.md`. No wire, protocol, storage, or server change.

## Outcome & demo

Each Desktop triage action (`Pause`, `Complete`, `Abandon`, `Unattend`) gates on the Machine that actually executes it, rather than guessing `owner ?? reports ?? this Mac`:

- **Pause** follows `WorkList.routes[id]` (matching Attend from PR #2550), requires that Machine to be live and reporting a live non-ended `primaryRun`, and pins that Machine on `run.pause`.
- **Complete** (`Runs::Here`) requires only this Mac (`localMachineId`) to be live, unblocking Review's **Open merged** checkmark and sidebar Complete for teammate-owned, rental-owned, and cached-only merged Work.
- **Abandon** (`Runs::Here`) drops the `owner?.machineId` guess, requires this Mac to be live, and keeps the cached-only guard (when Machines report the Work and every report is cached, Abandon stays disabled and names the Machine when all cached reports come from one).
- **Unattend** is unchanged (`isAttended(id) && canSetAttended(id)` over every holding Machine).

**Headless acceptance check:**

```bash
uv run python scripts/test.py --list
scripts/test_desktop.sh --filter 'WorkStoreTests|WorkDesktopNavigationTests|WorkPortfolioTests|WorkPaletteShellTests|DesignDisciplineTests|DesignRatchetTests'
```

Must pass including a new Pause test that fails at `5151d2e06c`: `publishRoute(mini, for: work)` while the laptop reports `work`'s live Run → `canApply(.pause, to: work)` is `false` (was `true`); when route and live Run agree on `mini`, `canApply(.pause, to: work)` is `true` and `triage(.pause, ...)` records a pinned write naming `mini`.

**Real-Mac demo:** `lf config set machine.tasks mini` in a repository and start a Run on a Task there. The Attend bell reads `… on Mini.`, Pause pauses it on Mini, and taking Mini offline disables both. In Review → **Open merged**, Work merged from a released rental or offline Machine has an enabled **Complete** checkmark while this Mac is live.

## Noun inventory

| Noun | Disposition | Reason / behavior |
| --- | --- | --- |
| `WorkStore.triageRoute(for:)` | deleted | Action-blind guess (`owner ?? reports ?? this Mac`); none of Pause, Complete, or Abandon shares that rule. |
| `owner?.machineId` branch in `triageRoute` | deleted | Misroutes teammate-owned Work and `machine.tasks` overrides; disables Complete/Abandon when a teammate's Machine is absent from this fleet. |
| `WorkTransport.pauseWork(_:run:)` | deleted | Unpinned signature (`machine: nil`); replaced by `pauseWork(_:run:on:)`. |
| `WorkList.routes` (`projection.list?.routes[id]`) | survives | Canonical server-computed default route Machine (protocol 81), shared by Attend and Pause. |
| `WorkStore.WriteRoute` | survives | Distinguishes `.live` from `.offline(String?)` so `abandonAction` and `attendanceHelp` can name a single blocking Machine. |
| `WorkStore.triageRoute(_:for:)` (action-aware, planned) | deleted before built | Its Unattend arm had no caller and Pause never shows a `WriteRoute`; it restated `canApply`. |
| `WorkStore.endRoute(_:for:)` | new | The one place a `WriteRoute` reason is needed: Complete and Abandon, both on this Mac. Returns `.live`, `.offline(String?)`, or `nil` (ineligible). |
| `WorkStore.currentRun(of:)` | survives (reshaped) | Returns `(run: RunId, machine: String)?` filtered to `machine == routes[id]`, `cachedAt == nil`, non-ended `primaryRun` so gate and pinned write read one pair. |
| `WorkStore.canApply(_:to:)` | survives | Switches once over attendance, Pause (`currentRun` on a live Machine), and endings (`endRoute`). Single eligibility + live-gate predicate used by sidebar triage, Review checkmark (`canTriage`), and `WorkWindow.write`. |
| `WorkTransport.pauseWork(_:run:on:)` | survives (reshaped) | Pins `machine` on `.runPause(work:run:machine:)` (field already exists on `ServedWrite.runPause`), matching Attend and Mobile. |
| `WorkStore.offlineReason(_:for:)` | survives | Formats `.offline(String?)` for `attendanceHelp` (including its `owner?.machineId` sentence for Attend) and `abandonAction`. |
| `WorkTriageAction` | survives | Enum of triage verbs (`.unattend`, `.pause`, `.end(.complete)`, `.end(.abandon)`). |
| `WorkFixtureTransport.pauseWrites` | survives (test-only) | Records `(work, run, machine)` on fixture Pause calls (matching `attendWrites`) so tests assert the pinned Machine. |

Migration-only pieces: none.

## Design

```swift
// WorkStore.swift
/// Open Work inside a repository: what Pause, Complete, and Abandon act on.
private func triageable(_ id: WorkId) -> Bool {
    guard let work = projection.work(id), ended(id) == false, !work.isRepository else { return false }
    return projection.ancestors(of: id).contains(where: \.isRepository)
}

/// Complete and Abandon run on this Mac (`Runs::Here`).
func endRoute(_ ending: WorkEnding, for id: WorkId) -> WriteRoute? {
    guard triageable(id) else { return nil }
    let reports = projection.states[id] ?? []
    if ending == .abandon, let first = reports.first, reports.allSatisfy({ $0.cachedAt != nil }) {
        return .offline(reports.allSatisfy { $0.machine == first.machine } ? first.machine : nil)
    }
    return route(through: localMachineId.map { [$0] } ?? [])
}

func canApply(_ action: WorkTriageAction, to id: WorkId) -> Bool {
    switch action {
    case .unattend: return isAttended(id) && canSetAttended(id)
    case .pause: return triageable(id) && currentRun(of: id).map { isLive($0.machine) } == true
    case .end(let ending): return endRoute(ending, for: id) == .live
    }
}

/// The Run the Work's route Machine reports live as its current one.
func currentRun(of id: WorkId) -> (run: RunId, machine: String)? {
    guard let machine = projection.list?.routes[id] else { return nil }
    guard let run = (projection.states[id] ?? []).lazy
        .filter({ $0.machine == machine && $0.cachedAt == nil })
        .compactMap(\.value.primaryRun)
        .first(where: { $0.state != .ended })?.id else { return nil }
    return (run, machine)
}
```

Three rules, three owners, matching the server catalog: attendance (`holders(of:)`, `work.attend`), a Run write on the Run's Machine (`currentRun(of:)`, `run.pause` is `Runs::OnWork`), and an ending on this Mac (`endRoute`, `work.complete` / `work.abandon` are `Runs::Here`). No function takes a `WorkTriageAction` it can only partly answer: only Abandon shows a `WriteRoute` reason, so only endings return one. Pause returns a `Bool`; a Pause tooltip (excluded below) would add its reason then.

Transport & callers:
- `WorkTransport.pauseWork(_ work: WorkId, run: RunId, on machine: String) async throws`
- `LiveWorkTransport.pauseWork`: `_ = try await write(.runPause(work: work, run: run, machine: machine), requestID: UUID().uuidString)`
- `WorkWindow.write`: `.pause` reads `guard let target = store.currentRun(of: id) else { continue }` and calls `store.transport.pauseWork(id, run: target.run, on: target.machine)`.
- `WorkActions.abandonAction(for:)`: calls `store.endRoute(.abandon, for: id)`.

## Source of truth & affected surfaces

| Surface | Canonical source | Behavior & absent/error states |
| --- | --- | --- |
| Desktop `Pause` (`WorkSidebarView` → `WorkWindow.write` → `LiveWorkTransport`) | `WorkList.routes[id]` + live `FleetState` report on that Machine | `routes[id] == nil`, route Machine offline, or no live non-ended `primaryRun` on that Machine → disabled. During a Work move (destination in `routes[id]`, source still holds pause via `task_pause_route`) → disabled for that window (same window where unpinned Pause is already refused on the server). Stale route at click time → pinned `run.pause` reaches the named Machine (`route_to(work, Some(id))`), which refuses with `Conflict: Task … runs on Machine …`, surfaced via `triageFailure`. |
| Desktop `Complete` (`WorkSidebarView`, `WorkReviewView.complete(_:)`) | `localMachineId` live in `FleetState` | `localMachineId == nil` or offline → disabled. Teammate-owned, rental-owned, or cached-only Work → enabled while this Mac is live. |
| Desktop `Abandon` (`WorkSidebarView`, `WorkActions.abandonAction`, `WorkPalette` `⌘K`) | `localMachineId` live + `projection.states[id]` freshness | Ineligible (ended, repository, outside repo) → `nil` (omitted from menu and `⌘K`). Non-empty `reports` all cached → disabled (`"<Name> is offline."` if one Machine, else `"No live Machine reports this Work."`). Otherwise gated on `localMachineId` live (`"This Mac is offline."` / `"No live Machine reports this Work."`). |
| Desktop `Attend` / `Unattend` | `WorkList.routes[id]` / `holders(of:)` | Unchanged. `offlineReason`'s `owner?.machineId` branch still serves Attend. |
| Server (`rust/loopflow/src/server/catalog.rs`, `write.rs`, `ops/run/read.rs`, `ops/task/pause.rs`) | `run.pause` is `Runs::OnWork` (destination checks `task_pause_route == self`); `work.complete` and `work.abandon` are `Runs::Here` | Already matches; no Rust changes. |
| Sibling platforms (traced, out of scope) | **Mobile** (`MobileWorkList.swift:164`, `WorkPanelsView.swift:311`, `WorkListView.swift:234,246`) talks to one paired remote Mac; already pins `run.pause` to `row.runningRun.machine` and sends `work.complete`/`work.abandon` without an owner gate; does not read `WorkList.routes`. **CLI** routes `run.pause` via `Runs::OnWork` and runs `work.complete`/`work.abandon` locally (`Runs::Here`). | No Mobile or CLI changes in this Task. |
| Docs (`docs/surfaces.md`) | Triage & Abandon section (`:557-568`) and Attend neighbor (`:455-485`) | Drop `"The owning Machine may be offline"` from Abandon; state Pause follows the same Machine as Attend, Complete needs only this Mac, and Abandon needs this Mac without cached-only reports. |

## Boundaries & security

- Pure O(reports-per-Work) in-memory checks on `@MainActor`; zero added I/O, network calls, or wire fields.
- Pinned `run.pause` guarantees a stale `WorkList` becomes an explicit Conflict refusal on the shown Machine rather than silently pausing a Run on a different Machine.
- No auth, secrets, outbound data, or untrusted-input changes; `lf security-review` is not needed.

## What goes

**Deleted in this change:**
- `WorkStore.triageRoute(for:)` (not replaced by another action-wide route) and its `if let owner = work.owner?.machineId` branch in `swift/LoopflowMac/Work/WorkStore.swift`.
- `WorkTransport.pauseWork(_:run:)` (unpinned signature) in `swift/Loopflow/Services/WorkTransport.swift`, `swift/LoopflowMac/Work/LiveWorkTransport.swift`, and `swift/LoopflowTests/WorkFixtureTransport.swift`.
- Obsolete teammate-owner disabled-Abandon assertions in `WorkDesktopNavigationTests.attendanceUsesTheRouteOrLiveHoldersEvenWhenATeammatesMachineIsOffline`.
- `"The owning Machine may be offline"` as a disabled-Abandon reason in `docs/surfaces.md:565-566`.

**Kept deliberately:**
- `WorkStore.offlineReason`'s `owner?.machineId` fallback (still serves Attend when a claim Machine is outside the fleet).
- Abandon's cached-reports rule and `WorkDesktopNavigationTests.abandonIsHiddenForIneligibleWorkAndDisabledOnlyInMenusWhenOffline`.
- `WorkFixtureTransport`'s default `routes` (`laptopId` for all fixture works) — `WorkStoreTests.cachedPeerAloneCannotBlockFirstAttendOrEnableItWhileThisMacIsOffline` relies on `routes[fixture-4] == laptopId`.

**Exclusions / follow-ups (not this Task):**
- Routing `work.abandon` to the Machine holding the checkout/Run instead of `Runs::Here` (see `.lf/scratch/questions.md`).
- Adding a tooltip to the sidebar **Pause** button so disabled Pause names the offline Machine.
- Teaching Mobile to read `WorkList.routes`.

## Passes

### Pass 1 — Per-rule gates, pinned `pauseWork`, and tests

1. Update `WorkStore.swift` (delete `triageRoute(for:)`; add `triageable(_:)` and `endRoute(_:for:)`; `currentRun(of:)` returns `(run: RunId, machine: String)?`; `canApply(_:to:)` switches over the three rules).
2. Update `WorkTransport.swift`, `LiveWorkTransport.swift`, `WorkWindow.swift`, `WorkActions.swift`, and `WorkFixtureTransport.swift` (add `pauseWrites` recording `(work, run, machine)`).
3. Update existing tests that relied on the old guess or omitted `localMachineId`:
   - `WorkDesktopNavigationTests.batchLifecycleKeepsOnlySuccessfulCompletionsForUndo`: `fixture-4`'s Run is reported by `secondId` while `WorkFixtureTransport` defaults `routes[fixture-4] = laptopId` → `publishRoute(peer, for: first)` before `triage(.pause, ...)` and assert `pauseWrites` pinned `peer`.
   - `WorkPortfolioTests.unattendNeedsEveryAttendingMachineOnline`: pass `localMachineId: "desk"` to `withPalette(snapshot, localMachineId: "desk")` so Abandon's local-Mac gate is exercised honestly.
   - `WorkDesktopNavigationTests.attendanceUsesTheRouteOrLiveHoldersEvenWhenATeammatesMachineIsOffline`: pass `localMachineId: "desk"` and update expectations — teammate-owned `working`, `failed`, and `intermediate` now enable Abandon and Complete (while `stale` stays disabled for Abandon with `"No live Machine reports this Work."` and enabled for Complete).
4. Add focused tests in `WorkStoreTests` / `WorkDesktopNavigationTests`:
   - **Pause follows route & pins Machine:** `publishRoute(mini)` for Work whose Run the laptop reports → `canApply(.pause)` is `false`; route and live Run both on `mini` → `canApply(.pause)` is `true` and `triage(.pause)` records `machine == mini`; `publishRoute` flips away from `mini` before `triage(.pause)` → `canApply(.pause)` becomes `false` and no write is sent; `publishRoute(nil)` (unresolved route) → `canApply(.pause)` is `false`; taking `mini` offline disables Pause.
   - **Complete needs only this Mac:** teammate-owned Work and cached-only Work enable `canApply(.complete)` and Review's `canTriage(.complete, selection:)` while this Mac is live; disconnecting this Mac disables Complete.
   - **Abandon without owner guess:** teammate-owned Work with live or no reports enables **Abandon Work…** while this Mac is live; cached-only reports still disable it and name the single Machine (or `"No live Machine reports this Work."` across multiple); disconnecting this Mac disables it with `"This Mac is offline."`.
   - Rename `WorkStoreTests.unreportedWorkUsesItsListedRouteForAttendAndThisMacForAbandon` if expanded to cover Complete as well.
5. Run `scripts/test_desktop.sh --filter 'WorkStoreTests|WorkDesktopNavigationTests|WorkPortfolioTests|WorkPaletteShellTests|DesignDisciplineTests|DesignRatchetTests'`.

### Pass 2 — Docs & desktop visual verification

1. Edited docs: `docs/surfaces.md` (**Attend and Unattend**, **Triage and scoped Undo**, and **Review → Open merged**) — verify the prose still matches after Pass 1 lands.
2. Run `uv run python scripts/test.py --list` to confirm affected suites and run `uv run python scripts/loopflow-dev.py screenshots` (inspecting rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` per `DESIGN.md` before publishing).

## Visual Intent

- **Chrome budget.** Nothing added, folded, or removed; only enablement of existing sidebar triage buttons, Review's **Complete** checkmark, and the **Abandon Work…** row menu / `⌘K` item changes.
- **Hierarchy.** Unchanged; `sidebarFirstControl.minY == topRowStage.minY` and existing typography/disabled ink stand.
- **Surfaces and themes.** Existing `LoopflowButtonStyle(.quiet)` triage buttons and `WorkRowAction` menu rows; zero new primitives or colors across all 24 themes.
- **Visual verification.** No pixel changes for any already-rendered enabled/disabled state, so existing screenshot catalog entries stand; the desktop flow still renders and directly inspects `uv run python scripts/loopflow-dev.py screenshots` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Deferred findings

For `ship-review`. None blocks this Task.

- **Pause is stricter on Desktop than on Mobile during a Work move.** Mobile pins `run.pause` to the Machine reporting the Run (`MobileWorkList.runningRun.machine`). Desktop pins the same Machine but also requires `routes[id]` to equal it. While a move is `leaving`, the source still holds pause (`task_pause_route`) and still reports the Run, but `routes[id]` already names the destination: Mobile can pause, Desktop shows Pause disabled. Kept because the Task's direction is that Attend and Pause never name different Machines, and `routes[id]` picks one report when two Machines report a live Run. Alternative: gate on the Run's Machine alone and use `routes[id]` only to break a tie.
- **Abandon's cached-only rule protects one of two equal cases.** `work.abandon` runs on this Mac either way. Work held by an offline Machine is refused; Work running on a live Machine is abandoned here without stopping its Run there. Separate outcome (route `work.abandon` to the holding Machine, Rust catalog + tests); see `.lf/scratch/questions.md`.
- **Complete and Abandon now reach a teammate's Task from this Mac.** Matches `lf complete` / `lf abandon` on the same Mac. If it should be off, it needs an ownership rule, not Machine liveness. Separate outcome.
- **Disabled Pause gives no reason.** Attend's tooltip names the offline Machine; Pause on the same Machine is silently grey. Small follow-up in `WorkSidebarView`.
