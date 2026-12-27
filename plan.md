# Scoped left pane and independent Work windows

Task `f1349a` (under `LOO-1270`). Flow: `desktop`.

## Outcome & demo

Every Loopflow Desktop Work window scopes its left pane to **All repositories**, a single **Repository**, or a single **Wave**, and people can open arbitrary independent macOS Work windows at any scope — each with its own location (scope + Place), Back/Forward history, sidebar state, split seams, and terminal viewers. Standing direction (`LOO-1270`): support **both** one window per Repo and one unified sidebar across all Repos.

### The experience

- **Scope header (`ScopeHeader`).** First control in the sidebar (owning `.frameAnchor(.sidebarFirstControl)`). Shows `[L] loopflow ⌄` for a Repository (neutral one-letter monogram tile), `flow ⌄` for a Wave, or `All repositories ⌄` when unscoped. The tree below starts at the scope's children, so the header is the scope Work's only row: it carries that Work's `StatusDot` (silent when idle, exactly as a `TreeRow` would) and the selected fill while the canvas is `.work(scope)`. Clicking opens the scope picker:
  1. When scoped and not on the scope Work itself: `Open “<scope>”` first (its Brief/Sessions — a Wave window's own conversation is one click from the header, never only behind `⌘K`)
  2. `All repositories` (checkmark when active)
  3. Each non-set-aside Repository (with disambiguator when ambiguous) and its open Waves indented beneath; current scope checked
  4. `Open in New Window` (opens a new window at the current scope)
- **Quiet back link.** When scoped (`scope != nil`), the existing `32 pt` sidebar title strip (`WorkSidebarHeader`, right of the sidebar toggle) shows a quiet `‹ loopflow` or `‹ All repositories` link to the parent scope (`LoopflowButtonStyle(.quiet)`, `Typography.meta`, `textSecondary`, tail-truncated inside the ~131 pt remaining at Compact 244 pt width). At All repositories the strip holds only the sidebar toggle.
- **Scoped sidebar & Portfolio.** Tree rows start at `childIds[scope]` (when scoped) or non-set-aside `topLevelIds` (when unscoped). Sidebar and Portfolio `Waiting` / `Working` chip counts are the number of Work below the scope that the same filter would list (never showing `1` when clicking filters to empty). `⌘1…9` target the scoped sidebar rows. Portfolio (`M`) lists the scope's subtree; its `Repositories | All records` switch, unbound Workspaces/Sessions, and `"N set aside"` footer appear only at All repositories.
- **Location is said once.** With the sidebar visible, `WindowHeader` drops the scope and every ancestor above it (so on `flow` itself inside a `flow` window, crumbs are empty; on `f1349a` inside `flow`, crumbs show only `LOO-1270`). With the sidebar collapsed, full crumbs return (including the scope crumb when on Portfolio). The macOS window title matches the scope (`Loopflow`, `loopflow`, `loopflow › flow`) for the Window menu and Mission Control.
- **Spawning & routing.** `File ▸ New Window` (`⌘N`, via `WorkAction.newWindow`) opens a second window at the focused window's scope. Context menus on sidebar and Portfolio rows offer `Open in New Window` (scoped to the row if it is a Repository/Wave, else its nearest enclosing scope, selecting the row) and `Scope Window to “<name>”` on Repository/Wave rows.
- **A window's location is scope + Place, and history holds both.** `WorkVisit` carries `scope: WorkId?` beside `canvas`; the window's scope *is* `visits.current.scope` — there is no second scope field to keep in step. Every visit was inside its scope when recorded, so the containment invariant holds for the whole log by construction.
  - Picking a scope (picker, back link, `Scope Window to “<name>”`) records a visit at the new scope: the canvas stays if the new scope contains it, else becomes `.portfolio`. `WorkVisitLog.record` treats a changed scope as a new visit even when the canvas is unchanged (Portfolio at All → Portfolio at `loopflow`).
  - **Back/Forward and `⌃Tab` restore the visit's scope with its Place and never leave the window.** Back after a widen returns the narrower scope; Back after picking `loopflow` returns All repositories.
  - Navigating to a Place the scope contains keeps the scope. Anything else (`⌘K`, crumb click, header Waiting popover, Repositories window, deep link, macOS notification) routes:
    1. Stay in the origin window if its scope contains the target.
    2. Otherwise focus and navigate the open window with the **narrowest** containing scope (tie-break: most recently key).
    3. Otherwise widen the origin window (or most recently key window): walk up `scopeParent` from its current scope to the first scope that contains the target (`nil` at the top) — the smallest scope holding both where the window was and where it is going. From `loopflow › flow` to a Task in `loopflow › platform` the window becomes `loopflow`; to a Task in another repository it becomes All repositories. It never jumps sideways to the target's own Repository.
- **Relaunch & multi-viewer terminals.** Relaunch reopens the same windows at their scopes and places. Two windows viewing the same Session or Shell each own their own `GhosttySurfacePool` and attach independent server viewers; `rust/loopflow-execution/src/transport.rs` already grants terminal size ownership on input or focus.

### Demo & headless acceptance check

- **Interactive demo (Dev build):** Launch with three repositories. Pick `loopflow` in `ScopeHeader`: the tree narrows to `loopflow`'s children and `‹ All repositories` appears beside the sidebar toggle; `⌘[` returns to All repositories and `⌘]` re-enters `loopflow`. Right-click `flow` ▸ `Open in New Window`: a second window titled `loopflow › flow` opens with `flow` selected. Navigate to different Work in each window, collapse one sidebar, press `⌘K` in the `flow` window and pick a Task in another repo: with an All window open that window comes forward; with none, the `flow` window widens to All repositories and `⌘[` puts it back at `loopflow › flow`. Quit and relaunch: both windows return at their scopes and places.
- **Headless acceptance check:**
  ```bash
  scripts/test_desktop.sh --filter 'WorkScopeTests|WorkWindowBehaviorTests|WindowFrameInvariantTests|DesktopAppDelegateReopenTests|ChromaBudgetTests|DesignDisciplineTests|DesignRatchetTests' < /dev/null
  ```
  Must pass with zero skipped assertions on scope filtering, chip counts equal to filtered row counts (including a Work whose status is Waiting with no person-addressed stop), two independent `WorkWindow`s sharing one `WorkStore`, three-step `route(_:from:)` with common-ancestor widening, Back restoring the previous scope inside the same window, preferences round-trip + flat-file migration, a recorded scope that ended resolving to the nearest live enclosing scope without rewriting history, no ended rows in a window while another window filters Done, `sidebarFirstControl.minY == topRowStage.minY` at every scope and density, neutral chroma on `ScopeHeader`, and design discipline/ratchet checks.

---

## Noun inventory

| Noun | Disposition | Distinct behavior / target |
|---|---|---|
| Scope (`All` / `Repo` / `Wave`) | **collapsed** | `scope: WorkId?` on `WorkVisit` (`nil` = All repositories); the window's scope is `visits.current.scope` resolved against the projection. Eligibility is `work.isRepository \|\| projection.isWave(work)` — no wrapper enum, no separate window field, no fallback mutation. |
| `PortfolioQuery.root` | **collapsed** | `var root: WorkId? = nil` added to existing `PortfolioQuery` (part of `Equatable` memo key). |
| `WorkAction.newWindow` | **collapsed** | Added to existing `WorkAction` (`id: "new-window"`, `⌘N`) so `WorkKeyMonitor` (overriding Ghostty's `cmd+n`), `WorkPalette`, `KeyboardShortcutsView`, `SettingsSearch`, and `File ▸ New Window` share one definition. |
| `WorkWindowID` | **survives** | `struct WorkWindowID: Codable, Hashable { let rawValue: UUID }` — typed scene value for `WindowGroup(id: "workspace", for: WorkWindowID.self)` and `WorkStore`'s open-window registry. |
| `WorkWindowState` | **survives** | Per-window persisted state (`id`, `visits` — which carry scope, `sidebarCollapsed`, `zoomed`, `sidebarFilter`, `expandedWork`, `portfolioRecords`, `primarySplitRatio`, `shellHeightRatio`). |
| `DesktopPreferences` | **survives** (reshaped) | App-level preferences file: `windows: [WorkWindowState]` (most-recently-key first) + shared `shellTabs: [WorkspaceAddress: [String]]`. |
| `WorkStore` | **survives** (slimmed to what its name and `docs/view-ontology.md` already say) | Single app-wide `@MainActor @Observable` owner of Work truth: `transport`, snapshot cache, preferences store, `workList`, `fleet`, `setAside`, `projection`, `localMachineId`, stream errors, `pendingAttendance`, `checkpointReplies`, `runReads`, `attentionNotifications`, `observe()`, and the open-window registry + `route(_:from:)`. `DesktopAppDelegate.workStore` and `RepositoriesStore(work:)` keep meaning what they mean today. |
| `WorkWindow` | **new** (the per-window half of today's `WorkStore`) | One per open Work window. Owns `let store: WorkStore`, `state: WorkWindowState`, `weak var nsWindow: NSWindow?`, `deck: WorkSessionDeckStore`, `switcher`, `shellDock`, `companions`, `composers`, triage selection/undo, `notices`, and Portfolio filter/search state. Views that navigate take `let window: WorkWindow` and read Work truth as `window.store.projection`; no forwarding wrappers. Replaces the planned `WorkLibrary` + per-window `WorkStore` pair: no new noun for the app-wide owner, and the name `WorkStore` does not flip meaning. |
| `PortfolioScope` / `portfolioScope` | **renamed** | `PortfolioRecords` (`repositories` / `allRecords`), property `portfolioRecords`, query field `records`; persisted key stays `"portfolioScope"`. It chooses whether set-aside records list at All repositories and is hidden in scoped windows; two things called scope in one window would need a sentence to tell apart. `observeWorkTreeScope` becomes `observeWorkTree`. |
| `hasLiveWorkTree` | **deleted** (never built) | Scope is resolved on read, so nothing waits for a live frame before mutating: a recorded scope that is missing or ended resolves to the nearest live scope enclosing the current Place (else All repositories) and the visit is left as written. |
| `PortfolioQuery.focusBranch` | **survives** | Portfolio drill-down (`2 waiting` on a row) keeps ancestors as context and counts as a filter; `root` re-roots the walk. Distinct behavior, both stay. |
| `ScopeHeader` | **survives** (new control) | Borderless `LoopflowDesign/Controls/` menu trigger at `Typography.textStrong`, `SidebarRow` height, optional neutral `surfaceElement` one-letter monogram tile, and trailing chevron. |
| `DesktopAppDelegate.workDeck` | **deleted** | Replaced by per-window `WorkWindow.deck` so each window owns its `GhosttySurfacePool` and terminal viewers. |
| `DesktopAppDelegate.openWorkWindow` & singleton `Window("Loopflow", id: "workspace")` | **deleted** | Replaced by `WindowGroup(id: "workspace", for: WorkWindowID.self)` and `WorkStore` window registry. |
| `DesktopPreferences.LegacyKeys` (`selection`, `collapsedWork`) & `legacyCollapsed` | **deleted** | Old pre-`visits`/`expandedWork` migration fields; replaced by flat-object window upgrade below. |
| `LoopflowState` (`selected_repo_path` YAML) & `LoopflowStateTests.swift` | **deleted** | Unused outside its own test; keep `LaunchArguments` in `LoopflowApp.swift` or `LaunchArguments.swift`. |

**Migration-only / backward-compat pieces (explicitly kept):**
- Flat-object decoder fallback in `DesktopPreferences.init(from:)` that upgrades today's single-window `desktop-preferences.json` into `windows: [WorkWindowState(scope: nil, ...)]` + `shellTabs`.
- Existing raw-value/key compatibility: `PortfolioScope.repositories = "projects"`, `PaneFocus.companion = "page"`, and `ViewAddress.Place` decoding of `"allWork"` / `"ready"`.

---

## Source of truth & affected surfaces

### Canonical records & APIs

- **Work & Fleet truth:** `WorkStore` holds the single `observe()` loop (`transport.observeWorkTree(includeEnded:)` + `transport.observeFleet()`), disk `DesktopSnapshotCache`, and publishes immutable `Sendable` `WorkTreeProjection` values to all windows.
  - `observeWorkTree()` observes `openWindows.contains { $0.state.sidebarFilter.run == .done }` so any window filtering `.done` enables `includeEnded: true`. Because that list now reaches every window, `WorkTreeProjection.entries` skips `ended != nil` Work on a Portfolio/sidebar walk unless `query.filter == .done` (today an unfiltered walk lists whatever the list carries, which only showed inside the one window that asked). The unqueried `catalog` for binding and routing pickers keeps every record.
  - A store operation reports failure to the `NoticeCenter` its caller passes (`setAttended`, `answerCheckpoint`, `readCheckpoint`, triage). A `CheckpointReply` keeps the center it was submitted with, so the held answer that `rebuildProjection` resends when a Machine returns reports in the window (or Repositories window) that asked, not in whichever window is key.
- **Scope eligibility (`work.isRepository || projection.isWave(work)`):**
  ```swift
  func isWave(_ work: Work) -> Bool {
      guard work.ended == nil, work.id != personalRoot, !work.isRepository else { return false }
      // Rust: a Task is `short_name IS NULL OR external_issue_id IS NOT NULL` (planning_order.rs).
      return work.tracker?.kind == "project" || (work.shortName != nil && work.tracker?.kind != "issue")
  }
  ```
  Named for the domain noun and pinned to the rule Rust storage already uses to tell Tasks from Waves (`rust/loopflow-storage/src/sqlite/planning_order.rs`, `usage_rollups.rs`; Wave locators in `sqlite.rs` read `short_name IS NOT NULL`). Includes Linear/tracker projects and local named Waves (`delivery`, `flow`, `platform/sync`); excludes `My Work` (`personalRoot`), ended Work, and issues that carry `short_name` (`record-run` / `fixture-N` in fixtures). `SettingsProjects.swift` keeps its own wider rule ("tracker project, or anything with children") for the Settings target picker — see Deferred findings.
- **Projection helpers (`WorkTreeProjection`):**
  - `isWave(_ work: Work) -> Bool`; a scope is a Repository or a Wave.
  - `scopeParent(of scope: WorkId) -> WorkId?` — nearest ancestor that is a Repository or Wave, else `nil` (All repositories).
  - `enclosingScope(of work: WorkId) -> WorkId?` — `work` if it is a live Repository or Wave, else its nearest such ancestor, else `nil`. `resolvedScope(_ recorded: WorkId?, at place: ViewAddress.Place) -> WorkId?` returns `recorded` while it is a live scope, else `enclosingScope` of the Place's Work (skipping the dead scope), else `nil`.
  - `scope(_ scope: WorkId?, contains place: ViewAddress.Place) -> Bool` — `true` when `scope == nil`; `.portfolio` is inside every scope; `.work(id)` is inside `s` iff `id == s` or `ancestors(of: id)` contains `s`; `.workspace`/`.session` is inside `s` iff its bound `workID(for: place)` is inside `s` (unbound Workspaces and Sessions belong only to `nil`).
  - `scopeChoices(attended: Set<WorkId>, including current: WorkId?) -> [(work: Work, depth: Int, label: String)]` — non-set-aside top-level scopes with their nested scopes indented beneath (always including `current` and its ancestor chain if `current` is set-aside so the active checkmark is never missing).
  - `activity(in scope: WorkId?) -> (waiting: Int, working: Int)` — the number of Work the `Waiting` / `Working` filter lists below `scope`: `waitingItems(for:)` non-empty, and strongest live execution `.working`. At `nil` these are today's `waitingWorkCount` / `workingWorkCount`. Not read from `Rollup`: `Rollup.waiting` counts every Work whose status is Waiting, including one with no person-addressed stop, which the filter does not list.
  - `branchPath(to id: WorkId, inside root: WorkId? = nil) -> [WorkId]` — stops before `root` so `hiddenSelection` in `portfolioRows` highlights the outermost collapsed visible ancestor inside `root`, never an ancestor above `root`.
  - `windowTitle(for scope: WorkId?) -> String` — `"Loopflow"` for `nil`, repo `displayName` for a Repository, `"<repo> › <wave>"` (or ancestor chain joined with `" › "`) for a Wave.
- **Window state & persistence (`DesktopPreferences`):**
  - `windows: [WorkWindowState]` ordered most-recently-key first; `shellTabs: [WorkspaceAddress: [String]]` shared on `WorkStore`.
  - Closing a window removes it from `windows` unless `quitting == true` or it is the **last** remaining Work window (keep that last `WorkWindowState` retained so Dock reopen / relaunch restores its scope and place). `WorkVisit.scope` decodes absent as `nil`, so today's visit logs load at All repositories.
  - `WindowGroup(id: "workspace", for: WorkWindowID.self) { $id in ... } defaultValue: { ... }` with `.restorationBehavior(.disabled)`. At launch, `defaultValue` supplies `preferences.windows.first?.id` (creating one All-repositories state if empty), and once the first window provides `@Environment(\.openWindow)`, `WorkStore` opens `preferences.windows.dropFirst()` in reverse order so the most-recently-key window stays in front.

### Affected surfaces & consumers

- **Work window & sidebar views:** `WorkWindowView` (sets `.navigationTitle(window.windowTitle)` and installs per-window `WorkKeyMonitor` + `deck`), `WorkSidebarView` (`ScopeHeader` with `.frameAnchor(.sidebarFirstControl)`, scope Work status + selected state, scoped chips, row context menu, hide set-aside footer when scoped), `WorkSidebarHeader` (quiet `‹ <parent>` back link when `window.scope != nil`), `WorkTopBarView` (drop crumbs at/above scope when sidebar visible; full crumbs when collapsed; header Waiting popover & Machine health stay app-wide), `WorkOutlinerView` + `WorkOutlinerTable` (scoped `PortfolioQuery.root`, hide `Repositories | All records` switch & unbound rows & set-aside prompt when scoped, add `Scope Window to “<name>”` & `Open in New Window` context menu items), `WorkPalette` (searches app-wide, commits through `window.navigate` → `store.route`; note: choosing `N matches in set-aside records` from a scoped window must route to an All-repositories window—focusing an open All window or widening the origin window to `nil`—because `Portfolio → All records` is hidden in scoped windows), `WorkShellDock` (reads/writes `store.shellTabs`), `WorkSessionDeckView` (uses `window.deck`).
- **`WorkStore` consumers outside a Work window:**
  - `RepositoriesStore`, `RepositoriesWindowView`, `RepositoryWaiting`, `RepositorySetup`, `RepositoryCheckout` read `WorkStore` directly (instead of a single `WorkWindow`). `RepositoriesStore` owns its own `NoticeCenter` for resume/checkpoint error notices. `WorkCheckpointDock` and `WorkRunRead` take `WorkStore` (+ `NoticeCenter`) so both `WorkWindowView` and `RepositoryWaiting` share them cleanly. Clicking "Open Work window" / waiting item / set-aside in Repositories routes through `store.route(...)` (or opens/focuses an All window for `"N set aside"`) and brings the target window forward.
- **App entry points (`LoopflowApp`, `DesktopAppDelegate`):**
  - `File ▸ New Window` (`CommandGroup(replacing: .newItem)`) triggers `WorkAction.newWindow` on focused window (or opens at most-recently-key window's scope).
  - `--repo <path>` launch argument routes to `.work(repository)` like a deep link (`store.route(_:from: nil)`), as it navigates today. It does not re-scope a restored window: a Dev launch from a checkout must not narrow someone's All-repositories window on every start.
  - Deep links (`loopflow://`) and macOS notification clicks resolve and route via `store.route(address, from: nil)` + activate the returned window.
  - Dock reopen (`applicationShouldHandleReopen`): if any Work window is visible and non-miniaturized, preserve window order; if miniaturized, deminiaturize the most recently key Work window; if all Work windows are closed, reopen the retained last `WorkWindowID`.
  - Quit (`applicationShouldTerminate`): mark `quitting = true` before AppKit closes windows, cancel `workObservation`, and detach/wait for running relays across **all** open windows' `deck.surfaces`.
  - `AttentionNotificationService` focus check in `WorkStore.rebuildProjection`: when `NSApp.isActive`, reads the `WorkWindow` whose `nsWindow?.isKeyWindow == true`.
- **Docs (written in advance):** `docs/surfaces.md` (Desktop scopes, independent windows, cross-scope routing, scoped sidebar/Portfolio/filters, `⌘N` shortcut, and Repositories/notifications updates), `docs/view-ontology.md` (replaced "Single-window honesty" and singleton Place wording with per-window scope, `WorkWindow`/`WorkStore` ownership, routing rules, and updated accountability ledger), and `DESIGN.md` (documented `ScopeHeader`, updated `WindowScaffold` and `WindowHeader` descriptions).
- **Mobile (`LoopflowiOS` / `LoopflowMobile`):** No scope; unchanged.

### Absent & error states

- **Stream failures (`workListError`, `fleetError`):** Reported in `WindowHeader.alert` of every open Work window. Scopes hold while disconnected or on cached data.
- **Missing / ended scope root:** Nothing is rewritten. `window.scope` is `projection.resolvedScope(visits.current.scope, at: canvas)`: a recorded scope that is absent or ended reads as the nearest live scope enclosing the current Place, else All repositories. A cold or cached read that lacks the scope shows the wider tree until the live frame arrives, then the recorded scope again — so no `hasLiveWorkTree` gate and no fallback mutation exist.
- **Empty scope (no children yet):** Sidebar shows `"No Work in <scope>."` (or filter-specific empty message); Portfolio shows `StateView("No Work in this view", compact: true)`. The scope Work itself remains reachable via `ScopeHeader` (`Open “<scope>”`) and `⌘K`.
- **Corrupt `desktop-preferences.json`:** Existing behavior — remove corrupt file and start with one All-repositories `WorkWindowState`.

---

## Visual Intent

- **Chrome budget.** One new sidebar row (`ScopeHeader`), which takes over `.frameAnchor(.sidebarFirstControl)` and stays flush with `topRowStage.minY` (zero shift in top-row alignment). The back link sits inside the existing `32 pt` `WorkSidebarHeader` strip right of the sidebar toggle (~131 pt available at Compact 244 pt after 69 pt traffic-light clearance + 24 pt toggle), adding zero vertical height. Folded/removed chrome: `WindowHeader` crumbs at and above the scope when the sidebar is visible; Portfolio's `Repositories | All records` switch, unbound rows, and set-aside footer in scoped windows. No bar repeats the scope name.
- **Hierarchy.** In a one-second squint the canvas active title (`Typography.headerTitle`) and terminal/Brief panes still dominate. Inside the sidebar, `ScopeHeader` (`Typography.textStrong`, `text` ink) leads, the back link recedes above in `Typography.meta` + `textSecondary`, and Search / Portfolio / FilterChips recede beneath. Monotonic `Heading > Content > Control/Metadata` holds at Compact and Comfortable.
- **Surfaces and themes.** New `ScopeHeader(title:monogram:menu:)` lives in `swift/LoopflowDesign/Controls/` (keeping `DesignRatchetTests` and `DesignDisciplineTests` clean). Monogram is a neutral `surfaceElement` square (`CornerRadius.control`, `18×18 pt` or `Typography.meta` strong letter in `palette.text`) — zero hue, zero `Capsule()`, zero leading stripe — passing `ChromaBudgetTests` across all 24 themes. Back link uses `LoopflowButtonStyle(.quiet)`. Sidebar stays on `palette.desk`; panes stay on `palette.stage` / `palette.stageUnfocused`.
- **Visual verification.** Add `OffscreenSnapshotHarnessTests` fixtures covering All / Repository / Wave scope and collapsed-sidebar-in-scoped-window at Compact and Comfortable, plus a `ScopeHeader` entry in `DesignCatalogView`. Render and inspect PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` via `uv run python scripts/loopflow-dev.py screenshots` and `--catalog` before publishing.

---

## Boundaries & security

- **Performance & scale:** Raise `WorkTreeProjection.Memo.portfolios` LRU cap from `2` to `8` so 3–4 simultaneous windows at different scopes don't thrash tree walks. All windows share one immutable `WorkTreeProjection` value (`O(1)` broadcast on updates).
- **Multi-window terminal concurrency:** Each `WorkWindow` owns an isolated `WorkSessionDeckStore` (`GhosttySurfacePool`). Two windows attached to the same Session or Shell open independent server viewers; PTY resize ownership is already arbitrated server-side in `rust/loopflow-execution/src/transport.rs`.
- **Quit & preference durability:** Preference saves are serialized per `WorkStore` (`DesktopPreferencesStore` actor, atomic write). App quit freezes `preferences.windows` before AppKit closes windows and drains relays across all open windows' surface pools within the 2 s termination budget.
- **Security and privacy:** Local UI/state refactor only. No auth, credentials, outbound data, remote server protocol, or untrusted input paths change; `lf security-review` is not required.

---

## What goes

Delete in the same branch (never maintain alongside the new path):
- `DesktopAppDelegate.workDeck`, `DesktopAppDelegate.openWorkWindow`, and singleton `Window("Loopflow", id: "workspace")` in `swift/LoopflowMac/LoopflowApp.swift`.
- `DesktopPreferences.LegacyKeys` (`selection`, `collapsedWork`), `legacyCollapsed`, and the `collapsedWork` assertion in `WorkPortfolioTests.legacyPreferencesPreserveScopeAndSeedExpansionOnce` (replace with flat-file `DesktopPreferences` upgrade test).
- `LoopflowState`, `loadLoopflowState`, `saveLoopflowState` in `swift/LoopflowMac/LoopflowState.swift` and `swift/LoopflowTests/LoopflowStateTests.swift` (keep `LaunchArguments`).
- "Single-window honesty" paragraph and singleton Place wording in `docs/view-ontology.md`.

**Exclusions (not in this Task):**
- `⌘↩` on a `⌘K` palette result to open in a new window.
- `lf open --new-window` CLI flag or `loopflow://` window query parameter.
- Any changes to `LoopflowiOS` / `LoopflowMobile`.

---

## Passes

Built in 4 end-to-end passes on one branch (if the store split pushes the diff past ~1,500 lines after Pass 2, publish Pass 1 alone and stack Passes 2–4 as a follow-up Task):

### Pass 1 — Scope in one window (keystone; proves layout, projection, and chroma)
- Add `ScopeHeader` to `swift/LoopflowDesign/Controls/` + `DesignCatalogView` entry; keep `DesignDisciplineTests` and `DesignRatchetTests` green.
- Add `PortfolioQuery.root`, `WorkTreeProjection` scope helpers (`isWave`, `scopeParent`, `enclosingScope`, `resolvedScope`, `scope(_:contains:)`, `scopeChoices`, `activity(in:)`, `branchPath(to:inside:)`, `windowTitle(for:)`), and bump memo LRU to `8`. Rename `PortfolioScope` → `PortfolioRecords` (persisted key unchanged) and `observeWorkTreeScope` → `observeWorkTree`.
- Add `scope: WorkId?` to `WorkVisit` (a changed scope is a new visit in `WorkVisitLog.record`), `setScope(_:)` and common-ancestor widen-on-navigate on today's single `WorkStore`, and `scope` read through `resolvedScope`. Back/Forward restore scope with no extra code beyond `restore(_:)`.
- Wire `ScopeHeader` (with `.frameAnchor(.sidebarFirstControl)`, the scope Work's `StatusDot` and selected state, `Open “<scope>”` first in its menu), `WorkSidebarHeader` quiet back link, scoped `WorkSidebarView` chips/rows/footer, `WorkTopBarView` crumb trimming, and scoped `WorkOutlinerView`.
- Add `WorkScopeTests`, extend `WindowFrameInvariantTests` + `ChromaBudgetTests` + `OffscreenSnapshotHarnessTests` for All / Repository / Wave scopes.
- **Verify:** `scripts/test_desktop.sh --filter 'WorkScopeTests|WindowFrameInvariantTests|ChromaBudgetTests|DesignDisciplineTests|DesignRatchetTests' < /dev/null`

### Pass 2 — Split `WorkWindow` out of `WorkStore` (pure structural refactor)
- Keep in `WorkStore` what is app-wide (transport, cache, projection, observation, `includeEnded` aggregation, attendance, checkpoint replies, run reads, preferences file, `shellTabs`, notifications); its failures go to the caller's `NoticeCenter`, and `CheckpointReply` keeps the one it was submitted with.
- Move per-window state to a new `WorkWindow` (holding `let store: WorkStore`, its `WorkWindowState`, `nsWindow`, and its own `deck: WorkSessionDeckStore`); views that navigate take `let window: WorkWindow` and read `window.store.projection` with no forwarding wrappers. Tests of attendance, projection and transport keep constructing `WorkStore`.
- `RepositoriesStore`, `RepositoriesWindowView`, `RepositoryWaiting`, `RepositorySetup`, `RepositoryCheckout`, `WorkCheckpointDock`, and `WorkRunRead` keep taking `WorkStore` (with `RepositoriesStore` owning its `NoticeCenter`).
- Delete dead `LoopflowState` YAML reader/writer and `LoopflowStateTests.swift`.
- **Verify:** Full headless Swift suite (`scripts/test_desktop.sh < /dev/null`) passes with zero behavior regressions.

### Pass 3 — Independent Work windows (`WindowGroup`, routing, restore, lifecycle)
- Reshape `DesktopPreferences` to `{ windows: [WorkWindowState], shellTabs }` with flat-file upgrade decoder; remove `LegacyKeys` / `legacyCollapsed`.
- Implement `WorkWindowID`, `WorkStore` open-window registry (`window(for:)`, `openWindow(scope:selecting:)`, `windowDidBecomeKey(_:)`, `windowClosed(_:)`, `route(_:from:)`), and `WindowGroup(id: "workspace", for: WorkWindowID.self)` with `.restorationBehavior(.disabled)` and app-owned launch restore.
- Wire `.navigationTitle(window.windowTitle)`, per-window `WorkKeyMonitor` + `NSWindow.didBecomeKeyNotification` tracking, multi-window Dock reopen, quit relay draining across all open windows, key-window notification focus check, `--repo`, deep link & notification routing through `store.route(_:from: nil)`, and Repositories window routing. Make Portfolio/sidebar walks skip ended Work unless filtering Done.
- Add multi-window tests in `WorkScopeTests`, `DesktopAppDelegateReopenTests`, and `WorkWindowBehaviorTests` (two windows sharing one `WorkStore`; one filtering Done leaves the other free of ended rows; a held checkpoint answer reports in the window that submitted it).
- **Verify:** `scripts/test_desktop.sh --filter 'WorkScopeTests|DesktopAppDelegateReopenTests|WorkWindowBehaviorTests|WorkStoreTests|WorkPortfolioTests' < /dev/null`

### Pass 4 — Spawning actions, docs, and visual verification
- Add `WorkAction.newWindow` (`⌘N`) + `File ▸ New Window` (`CommandGroup(replacing: .newItem)`).
- Add `Scope Window to “<name>”` and `Open in New Window` to sidebar row and Portfolio outliner context menus, and `Open in New Window` / `Open “<scope>”` to `ScopeHeader`'s menu.
- Verify docs (`docs/surfaces.md`, `docs/view-ontology.md`, `DESIGN.md`) match shipped details (e.g., monogram tile decision, final `WorkWindow`/`LaunchArguments` file paths in the `docs/view-ontology.md` ledger).
- Render and inspect screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (`uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`), verifying `ScopeHeader`, monogram neutrality, back link truncation at Compact 244 pt, and crumb folding.
- **Verify:** `scripts/test_desktop.sh < /dev/null` and `uv run python scripts/check_swift_multiplatform_boundaries.py`.


---

## Deferred findings

For `ship-review`. None blocks the outcome.

- **“Is this Work a Wave” is decided in three places.** Rust storage (`short_name` set and no external issue), `SettingsProjects.swift` (tracker project, or anything with children), and now `WorkTreeProjection.isWave`. The repository rule is that shared predicates live once in Rust and travel on the wire; `Work` carries no kind. Separate outcome: add the kind to the `Work` contract (Rust + Swift mirrors + `tests/fixtures/dto/`, roughly half a day) and point both Desktop pickers at it. Until then the Settings target picker and the scope picker can disagree about a parent Task with children.
- **Step 2 of routing moves focus to another window from inside a window.** `⌘K` in the `loopflow` window picking a `manabot` Task brings the `manabot` (or All) window forward, possibly on another Space. That is what a one-window-per-Repo arrangement wants and what a single scoped window never meets. Alternative: in-window navigation always widens its own window (undoable with Back); only origin-less entries (deep link, notification, Repositories) pick a window. Judge in the Dev build with two windows on two Spaces.
- **Step 3 widens instead of opening a window.** For one-window-per-Repo, a new Repository window would keep the arrangement; widening is kept because it never multiplies windows and Back undoes it.
- **`ScopeHeader` as a split control.** Title click opens the scope Work, chevron opens the picker. Passed over because the brief makes the header itself the picker; revisit if `Open “<scope>”` in the menu reads as buried in screenshots.
- **Note — drafts on window close.** Composer drafts are per `WorkWindow`; closing a non-last window discards an unsent Work-level draft the way quitting does today (Session drafts already sync to the server). A shared `WorkComposer` cannot serve two windows while it tracks one `chatHost`.
- **Note — `SettingsTargetPicker` / `ConfigurationScope`** already use “scope” for where a setting applies. Left alone; it never shares a window with the left-pane scope.
