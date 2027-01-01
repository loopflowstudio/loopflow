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

## Passes

- Pass 1 built in `bacf57bbf2`. `WorkStore.pauseTarget(for:)` returns the existing `WorkTreeProjection.RunPosition`. The regression failed on the previous code with four issues, including two writes after a route change. All 134 focused tests passed together in the final run (`.lf/scratch/triage-final.log`). An embedded WebKit page timed out on the first run and passed both separately and in the combined run with unchanged timing.
- Pass 2 verified `docs/surfaces.md` at `bacf57bbf2` and inspected sidebar triage, Abandon in the palette, and both Review widths across Loopflow Dark, Loopflow Light and Terracotta. All 117 offscreen cases passed. Captures in `.lf/scratch/screenshots/manifest.json`.
- Pass 3 (concept review at `a0993c0675`): each gate matches where the server runs its action; no finding met the bar for another pass. Page: `.lf/scratch/concept-review.html`. The 134-test focused run predates the compress commit; 9 tests in 3 suites passed after it (`.lf/scratch/triage-compress.log`), so the full focused suite is left to gate.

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
- **The list route and the server's pause route are computed separately.** `work_routes` feeds `routes[id]`; `task_execution_route` decides on the Machine. Both read the same claim and placement, and a disagreement ends in the server's refusal Notice. Note only; no real case found.
