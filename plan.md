# One row menu for Desktop Work rows

Task `1b240e`. Follow-up to `6ab07a` (PR #2518), ship-review d1 choice 1a.
Flow: `desktop`. Small, indivisible Desktop Swift + docs change (~120 lines including tests).

## Outcome & demo

Right-clicking any Work row in the Desktop sidebar or **All repositories** / **All Work** table shows the same menu from one model (`WorkWindow.rowMenu(for:)`):

```text
Attend | Unattend            ← hover: store.attendanceHelp(id)
────────
Open in New Window
Scope Window to “<name>”     ← when store.projection.canScope(id)
────────
Abandon Work…                ← open non-repo Work under a repo; hover explains why when disabled
```

Non-Work rows (`.portfolio`, unbound `.workspace`, unbound `.session`) keep the single navigation section (`Open in New Window`).

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter 'WorkOutlinerRegressionTests|WorkDesktopNavigationTests|WorkScopeTests|DesignDisciplineTests|DesignRatchetTests'
```
Proves:
- `WorkWindow.rowMenu(for:)` returns `[[Attend/Unattend], navigation, [Abandon Work…]?]` for `.work(id)` and `[navigation]` for non-Work places.
- Both `WorkOutlinerTable` (`NSMenu`) and `WorkSidebarView` (`NSHostingView` `.contextMenu` inspected via `menu(for:)`) emit identical item titles, separators, `isEnabled` states, and `NSMenuItem.toolTip` strings (with `nil` on items that have no help).
- Disabled **Abandon Work…** carries the exact offline or triage-busy sentence (`"<Machine> is offline."`, `"This Mac is offline."`, `"The owning Machine is offline."`, `"No live Machine reports this Work."`, or `"Another triage action is in progress."`), while enabled **Abandon Work…** has `help == nil`.
- Stale-menu attendance clicks still honor the captured `attend` intent without flipping after a fleet refresh.
- `DesignDisciplineTests` and `DesignRatchetTests` pass, and `uv run python scripts/loopflow-dev.py screenshots` shows zero unintended sidebar/table diff in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Probes & verified facts

1. **SwiftUI `.contextMenu` `.help` on macOS 26.7.4 (Swift 6.2.3):** Probed with an `NSHostingView` hosting the exact `ForEach` + `Divider` + `Button` structure and inspecting `host.menu(for: rightMouseDownEvent)`.
   - Result: `.help(text)` populates `NSMenuItem.toolTip` on both enabled and `.disabled(true)` items.
   - Detail: `.help("")` sets `toolTip = ""` rather than `nil`, whereas applying `.help(help)` only inside `if let help = action.help` leaves `toolTip == nil`.
   - Decision: Keep the thin SwiftUI `.contextMenu` renderer in `WorkSidebarView.swift` with conditional `.help(help)` — no AppKit `NSMenu` bridge fallback is needed.
2. **Fixture & unnamed-Machine sentence case:**
   - `PortfolioFixture`'s `stale` Work has `owner == nil` and one cached report from `"away"` (`name: "Away"`).
   - `MachineReport.unnamed` is `"another Machine"` (lowercase) and `WorkStore.machineLocation(_:)` returns `"this Mac"` (lowercase), neither of which can start a sentence directly.
   - Decision: Compute the sentence inside `WorkStore.triageAvailability(for:)` using `offlineMachineLabel(_:)` (`id == localMachineId ? "This Mac" : machines[id]?.name`), handling named owner, unnamed owner, local offline, single named cached reporter, and multi/unnamed cached reporters without losing cause context.

## Noun inventory

| Noun | Status | Role / Fate |
|---|---|---|
| `WorkRowAction` (`WorkActions.swift`) | **survives** | Gains `var help: String? = nil`: what hovering the item says. Rule: a disabled item's `help` is the reason it is disabled. Abandon follows it; disabled Attend does not yet (see Deferred findings 1). Single value type describing one row menu item across table, sidebar, and ⌘K. |
| `WorkWindow.rowMenu(for:)` (`WorkActions.swift`) | **survives** | Canonical section builder for every row menu: `[[attendance], navigation, [abandon]?]` for `.work(id)`, `[navigation]` otherwise. |
| `WorkWindow.attendanceAction(for:)` | **not added** (concept review) | One caller. `rowMenu(for:)` builds the Attend/Unattend `WorkRowAction` inline; table and sidebar already share it through `rowMenu`. `abandonAction(for:)` stays separate only because ⌘K calls it. |
| `WorkWindow.abandonAction(for:)` (`WorkActions.swift`) | **survives** | Maps `TriageAvailability` + `canStartTriage` into `enabled` and disabled-only `help`. |
| `WorkStore.TriageAvailability` (`WorkStore.swift`) | **survives** | Reshaped from `case offline` to `case offline(String)` (`Equatable`) carrying the Desktop-local offline sentence alongside `.ineligible` and `.available`. |
| `WorkOutlinerTable.Coordinator.changeAttendance(_:)` | **deleted** | Replaced by the Attend/Unattend `WorkRowAction` from `rowMenu(for:)`, routed through `rowAction(_:)`. |
| Inline Attend `NSMenuItem` + `(WorkId, Bool)` `representedObject` in `WorkOutlinerTable.menu(at:)` | **deleted** | Collapsed into `WorkWindow.rowMenu(for:)`. |
| Separate `disabledReason` type / field | **not added** | Collapsed into `WorkRowAction.help: String?` — one hover string for any item that explains itself. |

Migration-only pieces: none (in-memory Swift UI types only; no storage or wire schema changes).

## Source of truth & affected surfaces

- **Canonical sources:**
  - `WorkStore.triageAvailability(for:)` (`swift/LoopflowMac/Work/WorkStore.swift`) owns Abandon eligibility and offline-cause wording:
    - Not in projection, ended, repository, or outside a repository → `.ineligible`.
    - `work.owner?.machineId == owner`: if `isLive(owner)` → `.available`; else → `.offline("\(offlineMachineLabel(owner) ?? "The owning Machine") is offline.")`.
    - Unowned, `reports.isEmpty`: if `localMachineId.map(isLive) == true` → `.available`; else → `.offline(localMachineId != nil ? "This Mac is offline." : "No live Machine reports this Work.")`.
    - Unowned, `!reports.isEmpty`: if any report has `cachedAt == nil` → `.available`; else let `reportingMachines = Set(reports.map(\.machine))`; if `reportingMachines.count == 1` and `offlineMachineLabel(single)` is non-nil → `.offline("\(label) is offline.")`; else (several reporters, or one unnamed reporter) → `.offline("No live Machine reports this Work.")`.
  - `WorkStore.attendanceHelp(_:)` and `WorkStore.canSetAttended(_:)` remain the single source for Attend/Unattend copy and enablement.
  - `WorkWindow.rowMenu(for:)` (`swift/LoopflowMac/Work/WorkActions.swift`) owns section ordering and action creation:
    - The first section, built inline, captures `let attend = !store.isAttended(id)`, sets `help: store.attendanceHelp(id)`, `enabled: !triaging && store.canSetAttended(id)`, and re-checks `!window.triaging && window.store.canSetAttended(id)` inside `perform` before calling `window.store.setAttended(attend, for: id, notices: window.notices)`.
    - `abandonAction(for:)` checks `triageAvailability(for:)` first: `.ineligible` returns `nil`; `.offline(let reason)` returns disabled with `help: reason` (persistent offline cause wins even if a triage sheet is also up); `.available` returns `enabled: canStartTriage` with `help: canStartTriage ? nil : "Another triage action is in progress."`.
- **Consumers:**
  - `WorkOutlinerTable.Coordinator.menu(at:)` (`swift/LoopflowMac/Work/WorkOutlinerTable.swift`) — loops `window.rowMenu(for: place).enumerated()`, adds separator when `index > 0`, sets `item.toolTip = action.help`, `item.isEnabled = action.enabled`, `item.representedObject = action`.
  - `WorkSidebarRow.body` (`swift/LoopflowMac/Work/WorkSidebarView.swift`) — renders `window.rowMenu(for: .work(entry.id))` in `.contextMenu`, applying `.help(help)` only when `action.help` is non-nil.
  - `WorkPalette.swift` (`swift/LoopflowMac/Work/WorkPalette.swift:204`) — continues filtering `workWindow.abandonAction(for: id)` by `action.enabled`; no behavior change.
  - `WorkStore.canApply(_:to:)` (`swift/LoopflowMac/Work/WorkStore.swift:326`) — continues comparing `triageAvailability(for: id) == .available`; no behavior change.
- **Absent / error / busy states:**
  - Offline sentence is Desktop-local (this client's view of Machine liveness) and stays in Swift, never on the wire.
  - Disabled Attend keeps `store.attendanceHelp(id)` (consistent with the Brief bell and sidebar hover bell).
  - Enabled Abandon has `help == nil` (the title and confirmation sheet already explain the action).

## Boundaries & security

- **Latency / scale:** `rowMenu(for:)` runs only when building a single row's context menu on demand (`O(ancestors + reports)` per clicked row, microseconds). Zero background work or extra subscriptions.
- **Recovery:** Menu clicks re-check live state (`!window.triaging && store.canSetAttended(id)` for Attend; `window.triage` checks `canTriage` for Abandon), so stale open menus across fleet refreshes cannot double-toggle or write while ineligible.
- **Security and privacy:** No auth, secrets, storage, network transport, or untrusted input handling changes. `lf security-review` is not required.

## What goes

- **Deleted code:**
  - `WorkOutlinerTable.Coordinator.changeAttendance(_:)`
  - Inline Attend `NSMenuItem` construction and `(WorkId, Bool)` `representedObject` in `WorkOutlinerTable.Coordinator.menu(at:)`
  - `if menu.numberOfItems > 0` separator guard (replaced by `if index > 0` on enumerated sections)
- **Exclusions (explicitly out of scope):**
  - Changing `attendanceHelp(_:)` when Attend is disabled (shared with Brief and sidebar hover bells).
  - Adding Attend or disabled Abandon to `⌘K` (`WorkPalette.swift`).
  - Loopflow Mobile (`swift/LoopflowiOS/`) and CLI (`rust/`).

## Visual Intent

- **Chrome budget.** No persistent chrome added or removed. `WindowHeader`, `PaneHeader`, sidebar width, and row height are unchanged. One menu section moves from a table-only special case into `rowMenu(for:)`; the sidebar context menu grows by one item (`Attend` / `Unattend`) and one separator.
- **Hierarchy.** Context menu reads state first (`Attend` / `Unattend`), then navigation (`Open in New Window`, optional `Scope Window to “<name>”`), then destructive action (`Abandon Work…`) last behind a separator. Nothing at rest changes; `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` stay untouched.
- **Surfaces and themes.** System `NSMenu` and SwiftUI `.contextMenu` with system tooltips only. Zero `LoopflowDesign` primitives or theme tokens touched; zero new color or status marks introduced.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect affected sidebar and table PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm resting renders remain clean and unchanged. Context menu contents, enabled states, and `NSMenuItem.toolTip` values are verified programmatically in headless `swift test` against both `WorkOutlinerView` and mounted `WorkSidebarView`.

## Passes

### Pass 1 — Unify row menu model, wire tooltips, update tests and docs (complete change)

1. **`swift/LoopflowMac/Work/WorkStore.swift`**
   - Change `TriageAvailability` to `Equatable` with `case offline(String)`.
   - Add private `offlineMachineLabel(_ id: String) -> String?` (`id == localMachineId ? "This Mac" : machines[id]?.name`) and populate the offline sentence in `triageAvailability(for:)`.
2. **`swift/LoopflowMac/Work/WorkActions.swift`**
   - Add `var help: String? = nil` to `WorkRowAction`.
   - In `rowMenu(for:)`, prepend the Attend/Unattend section for `.work(id)`, built inline (no `attendanceAction(for:)` helper).
   - Populate `help` on disabled `abandonAction(for:)` from `.offline(let reason)` or `"Another triage action is in progress."` when `!canStartTriage`.
3. **`swift/LoopflowMac/Work/WorkOutlinerTable.swift`**
   - Delete inline Attend item and `changeAttendance(_:)`.
   - Loop `window.rowMenu(for: place).enumerated()`, set `item.toolTip = action.help`, and insert separators on `index > 0`.
4. **`swift/LoopflowMac/Work/WorkSidebarView.swift`**
   - Inside `.contextMenu`, conditionally apply `.help(help)` when `let help = action.help` (omit `.help` when `nil`).
5. **Tests (`swift/LoopflowTests/`)**
   - `WorkScopeTests.swift`: update `rowMenu(for: .work(sprint))` expectation to `[["Attend"], ["Open in New Window"], ["Abandon Work…"]]`.
   - `WorkDesktopNavigationTests.swift`:
     - Update `abandonIsHiddenForIneligibleWorkAndDisabledOnlyInMenusWhenOffline`: `.work` places without Abandon now have 2 sections (`.portfolio`/`.workspace`/`.session` still 1); assert `stale` Abandon has `help == "Away is offline."`; also cover named offline owner, unnamed offline owner (`"The owning Machine is offline."`), local offline (`"This Mac is offline."`), and multi-cached offline (`"No live Machine reports this Work."`).
     - Update `rowAbandonAsksOnlyAboutTheClickedWorkAndKeepsMarksOnCancel`: assert enabled Abandon has `help == nil` before clicking, and `help == "Another triage action is in progress."` while `asking != nil`.
     - Update `childlessAbandonWritesOnlyEligibleWorkWithoutAnotherPreview`: assert `abandonAction(for: id)?.help == "Another triage action is in progress."` while `triaging` is true during the in-flight write.
     - Add sidebar menu test asserting `rowMenu(for: .work(id)).first?.first` is Attend with `help == store.attendanceHelp(id)` and performing it attends the Work, plus mounting `WorkSidebarView` and verifying its rendered `NSMenu` items and `toolTip`s match `WorkOutlinerTable` (including `toolTip == nil` on navigation items and disabled Abandon tooltip).
   - `WorkOutlinerRegressionTests.swift`: existing `rowMenusOpenTheClickedPlaceOrRescopeOnlyThisWindow` and `outlinerRightClickChangesAttendanceAndClickOpensWithoutRunReads` stay green unchanged, proving table parity, tooltip, and stale-menu capture through `WorkRowAction`.
6. **Docs (`docs/surfaces.md`)** — written in `write-docs`:
   - `docs/surfaces.md` (**Attend and Unattend**, **Triage and scoped Undo**): documented sidebar + table right-click **Attend** / **Unattend** (single-row target even with batch marks, hover shows checkpoint routing) and disabled **Abandon Work…** hover reasons (`Studio Mac is offline.`, `Another triage action is in progress.`, etc.). Keep in sync if copy changes during implementation.
7. **Verification**
   - Run `scripts/test_desktop.sh --filter 'WorkOutlinerRegressionTests|WorkDesktopNavigationTests|WorkScopeTests|DesignDisciplineTests|DesignRatchetTests'`.
   - Run `uv run python scripts/loopflow-dev.py screenshots` and inspect affected PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Deferred findings

Plan-stage concept review (no code yet, so no `## Review targets`). None of these block Pass 1.

1. **Disabled Attend does not say why; disabled Abandon, one section below, does.** With the owner offline, the same menu hovers `Attend · Its checkpoints come to you on Away…` on one greyed item and `Away is offline.` on the other. Recorded constraint (questions.md 1) keeps `attendanceHelp` unchanged; challenge for `ship-review`: lead `attendanceHelp(_:)` with the cause when `!canSetAttended(id)`. That fixes the row menu, the sidebar hover bell and the Brief bell in one place. Separate outcome, about 40 lines with tests.
2. **Two rules answer "is the Machine that takes this write live".** `triageAvailability(for:)` and `canSetAttended(_:)` differ for Work nobody reports (this Mac live vs any Machine live) and neither names the route. Finding 1 would need the second rule to name its Machine too; a shared route (`Machine id?` plus liveness) would feed both sentences. Separate outcome, about 60 lines; first confirm the no-reports difference is intended.
3. **Note: `Another triage action is in progress.` is nearly unreachable by hand.** `asking` is per window and its sheet is modal, so a row menu can open only during the in-flight write. Keep the sentence (one line); the model tests cover it.
4. **Note: prose inside `TriageAvailability.offline(String)`.** The enum is compared by equality in three places and only `.available` / `.ineligible` are matched, so the payload is harmless. If finding 2 lands, the payload becomes the Machine id and the sentence moves to its one reader.
5. **Note: the batch bar's disabled `Abandon…` / `Pause` / `Complete` and ⌘K's omitted Abandon still explain nothing.** Multi-row reasons need a different sentence; no real request yet.
