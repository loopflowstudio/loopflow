# Scoped left pane and independent Work windows

Task f1349a, under LOO-1270. Flow: `desktop`.

## What to build

Every Work window has a **scope**: All repositories, one Repository, or one Wave.
The left pane shows only Work inside the scope. Any number of Work windows can be
open, each with its own scope, selection, history, sidebar state and seams.

Standing direction this serves (master-plan, LOO-1270): "Support **both** one
window per Repo AND one unified sidebar across all Repos."

### The experience

- **Scope header.** The first control in the sidebar is the scope itself:
  `[L] loopflow ⌄` for a Repository (neutral one-letter monogram), `flow ⌄` for a
  Wave, `All repositories ⌄` otherwise. Clicking it opens the picker: All
  repositories, then each Repository with its Waves indented beneath, a checkmark
  on the current one, and `Open in New Window` last.
- **Back link.** In a scoped window the title strip directly above the header
  (right of the sidebar toggle) carries a quiet `‹ loopflow` / `‹ All repositories`
  link to the parent scope. At All repositories the strip holds only the toggle.
- **Everything in the left pane follows the scope:** tree rows start at the
  scope's children, Waiting/Working chip counts count the scope, `⌘1…9`
  target the scoped rows. Portfolio (`M`) lists the scope's subtree; its
  `Repositories | All records` switch shows only at All repositories.
- **Location is said once.** With the sidebar showing, header crumbs drop the
  scope and everything above it. With the sidebar collapsed they return in full.
  The macOS window title is the scope name (`loopflow`, `loopflow › flow`,
  `Loopflow`), which is what the Window menu and Mission Control show.
- **New windows.** `File ▸ New Window` (`⌘N`) opens a second window at the
  current window's scope. `Open in New Window` in the context menu of any sidebar
  or Portfolio row opens that Work in a window scoped to it (if it is a
  Repository or Wave) or to its nearest enclosing scope, with the Work selected.
  The same menu offers `Scope Window to “flow”` on Repository and Wave rows.
- **The selected Work is always inside the window's scope.** Going somewhere
  outside it (⌘K, a crumb, the Waiting popover, a link, a notification) resolves
  in this order: this window if its scope contains the target; else the open
  window with the narrowest containing scope, most recently key; else this
  window widens to the nearest scope that contains the target.
- **Relaunch** reopens the same windows at the same scopes and places.
- **Two windows on one Session** each attach their own viewer. The server rule
  already exists: input or focus makes that view the terminal's size owner
  (`transport.rs`, "Input or focus makes this view the owner immediately").

## Demo

Launch the Dev build with three repositories. Pick `loopflow` in the scope header:
the tree narrows, `‹ All repositories` appears above. Right-click `flow` ▸ Open in
New Window: a second window titled `loopflow › flow`. Select different Work in
each, collapse one sidebar, ⌘K a manabot Task from the flow window: it widens
(or an All window comes forward). Quit, relaunch: both windows return as left.

## Shape

Additive series of two, built in this order in one branch:

1. **Scope in the one window** (keystone; shippable alone).
2. **Independent windows** (needs the store split).

The store split is the risk. If the diff passes ~1,500 lines after slice 2 below,
publish slice 1 alone and stack the rest as a second Task. See questions.md.

## Data structures

Scope is a root Work, not a new type: `scope: WorkId?`, `nil` = All repositories.
A Work can be a scope when `work.isRepository || work.shortName != nil` (glossary:
Area; "Desktop calls repository areas Waves").

```swift
struct WorkWindowID: Codable, Hashable { let rawValue: UUID }   // the WindowGroup value

struct WorkWindowState: Codable, Equatable, Identifiable {
    let id: WorkWindowID
    var scope: WorkId?
    var visits: WorkVisitLog
    var sidebarCollapsed, zoomed: Bool
    var sidebarFilter: WorkSidebarFilter
    var expandedWork: Set<WorkId>?
    var portfolioScope: PortfolioScope
    var primarySplitRatio, shellHeightRatio: Double?
}

struct DesktopPreferences: Codable, Equatable {
    var windows: [WorkWindowState]                 // open Work windows, most recently key first
    var shellTabs: [WorkspaceAddress: [String]]    // server shells; shared by all windows
}
```

Today's flat `desktop-preferences.json` decodes as one All-repositories window.

`PortfolioQuery` gains `root: WorkId?`; it is part of the memo key.

**Store split.** `WorkStore` today holds both what Machines report and where the
window is.

- `WorkLibrary` — one per app. Transport, snapshot cache, work list, fleet,
  `projection`, `localMachineId`, stream errors, attendance, checkpoint replies,
  run reads, steer/bind/Workspace commands, attention notifications,
  `observe()`, preferences file, and the open-window registry.
- `WorkStore` — one per window; keeps its name so views keep `let store`.
  `let library`, `state: WorkWindowState`, `window`, palette controller, shell
  dock, companions, composers, triage marks and undo, notices, Portfolio
  search/filter, and its own `WorkSessionDeckStore` (so each window owns its
  terminal surfaces and viewers).

No forwarding properties: views read `store.library.projection`. That rename is
~300 mechanical sites (79 app, the rest tests).

## Key functions

```swift
extension WorkTreeProjection {
    func isScope(_ work: Work) -> Bool
    func scopeParent(of scope: WorkId) -> WorkId?          // nearest ancestor scope; nil = All
    func scope(_ scope: WorkId?, contains place: ViewAddress.Place) -> Bool
        // unbound Workspaces and Sessions belong only to All
    func enclosingScope(of work: WorkId) -> WorkId?
    func scopeChoices(attended: Set<WorkId>) -> [(work: Work, depth: Int, label: String)]
    func rollup(in scope: WorkId?) -> Rollup               // chip counts
}

extension WorkStore {
    func setScope(_ scope: WorkId?)   // keeps the place if still inside, else Portfolio; not a history entry
    func navigate(to: ViewAddress, focus: PaneFocus?)      // now ends in library.route
}

extension WorkLibrary {
    func route(_ address: ViewAddress, from origin: WorkStore?) -> WorkStore   // the three-step rule
    func openWindow(scope: WorkId?, selecting: ViewAddress.Place?) -> WorkWindowID
    func store(for id: WorkWindowID) -> WorkStore          // creates state on first use
    func windowClosed(_ id: WorkWindowID)                  // drops its state unless quitting
}
```

Scene: `WindowGroup(id: "workspace", for: WorkWindowID.self)` with
`.restorationBehavior(.disabled)`; the app delegate reopens
`preferences.windows` at launch, so restoration does not depend on the system
"Close windows when quitting" setting. `showWorkWindow()`, Dock reopen, deep
links, notifications and `--repo` all go through `library.route(_, from: nil)`
(most recently key window as origin; `--repo` opens scoped to that Repository).

New control in `swift/LoopflowDesign/Controls/`: `ScopeHeader(title:monogram:menu:)`
— a borderless `DropdownMenu` sibling at `Typography.textStrong`, row height of
`SidebarRow`. Document it in `DESIGN.md`.

## Constraints and failure

- A scope whose root is gone (ended, set aside, removed) falls back to
  `scopeParent`, but only after the work tree has been read live
  (`publishedWorkTree`), never from a cold or empty cache.
- Changing scope never appends to Back/Forward. Back into a place outside the
  current scope widens like any other navigation.
- Closing the last window keeps the app running; Dock reopen restores it at its
  last scope (keep one retained state when the list would go empty).
- `WorkKeyMonitor` already filters events by window; each window installs its own.
- The header Waiting popover and Machine health stay app-wide.
- Attention-notification focus check (`rebuildProjection`) reads the key
  window's store, not a single `window`.

## Visual Intent

- **Chrome budget.** One new sidebar row (the scope header), which becomes
  `sidebarFirstControl` and stays flush with the top-row panes. The back link
  uses the existing 32 pt title strip, so scoped windows add no further row.
  Folded: crumbs at and above the scope; the Portfolio scope switch in scoped
  windows. No bar repeats the scope name.
- **Hierarchy.** In a squint the canvas title still dominates; the scope header
  is the strongest thing in the sidebar (`textStrong`), the back link is
  `meta` in `textSecondary`, Search and Portfolio recede beneath.
- **Surfaces and themes.** `ScopeHeader` (new), `RexIconButton`,
  `LoopflowButtonStyle(.quiet)` for the back link, `SidebarRow`, `TreeRow`,
  `WindowHeader`. Monogram is a neutral `surfaceElement` tile with `text` ink:
  no hue, no capsule, no accent bar. Sidebar stays on `desk`.
- **Visual verification.** New fixtures in `OffscreenSnapshotHarnessTests`:
  All / Repository / Wave scope, collapsed sidebar in a scoped window, both
  densities; inspect in Loopflow Dark, Loopflow Light and Terracotta via
  `uv run python scripts/loopflow-dev.py screenshots`.

## Verify

```bash
cd swift && xcodebuild test -scheme LoopflowMac \
  -only-testing:LoopflowTests/WorkScopeTests \
  -only-testing:LoopflowTests/WorkWindowBehaviorTests \
  -only-testing:LoopflowTests/WindowFrameInvariantTests < /dev/null
```

(Use whatever invocation `scripts/test.py --list` names for the Swift suite.)
Tests that break when the feature breaks:

- Scoped `portfolioRows` contain only descendants; chip counts equal filtered rows.
- Two `WorkStore`s on one `WorkLibrary`: navigating, collapsing and filtering one
  leaves the other's `state` unchanged; both see the same projection update.
- `route`: inside scope stays; outside prefers the narrowest containing window;
  with none, origin widens to the nearest containing scope.
- Preferences round-trip two windows; the flat file loads as one All window.
- Scope root removed after a live read falls back to parent; before it, holds.
- Frame invariant `sidebarFirstControl.minY == topRowStage.minY` at every scope.

## Delete — do not maintain

- `WorkStore.window` as the app's one window, `DesktopAppDelegate.openWorkWindow`
  and its `openWindow(id: "workspace")` closure, the singleton
  `Window("Loopflow", id: "workspace")`.
- `DesktopPreferences` `LegacyKeys` (`selection`, `collapsedWork`) and
  `legacyCollapsed`; the flat-file read replaces them as the one upgrade path.
- `LoopflowState.swift`'s `selected_repo_path` YAML reader/writer and
  `LoopflowStateTests.swift`: only the tests call it. Keep `LaunchArguments`.
- "Single-window honesty" in `docs/view-ontology.md` and the singleton sentence
  in the Places section: rewrite to the per-window rule.
- Must survive: `PortfolioScope` raw value `"projects"`, `WorkVisitLog` decoding
  of `allWork`/`ready`/`page`, `shellTabs`.

## Slices

1. Scope in one window: projection functions, `PortfolioQuery.root`, `scope` in
   preferences, `ScopeHeader`, back link, crumbs, scoped Portfolio, widen-on-
   navigate, fallback, snapshots.
2. Split `WorkLibrary` / `WorkStore` with no behavior change; all suites green.
3. `WorkWindowState` list, `WindowGroup`, app-owned restore, `route`, window
   titles, per-window deck, close/reopen.
4. `⌘N`, row context menus, picker's `Open in New Window`, `KeyboardShortcutsView`
   row, docs.

## Follow-ups (not here)

- `⌘↩` on a palette result to open it in a new window.
- `lf open --new-window` / a `loopflow://` window parameter.
- Mobile has no scope; nothing changes there.
