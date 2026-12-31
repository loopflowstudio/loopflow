# Abandon one Work from where you are looking at it (Desktop)

Single-PR, Swift-only change (plus `docs/surfaces.md` and `docs/work.md`). No wire, Rust, `LoopflowDesign`, or SQLite migration changes. Follows up PR #2512 (Task `261ec0`), which added batch Abandon to the sidebar triage bar and introduced `EndWorkSheet`.

## Outcome & demo

From any open, non-repository Work inside a repository on Loopflow Desktop, a person can trigger **Abandon Work…** without entering multi-select mode:

1. **Sidebar row** context menu (`WorkSidebarView.swift`).
2. **All Work / All repositories table row** context menu (`WorkOutlinerTable.swift`).
3. **Command Palette** (`⌘K`) while viewing that Work's page (`WorkPalette.swift`): title **Abandon Work…**, note set to `work.displayName` (tail-truncated, read by VoiceOver as `"Abandon Work…, <name>"`).

All three call the existing `window.triage(.abandon, works: [id])`, opening `EndWorkSheet` naming that one Work (and any open descendants). Nothing is written until the sheet is confirmed; `Return` never confirms; cancelling preserves any marked `sidebarSelection`.

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkScopeTests|WorkPaletteShellTests|DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"
```
Passing row-action, scope, palette-shell, and design discipline tests, plus inspected PNGs for `end-work-abandon` and `work-palette-abandon` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

**Interactive demo:**
Run `uv run python scripts/loopflow-dev.py run-debug`, right-click an open Task in the sidebar → **Abandon Work…** → `EndWorkSheet` names that Task → **Abandon Work** → the row leaves the sidebar. Repeat from an **All Work** table row, then from `⌘K` (type `"aban"`, press Return) on a Task page.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `WorkWindow.windowActions(for:)` | **deleted** | Replaced by `rowMenu(for:)`; its `(title, perform)` tuple cannot express sections or disabled state. |
| Inline structural guard in `WorkStore.canApply` | **collapsed** | Moves into `WorkStore.triageSubject(_:)` so `canApply` and row menus share one structural lookup. |
| `WorkRowAction` (`title`, `enabled`, `perform`) | **survives** | One menu item, rendered by both SwiftUI `.contextMenu` and AppKit `NSMenu`. `WorkWindow.rowMenu(for:)` returns `[[WorkRowAction]]`: each inner array is a section, renderers put one divider between sections, and an empty section is never returned. |
| `WorkRowAction.group` (`.window \| .ending`) | **deleted before built** (concept review) | An enum whose only job was divider placement. Sections carry that in the data shape, and Attend/Unattend can later become a first section with no new case. |
| `WorkStore.canEnd(_:)` | **renamed before built** → `triageSubject(_:) -> Work?` (concept review) | `canApply(.pause, …)` would have called `canEnd`, and Pause ends nothing. The lookup returns the Work when it is in the projection, `ended(id) == false`, not a repository, and has a repository ancestor; `canApply` needs that `Work` for its owner check anyway. `ended(id) == false` respects the `pendingEnded` revision fence right after abandon/reopen, before the work-list stream catches up. |
| `WorkStore.canApply(_:to:)` | **survives** | Existing live-triage predicate (`triageSubject` + Run check for `.pause` + live Machine reachability). |
| `WorkWindow.canTriage` / `triage(_:works:)` / `EndWorkSheet` | **survives** | Existing preview, confirmation sheet, and write path; already supports single-Work `[id]` (covered by `childlessAbandonWritesOnlyEligibleWorkWithoutAnotherPreview`). |
| `WorkWindow.abandonableCanvasWork` | **deleted before built** (concept review) | One caller, two conditions. The palette's `open(.search, in:)` checks `case .work(let id) = workWindow.canvas` and `canTriage(.abandon, selection: [id])` inline, which keeps `.workspace` / `.session` / `.portfolio` / repository / ended / offline pages out of the Abandon command without a named property. |
| `WorkPaletteController.Destination.abandon(WorkId)` | **survives** | Palette target for a Work-scoped destructive command with no `WorkAction` key binding (follows `Destination.repositories` precedent). |
| Desktop Work page `···` menu | **excluded** | Desktop has no Work-level `···` menu today; adding header chrome for one rare destructive action violates chrome restraint. Command Palette owns the Work-page entry point; a full Mobile-parity `···` menu belongs to a separate Task if wanted. |
| `WorkAction` shortcut for Abandon | **excluded** | Destructive commands do not carry a default keyboard shortcut. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical state & API:** `WorkStore.projection` + `WorkStore.ended(_:)` (`pendingEnded` revision fence) + `WorkStore.isLive(_:)` + `WorkWindow.canStartTriage`, driving `WorkTransport.completionPreview(_:ending:)` and `WorkTransport.abandonWork(_:children:)`.
- **Consumers (all in `swift/LoopflowMac/Work/`):**
  - `WorkActions.swift`: `WorkRowAction`, `WorkWindow.rowMenu(for:) -> [[WorkRowAction]]`.
    - Sections in order: `[Open in New Window, optional Scope Window to “<name>”]`, then `[Abandon Work…]` (`enabled: canTriage(.abandon, selection: [id])`) only when `store.triageSubject(id) != nil`.
    - `perform` runs `Task { await self.triage(.abandon, works: [id]) }`.
  - `WorkStore.swift`: `triageSubject(_:) -> Work?` called by `canApply` (`guard let work = triageSubject(id)`) and `rowMenu(for:)`.
  - `WorkSidebarView.swift`: renders `window.rowMenu(for: .work(entry.id))` in `.contextMenu`: one `Divider()` between sections, each item with `.disabled(!action.enabled)`.
  - `WorkOutlinerTable.swift`: renders `window.rowMenu(for: place)` into `NSMenu` (`autoenablesItems = false` is already set): one `.separator()` between sections, `item.isEnabled = action.enabled`. Attend/Unattend stays hand-built at the top, so the table menu is the sidebar menu plus that leading item (the sidebar keeps Attend on the hover bell).
  - `WorkPalette.swift`: `Destination.abandon(WorkId)`. In `open(.search, in:)`, after `Open Repositories`, appends `PaletteShell.Row("Abandon Work…", note: work.displayName, symbol: "command")` with keywords `"Command Abandon Work…"` when `workWindow.canvas` is `.work(id)` and `canTriage(.abandon, selection: [id])` holds. Placing `work.displayName` in `note:` (not `detail:`) is required because `PaletteShell.PaletteRowView` applies `.fixedSize()` to `detail` (which would crush `"Abandon Work…"` on long titles) while `note:` tail-truncates and is included in `.accessibilityLabel` (`"Abandon Work…, <name>"`). In `commit`, `dismiss()` runs before `Task { await workWindow.triage(.abandon, works: [id]) }`.
  - `docs/surfaces.md` (updated in `write-docs`): table context actions, single-Work and batch triage section, and "Changes show at once" confirmation rules.
  - `docs/work.md` (updated in `write-docs`): "End Work" Desktop entry points alongside batch triage and Mobile.
- **Sibling surface parity (Mobile vs Desktop):**
  - Mobile (`swift/LoopflowiOS/WorkPanelsView.swift`) puts `Button("Abandon Work…", role: .destructive)` inside the Work page's `···` menu when `!row.isRepository && !row.ended && feed.pendingChanges.acceptsChanges`, confirming via `.confirmationDialog`.
  - Desktop intentionally differs in three documented ways (recorded in `.lf/scratch/questions.md`): (1) Work-page entry is `⌘K` rather than adding a `···` header button for one item; (2) row context menus use plain ink because AppKit `NSMenu` and SwiftUI `.contextMenu` cannot share a destructive tint cleanly and must match each other; (3) row items show disabled (without tooltip, matching the batch bar) while the Machine is offline or triage is busy, whereas the palette lists only enabled commands (matching `WorkAction.commands`).
- **Absent, stale & error states:**
  - Repository rows, ended rows (including rows in the `pendingEnded` fence), and unbound Workspaces/Sessions: **Abandon Work…** is absent from row menus and palette.
  - Owner Machine not live, `triaging == true`, or `asking != nil`: row menu item is shown disabled; palette omits the command.
  - Menu left open across a fleet/work-list refresh: `triage(.abandon, works: [id])` re-checks `canTriage` and `store.canApply`, so stale triggers no-op safely.
  - Right-clicking one row while other rows are marked in `sidebarSelection`: acts strictly on `[id]`; cancelling keeps `sidebarSelection` intact; confirming removes only `id` from `selectedWorkIDs` (existing `write` behavior).
  - Preview or write failure: existing `Notice` path reports the error and preserves state; no Undo and no Reopen Notice (matching batch Abandon).

## Boundaries & security

- **Performance:** `rowMenu(for:)` walks `ancestors(of:)` on demand when a context menu opens ($O(\text{depth})$, bounded by tree depth); the palette check runs once per `⌘K` open. Zero background polling or extra network calls.
- **Recovery / safety:** `Return` never confirms `EndWorkSheet` for `.abandon`; destructive writes require explicit confirmation click. Revision-fenced `ended(id)` blocks accidental double-abandon before the stream update arrives.
- **Security & privacy:** No auth, secrets, credentials, remote transport, or untrusted-input changes. `lf security-review` is not needed.

## Visual Intent

- **Chrome budget.** Zero chrome added; nothing folded or removed. Adds one item behind a divider to two existing context menus and one searchable command row to `PaletteShell`. `WindowHeader` and `PaneHeader` remain untouched.
- **Hierarchy.** Unchanged at a squint (`Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` unchanged). In row menus, navigation actions come first and **Abandon Work…** sits last behind a divider. In `⌘K`, **Abandon Work…** appends after every other command, so it is never the first row and an immediate Return cannot choose it. How far down it sits depends on how many commands are enabled; the plan promises position, not that it is below the fold. Choosing it only opens `EndWorkSheet`, where Return never confirms.
- **Surfaces and themes.** Reuses native context menus, `PaletteShell.Row` (plain ink, `Typography.meta` `textSecondary` note), and `EndWorkSheet` on `SheetSurface`. No new colors, tokens, badges, or destructive tints in menus.
- **Visual verification.** Native context menus do not render in the offscreen harness and are covered by row-action unit/view tests. Before publishing, capture and directly inspect PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` for:
  - Existing `end-work-abandon` (`EndWorkSheet · Abandon`) — what all three entry points open.
  - New `work-palette-abandon` scene in `OffscreenSnapshotHarnessTests.swift` — Command Palette open on the live Task page with `"abandon"` typed, verifying row alignment, truncation, and contrast.

## What goes

- Delete `WorkWindow.windowActions(for:)` and its `(title: String, perform: @MainActor () -> Void)` tuple return type; migrate both callers (`WorkSidebarView.swift`, `WorkOutlinerTable.swift`) and `WorkScopeTests.swift` (line 262 — note `sprint` is open inside `studio`, so its expected section titles become `[["Open in New Window"], ["Abandon Work…"]]`).
- Delete the inline structural guard in `WorkStore.canApply(_:to:)`, binding `work` from `triageSubject(id)` instead.
- Exclusions (not this Task): Desktop Work-page `···` menu, migrating Attend/Unattend into `WorkRowAction`, stepping Back after abandoning the canvas Work (observe in demo first).

## Passes

### Pass 1: Model, row actions, sidebar & table menus, and unit tests
- Add `WorkStore.triageSubject(_:) -> Work?` (using `ended(id) == false`) and route `canApply` through it.
- Replace `WorkWindow.windowActions(for:)` with `WorkRowAction` and `WorkWindow.rowMenu(for:) -> [[WorkRowAction]]`.
- Wire `WorkSidebarView.swift` `.contextMenu` and `WorkOutlinerTable.swift` `NSMenu` to `rowMenu(for:)` with a divider between sections and enabled state.
- Update `WorkScopeTests.swift` line 262 and add focused tests in `WorkDesktopNavigationTests.swift`:
  - Open Task row's last section is `["Abandon Work…"]`; performing it sets `asking?.works == [id]` with zero triage writes.
  - Repository, ended (and revision-fenced `confirm(id, ended: true, ...)`), and unbound rows return one section with no Abandon item.
  - Offline Machine, `triaging`, or open `asking` sheet leaves `"Abandon Work…"` present and disabled (`enabled == false`).
  - With two other rows marked in `sidebarSelection`, performing row Abandon asks only about the clicked row and preserves `sidebarSelection` after cancel.
- Run `scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkScopeTests'`.

### Pass 2: Command Palette, snapshot scene, docs, and visual verification
- Add `WorkPaletteController.Destination.abandon(WorkId)`, append the palette row with `note: work.displayName` when the canvas is `.work(id)` and `canTriage(.abandon, selection: [id])`, and handle `.abandon(id)` in `commit`.
- Add tests in `WorkPaletteShellTests.swift`:
  - On an open Task page, typing `"aban"` surfaces `"Abandon Work…"` with `note == work.displayName`; committing closes the palette and opens `asking` for `[id]`.
  - Absent on All Work / All repositories (`.portfolio`), repository page, unbound Workspace/Session page, ended Work, or when Machine is not live / `asking != nil`.
- Add `.paletteAbandon` (`work-palette-abandon`) scene to `OffscreenSnapshotHarnessTests.swift` (`.live` stage, `openPalette` opens search and sets `text = "abandon"`, waits for `"Abandon Work…, \(work.displayName)"`, cancels palette after capture).
- Verify `docs/surfaces.md` and `docs/work.md` still match the final implementation (already drafted in `write-docs`).
- Run `scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkScopeTests|WorkPaletteShellTests|DesignDisciplineTests|DesignRatchetTests'`, commit any lowered `design_ratchet_baseline.json` if touched, and run `uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"` and inspect `end-work-abandon` and `work-palette-abandon` PNGs across all three themes.

## Deferred findings

For `ship-review`. None blocks this Task.

- **Attend/Unattend is still outside the row menu model.** The table builds it by hand; the sidebar offers it only on the hover bell. Folding it in as the first `rowMenu` section would give both surfaces one menu and add Attend to the sidebar's right-click. It needs a `help` string on `WorkRowAction` (the table item carries `attendanceHelp(id)` as a tooltip). Separate Task, about half a day with tests and docs.
- **Disabled Abandon says nothing about why.** `questions.md` item 4 stands, with one correction: Desktop does have per-item reasons (`attendanceHelp(id)` on the table's Attend item, `PageAway.machine` in Review), just none for triage. Once `WorkRowAction` has `help`, a triage reason is a one-line addition; until then it matches the batch bar.
- **Right-click on a marked row acts on that row only** (`questions.md` item 2). Kept: every other item in the same menu (`Open in New Window`, `Scope Window to…`) already acts on the clicked row, and the sheet names what ends. Challenge to revisit if the demo surprises: act on the marked selection and title it "Abandon N Selected…".
- **The page stays on an abandoned Work** (`questions.md` item 5). Same as Review's single-Work Complete today. Observe in the demo before changing navigation.
- **`triageSubject` changes batch triage at the fence.** A Work reopened but not yet streamed becomes eligible; one abandoned but not yet streamed becomes ineligible. Both are more correct than `work.ended == nil`, and the fenced test in Pass 1 covers the second.
