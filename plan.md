# Abandon one Work from where you are looking at it (Desktop)

Indivisible change, one PR, Swift only. No wire, Rust, or migration changes.

## Problem

Desktop can abandon Work only through the sidebar batch bar: ⌘-click a row to
start a selection, then **Abandon…**. Mobile offers **Abandon Work…** in the
Work's own menu. Cancelling the one Task in front of you on Desktop means
detouring through a selection gesture built for several.

## Experience

Wherever a Work's row appears, right-click it and choose **Abandon Work…**.
On a Work page, press ⌘K, type "aban", Return. Both open the existing ending
sheet naming that one Work; nothing is written until the sheet is answered.
Return never confirms.

Three entry points, one call (`window.triage(.abandon, works: [id])`):

1. **Sidebar row** context menu.
2. **All Work / All repositories table row** context menu.
3. **Command Palette** row for the Work on the page: title **Abandon Work…**,
   detail the Work's display name.

Menu order: Open in New Window, Scope Window to “…”, divider, **Abandon Work…**.
Last, behind a divider, plain ink. The ellipsis and the sheet carry the weight;
NSMenu and SwiftUI menus cannot share a destructive tint, and the two row menus
should read the same.

When it shows:

- Open, non-repository Work inside a repository: shown.
- Repository rows, ended rows, unbound Workspaces and Sessions: absent.
- Shown but disabled while its Machine is not live, a triage is in flight, or
  an ending sheet is already open. No tooltip: the batch bar's **Abandon…**
  disables without one and Desktop has no wire sentence for the reason.
- The palette lists only enabled commands, so its row is present only when the
  abandon can start.

The row menu acts on the row clicked, never on a marked batch. The sheet names
exactly what ends, and the batch bar stays the way to abandon several.

## Observations (code at 3e11876de0)

- `WorkWindow.triage(.abandon, works: [id])` already previews, always asks, and
  is covered for a single Work (`childlessAbandonWritesOnlyEligibleWorkWithoutAnotherPreview`).
  The sheet has an `EndWorkSheet · Abandon` snapshot scene. No model work needed.
- Both row menus read `WorkWindow.windowActions(for:)` in `WorkActions.swift`,
  a list of `(title, perform)` tuples with no enabled state or grouping.
  Sidebar: SwiftUI `.contextMenu` in `WorkSidebarView.swift`. Table: `NSMenu`
  in `WorkOutlinerTable.swift`, which separately prepends Attend/Unattend.
- `WorkStore.canApply` mixes structure (open, not a repository, inside one) with
  liveness (owner Machine live). The menu needs them apart: structure decides
  shown, the rest decides enabled.
- The Work page has no Work-level menu. `WindowHeader` carries crumbs, title,
  Waiting and Machine health. `PaneOptionsMenu` belongs to a Session pane. The
  palette is the page's command surface and already scopes commands to the
  canvas (Open File, Toggle Shell). Its `Destination.repositories` is the
  precedent for a command without a `WorkAction` key binding.

## Data structures

```swift
// WorkActions.swift — replaces the (title, perform) tuple
@MainActor struct WorkRowAction: Identifiable {
    enum Group { case window, ending }     // a divider falls where the group changes
    let title: String
    var group: Group = .window
    var enabled = true
    let perform: @MainActor () -> Void
    var id: String { title }
}
```

## Key functions

```swift
extension WorkWindow {
    // was windowActions(for:); it no longer holds only window actions
    func rowActions(for place: ViewAddress.Place) -> [WorkRowAction]
    // The Work on the canvas, when an abandon can start now. Palette reads this.
    var abandonableCanvasWork: Work? { get }
}
extension WorkStore {
    // open, not a repository, inside one. canApply's guard calls this.
    func canEnd(_ id: WorkId) -> Bool
}
```

- `rowActions` appends `WorkRowAction("Abandon Work…", group: .ending,
  enabled: canTriage(.abandon, selection: [id]))` when `store.canEnd(id)`.
  `perform` is `Task { await self.triage(.abandon, works: [id]) }`; `triage`
  rechecks eligibility, so a menu left open across a refresh is safe.
- Sidebar: `ForEach` the actions, `Divider()` at a group change, `.disabled(!enabled)`.
- Table: same list into `NSMenu`, `.separator()` at a group change, `isEnabled`.
  Attend/Unattend stays as it is.
- Palette: `Destination.abandon(WorkId)`; in `prepare`, after Open Repositories,
  append `Row("Abandon Work…", symbol: "command", detail: work.displayName)` with
  keywords `"Command Abandon Work"` when `abandonableCanvasWork` is set. `commit`
  closes the palette, then calls `triage`.

## Constraints

- No new chrome, no `LoopflowDesign` change, no default key binding for a
  destructive command (so not a `WorkAction`).
- Selection is untouched on cancel; on success `write` already drops the id.
- No Undo and no Reopen Notice, as for batch Abandon.

## Visual Intent

- **Chrome budget.** Zero added. One menu item in two existing context menus,
  one palette row. Nothing folded or removed.
- **Hierarchy.** Unchanged at a squint. In the menu, navigation first and the
  ending last behind a divider; in the palette the row sits after the other
  commands and surfaces only when searched.
- **Surfaces and themes.** Native context menus, `PaletteShell.Row`, the existing
  `EndWorkSheet` on `SheetSurface`. No new colour; no destructive tint in menus.
- **Visual verification.** Context menus do not render in the offscreen harness;
  they are verified by the row-action tests. Inspect, in Loopflow Dark, Loopflow
  Light and Terracotta: the existing `EndWorkSheet · Abandon` PNGs (what both
  entry points open) and a new `work-palette-abandon` scene (palette on a Task
  page with "abandon" typed).

## Verify

```bash
cd swift && xcodegen generate
uv run python scripts/test.py --list        # confirm the swift suite is reached
# focused: WorkDesktopNavigationTests, WorkScopeTests, WorkPaletteTests
uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"
```

Expected tests:

- `rowActions` for an open Task ends with **Abandon Work…** in `.ending`;
  performing it sets `asking.works == [id]` and records no triage write.
- Repository and ended Work rows have no `.ending` action.
- With `asking` set, or the owner Machine not live, the action is present and disabled.
- With two other rows marked, performing it asks about the clicked row only and
  leaves `sidebarSelection` intact after Cancel.
- Palette on a Task page finds **Abandon Work…** for "aban"; on All Work and on
  a repository page it does not. Committing it sets `asking`.
- `WorkScopeTests` line 262 moves to `rowActions`.

## Demo

`uv run python scripts/loopflow-dev.py run-debug`, right-click a Task in the
sidebar → **Abandon Work…** → sheet names it → **Abandon Work**; the row leaves
the sidebar. Repeat from the All Work table, then from ⌘K on a Task page.

## Delete — do not maintain

- `windowActions(for:)` and its tuple type; both callers and the test move to
  `rowActions`. Nothing else survives of it.
- The inline structural guard in `canApply`, replaced by `canEnd`.

## Slices

1. `WorkRowAction`, `rowActions`, `canEnd`; sidebar and table menus; tests.
2. Palette destination and row; test; `work-palette-abandon` scene.
3. `docs/surfaces.md`: the context-actions sentence (line ~328), batch triage
   paragraph, and "Desktop checks the Machine…" (line ~1292) name the new entry
   points. Inspect screenshots.

## Follow-ups (not this Task)

- A Work-level `···` menu on the Desktop page with Mobile's set (Complete,
  Attend, Run controls, Copy Work ID). One destructive item does not earn a
  header control; the full set might.
- Attend/Unattend as a `WorkRowAction` so the sidebar and table menus match.

Wave placement: open.
