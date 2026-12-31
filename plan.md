# One row menu for Desktop Work rows

Task 1b240e. Follow-up to 6ab07a (PR #2518), ship-review d1 choice 1a.
Indivisible change, one PR, ~120 lines including tests. Flow: `desktop`.

## Observations (HEAD 1d3fc3e8af)

- Right-clicking the same Work gives two different menus. The All Work table
  (`WorkOutlinerTable.swift:281`) hand-builds **Attend/Unattend** as an
  `NSMenuItem` with its own selector and a `(WorkId, Bool)` tuple, then appends
  `window.rowMenu(for:)`. The sidebar (`WorkSidebarView.swift:385`) renders only
  `rowMenu(for:)`, so it has no Attend item at all; attendance there is the
  hover bell only.
- A disabled **Abandon Work…** says nothing. `abandonAction(for:)`
  (`WorkActions.swift:122`) collapses three causes into `enabled: false`: the
  owning Machine is offline, a triage write is in flight (`triaging`), or a
  confirmation sheet is up (`asking != nil`).
- `store.attendanceHelp(id)` already writes the Attend/Unattend sentence; the
  table item, the sidebar bell, and the Brief bell all show it.
- `TriageAvailability.offline` does not say which Machine.
- ⌘K lists Abandon only when enabled (`WorkPalette.swift:204`). Unchanged here.

## What to build

A right-click on a Work row shows the same menu in the sidebar and the table:

```
Attend | Unattend            ← hover: the attendance sentence
────────
Open in New Window
Scope Window to “name”       ← when the Work can scope
────────
Abandon Work…                ← when disabled, hover says why
```

Non-Work rows (portfolio, unbound Workspace, unbound Session) keep the single
navigation section.

Hovering a disabled Abandon item reads one of:

- `<Machine name> is offline.` when the owner is known (`this Mac is offline.`
  never occurs: a local owner that is not live means no connection at all, and
  `machineLocation` still gives the right words).
- `No live Machine reports this Work.` when there is no owner and every report
  is cached.
- `Another triage action is in progress.` for `triaging` or an open sheet.

Enabled Abandon has no tooltip: the title and the confirmation sheet already
say what happens.

## Data structures

```swift
struct WorkRowAction {
    let title: String
    var help: String? = nil      // hover text; for a disabled item, the reason
    var enabled = true
    let perform: @MainActor (WorkWindow) -> Void
}

enum TriageAvailability: Equatable {
    case ineligible
    case offline(machine: String?)   // owner id when known
    case available
}
```

`help` is the only new field. No separate "disabled reason" type: one string,
shown on hover, whatever the state.

## Key functions (`WorkActions.swift`, `extension WorkWindow`)

```swift
func rowMenu(for place: ViewAddress.Place) -> [[WorkRowAction]]
// .work(id): [[attendance], navigation, [abandon]?]; otherwise [navigation]

func attendanceAction(for id: WorkId) -> WorkRowAction
// title: isAttended ? "Unattend" : "Attend"
// help: store.attendanceHelp(id)
// enabled: !triaging && store.canSetAttended(id)
// perform: captures `attend = !attended`; re-checks
//   `!window.triaging && store.canSetAttended(id)` then
//   `store.setAttended(attend, for: id, notices: window.notices)`

func abandonAction(for id: WorkId) -> WorkRowAction?   // gains help
```

The captured `attend` keeps the table's existing promise: a menu left open
across a fleet refresh does the action it showed, and `setAttended` no-ops when
the state already matches (pinned by
`outlinerRightClickChangesAttendanceAndClickOpensWithoutRunReads`).

Renderers stay thin and separate, one per toolkit:

- Table: `item.toolTip = action.help` in the existing section loop.
- Sidebar: `.help(action.help ?? "")` on the menu `Button`, applied only when
  help is non-nil.

## Constraints

- Attendance is offered for every `.work` place, as the table does today
  (ended and out-of-repository Work included). No new eligibility rule.
- Attendance gates on `triaging`, not `canStartTriage`; do not merge the two.
- The offline sentence is Desktop-local (this client's view of Machine
  liveness), so it lives in Swift, not on the wire.
- ⌘K keeps omitting a disabled Abandon; no Attend command is added there.

## Delete — do not maintain

- `WorkOutlinerTable.Coordinator.changeAttendance(_:)` and the inline Attend
  block in `menu(at:)` with its `(WorkId, Bool)` `representedObject`. The
  `menu.numberOfItems > 0` separator guard becomes a plain section index check.
- Must survive: the Attend item's tooltip and stale-menu behavior, now through
  `WorkRowAction`.

## Visual Intent

- **Chrome budget.** No chrome added or removed. One menu section moves from a
  table-only special case into the shared model; the sidebar menu grows by one
  item and one separator.
- **Hierarchy.** Menu order reads state first (Attend/Unattend), then
  navigation, then the destructive item last behind a separator. Nothing at
  rest changes.
- **Surfaces and themes.** System `NSMenu` and SwiftUI `contextMenu` only; no
  `LoopflowDesign` primitive is touched, no color introduced. Tooltips are the
  system tooltip.
- **Visual verification.** The screenshot script does not open context menus,
  so resting PNGs should be byte-stable; run
  `uv run python scripts/loopflow-dev.py screenshots` and confirm no sidebar or
  table diff in `Loopflow Dark`, `Loopflow Light`, `Terracotta`. The menus are
  checked by hand (below).

## Slices (riskiest first)

1. **Does a SwiftUI context-menu item show `.help`?** Add `help` to
   `WorkRowAction`, set it on Abandon, wire the sidebar `.help`. Build, take a
   Machine offline (or right-click the `stale` fixture Work), hover the disabled
   item. If no tooltip appears, the fallback is to render the sidebar menu
   through the same `NSMenu` builder as the table (move `menu(at:)`'s loop to a
   `NSMenu(sections:window:)` initializer and present it from the row's
   right-click). Do not ship a sidebar that silently lacks the reason.
2. `TriageAvailability.offline(machine:)` and the three sentences.
3. `attendanceAction(for:)` first in `rowMenu`; delete the table special case.
4. Tests and docs.

## Verify

```bash
swift test --package-path swift --filter 'WorkOutlinerRegressionTests|WorkDesktopNavigationTests|WorkScopeTests'
```

(Use the repo's Swift test entry from `uv run python scripts/test.py --list` if
the package path differs.) Expected changes:

- `WorkScopeTests`: sections become
  `[["Attend"], ["Open in New Window"], ["Abandon Work…"]]`.
- `abandonIsHiddenForIneligibleWorkAndDisabledOnlyInMenusWhenOffline`: Work
  places without Abandon have 2 sections, non-Work places 1; the `stale` item
  has `help == "<name> is offline."`.
- `rowAbandonAsksOnlyAboutTheClickedWork…`: while `asking != nil`,
  `abandonAction(for:)?.help == "Another triage action is in progress."`.
- `rowMenusOpenTheClickedPlace…`: table titles unchanged
  (`["Attend", "-", "Open in New Window", "-", "Abandon Work…"]`), which now
  proves the shared path.
- New sidebar assertion: `rowMenu(for: .work(id)).first?.first` is Attend with
  `help == store.attendanceHelp(id)`; performing it attends the Work.

By hand: right-click a sidebar row and a table row for the same Work; the
menus match item for item. Hover Attend: the attendance sentence. Stop a remote
Machine, hover its Work's Abandon: `<name> is offline.`

Docs: `docs/surfaces.md` ~328 and ~431 (sidebar rows also offer
Attend/Unattend on right-click) and ~524 (the disabled command explains itself
on hover).
