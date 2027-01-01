# Each sidebar triage action is gated by the Machine it really uses

Task 85c362. Indivisible change, one PR, Swift only (Desktop). No wire, protocol, or server change.

## Problem

Desktop's sidebar triage asks one question for Pause, Complete and Abandon: `WorkStore.triageRoute(for:)`, which guesses `owner ?? reports ?? this Mac`. None of the three writes follows that guess.

Observed at `5151d2e06c`:

| Action | Wire | Where the server runs it | Desktop gate today |
| --- | --- | --- | --- |
| Attend | `work.attend`, Machine pinned | the pinned Machine | `WorkList.routes[id]` (since #2550) |
| Pause | `run.pause`, `machine: null` | `Runs::OnWork`: the answering Mac resolves `task_execution_route` — the same rule as `work_routes` — and the destination refuses unless `task_pause_route` is itself (`ops/task/pause.rs:71`) | owner, else reports, else this Mac |
| Complete | `work.complete` | `Runs::Here`: the answering Mac, its own store | same guess |
| Abandon | `work.abandon` | `Runs::Here`: the answering Mac; cleanup only touches a checkout on that Mac | same guess |

What a person sees today:

- Teammate-owned Work: the bell says `Attend · … on Mini.` while Pause, Complete and Abandon are disabled for good with `The owning Machine is offline.` — a teammate's Machine is never in this fleet.
- Work merged from a released rental or an offline Machine sits in Review's **Open merged** with a dead **Complete** checkmark, though the write only needs this Mac.
- With `machine.tasks` set, Attend names one Machine and Pause is gated on another.
- Pause takes `currentRun(of:)` from any live Machine, then sends it unpinned. Mobile already pins Pause to the Machine reporting the Run (`MobileWorkList.swift:363`).

## What to build

One gate per action, each reading the Machine that action needs.

- **Pause** goes where Attend goes. Enabled when `routes[id]` is live and that Machine's live report carries a current Run. The write pins that Machine, so a route that changes between the list and the click gets an honest refusal from the Machine that was shown instead of a pause somewhere else. No route entry: unavailable.
- **Complete** needs this Mac and nothing else. Enabled when this Mac is live.
- **Abandon** needs this Mac, and is not done blind: when Machines report the Work and every reading is cached, it stays disabled and names that Machine (today's rule, kept). The `owner` guess leaves.

`Unattend` is untouched (`canSetAttended`).

## Data structures and key functions

No new types. `WriteRoute` stays. `triageRoute` takes the action — one concept, one function:

```swift
// WorkStore.swift
func triageRoute(_ action: WorkTriageAction, for id: WorkId) -> WriteRoute? {
    guard /* unchanged eligibility: open, not a repository, inside one */ else { return nil }
    switch action {
    case .unattend: return route(through: holders(of: id))
    case .pause:    return route(through: pauseMachine(id).map { [$0] } ?? [])
    case .end(.complete): return route(through: localMachineId.map { [$0] } ?? [])
    case .end(.abandon):
        let reports = projection.states[id] ?? []
        if let first = reports.first, reports.allSatisfy({ $0.cachedAt != nil }) {
            return .offline(reports.allSatisfy { $0.machine == first.machine } ? first.machine : nil)
        }
        return route(through: localMachineId.map { [$0] } ?? [])
    }
}

private func pauseMachine(_ id: WorkId) -> String? { projection.list?.routes[id] }

/// The Run the Work's route Machine reports live as its current one.
func currentRun(of id: WorkId) -> (run: RunId, machine: String)? 

func canApply(_ action: WorkTriageAction, to id: WorkId) -> Bool {
    if action == .unattend { return isAttended(id) && canSetAttended(id) }
    if action == .pause && currentRun(of: id) == nil { return false }
    return triageRoute(action, for: id) == .live
}
```

`currentRun(of:)` filters `projection.states[id]` to `machine == routes[id]`, `cachedAt == nil`, non-ended `primaryRun`. Whether `.unattend` keeps its early return or folds into the switch is the implementer's call; behavior must not change.

```swift
// WorkTransport.swift, LiveWorkTransport.swift, WorkFixtureTransport.swift
func pauseWork(_ work: WorkId, run: RunId, on machine: String) async throws
// LiveWorkTransport: .runPause(work: work, run: run, machine: machine)
```

Callers: `WorkWindow.write` (`.pause` passes the pair from `currentRun`), `WorkActions.abandonAction` (`triageRoute(.end(.abandon), for:)`). `offlineReason` is unchanged; it still serves Attend.

The fixture records the pinned Machine, like `attendWrites` does, so tests assert where Pause went.

## Constraints

- Server enforcement already matches: pinned `run.pause` reaches the named Machine (`route_to(work, Some(id))`), which runs it only if `task_pause_route` is itself, else `Conflict: Task … runs on Machine …`. Desktop shows that through `triageFailure`.
- During a Work move, `routes[id]` can name the destination while the source still holds the pause. Pause is disabled for that window (the destination reports no Run yet). Today's unpinned write is refused in the same window, so nothing regresses.
- A cached `WorkList` is as stale as its routes; the pin turns staleness into a refusal, never a misroute.
- No UI layout changes: same buttons, same menu item, same tooltip slot.

## Delete — do not maintain

- The `owner?.machineId` branch of `triageRoute` and the action-blind `triageRoute(for:)` signature.
- Test expectations that pin the guess: `WorkDesktopNavigationTests` `attendanceUsesTheRouteOrLiveHoldersEvenWhenATeammatesMachineIsOffline` (abandon help `Away is offline.` / `The owning Machine is offline.` on teammate-owned rows), and `WorkStoreTests` `unreportedWorkUsesItsListedRouteForAttendAndThisMacForAbandon` only if its name no longer says what it checks.
- `docs/surfaces.md:564-568`: "The owning Machine may be offline" as a reason for disabled Abandon.
- Must survive: `offlineReason`'s owner sentence (Attend can still route to a claim Machine outside the fleet); the cached-reports rule for Abandon; `abandonIsHiddenForIneligibleWorkAndDisabledOnlyInMenusWhenOffline` (`stale` has only cached reports from Away).

## Slices, riskiest first

1. **Pause on the route.** `currentRun` pair, `pauseWork(on:)`, `.pause` gate. Tests on the live fixture: `publishRoute(mini)` for Work whose Run the laptop reports → Pause disabled; route and Run on the same live Machine → enabled and the recorded write names that Machine; route changes after `canApply` → write still names the Machine that reported the Run; no route → disabled.
2. **Complete on this Mac.** Teammate-owned and cached-only Work completes while this Mac is live; nothing completes while it is offline. Cover Review's checkmark through `canTriage(.complete, …)`.
3. **Abandon without the owner guess.** Teammate-owned Work with no cached-only reports enables **Abandon Work…**; cached-only still disables and names the Machine.
4. **Docs.** `docs/surfaces.md` triage paragraph and the Attend section's neighbor: Pause follows the same Machine as Attend; Complete needs only this Mac.

## Verify

Headless, from this checkout:

```bash
uv run python scripts/test.py --list        # expect the swift suite listed
scripts/test_desktop.sh --filter 'WorkStoreTests|WorkDesktopNavigationTests|WorkPortfolioTests|WorkPaletteShellTests'
```

Expected: all pass, including a new case that fails on `5151d2e06c` — route published to Mini, Run reported by the laptop, `canApply(.pause)` is false there and true today. (`test_desktop.sh` forwards its arguments to `swift test`.)

Demo on a real Mac: `lf config set machine.tasks mini` in a repository, start a Run on a Task there. The bell reads `… on Mini.` and Pause pauses it on Mini; take Mini offline and both disable. Open Review → **Open merged** on Work merged from an offline Machine: the checkmark completes it.

## Visual Intent

- **Chrome budget.** Nothing added, folded, or removed; only enablement of existing triage buttons, the Review checkmark, and the **Abandon Work…** menu item changes.
- **Hierarchy.** Unchanged. Disabled controls keep their current receded ink.
- **Surfaces and themes.** Existing `LoopflowButtonStyle(.quiet)` triage buttons and `WorkRowAction` menu rows; no new primitive, no color.
- **Visual verification.** No pixel differs for an enabled or disabled state that already renders, so existing screenshot catalog entries stand; the desktop flow still renders and inspects `screenshots` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Follow-ups (not this Task)

- Whether `work.abandon` should run where the Work's checkout and Run live instead of on the answering Mac. See `questions.md`.
- The sidebar **Pause** button has no tooltip, so a disabled Pause cannot say `Mini is offline.` as the bell does.
