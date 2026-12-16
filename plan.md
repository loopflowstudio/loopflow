# Portfolio: browse projects and nested Work in Loopflow Desktop

One PR on `desktop` flow (auto off, stop at `after-ship-review`). Wave: `flow`.

## Outcome & demo

**Outcome.** Portfolio is the native entry Place of Loopflow Desktop (`ViewAddress.Place.portfolio`, shortcut `m`), and the sidebar is the same recursive tree in a narrow rendition. Both list every real project at depth 0 (unwrapping `My Work`) and expand `project → area → Work → nested Work` recursively whether or not anything inside is attended. Selecting any row opens that Work and its existing conversation without writing attendance, starting a Session, or starting a Run. Historical, duplicate, manual-excluded, missing, and temporary repository registrations are set aside by positive per-Machine evidence with a one-click `Projects | All records` toggle and reason sentences from Rust. Pushpin affordances and vocabulary are removed; Attend/Unattend uses `bell` / `bell.fill` with explicit checkpoint-routing copy and no longer navigates away on Unattend. Brief children render as a readable single-line list defaulting to `All children`.

**Demo (interactive & headless acceptance).**
- Interactive (disposable home only): launch Loopflow Dev on a seeded disposable home. The window opens on Portfolio showing real projects with right-aligned `Open`, `Waiting`, `Working`, `Stopped` counts and zero test/missing repos. Press `m` from anywhere to return. Expand `loopflow` to a fourth-level unattended Work, press Return, and its existing conversation opens with the sidebar tree still expanded and selected. Press `⌘[` (Back) and Portfolio restores scroll offset and keyboard cursor. Switch `Projects | All records` to read why each set-aside repository was excluded.
- Headless acceptance check:
  1. `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null`
  2. `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model --lib contract::tests:: < /dev/null`
  3. `swift test --package-path swift --filter 'WorkPortfolioTests|ContractFixtureTests|DTOFixtureTests|ServerProtocolTests|WindowFrameInvariantTests|ChromaBudgetTests|DesignDisciplineTests'`
  4. `LOOPFLOW_OUTLINER_BENCH=1 swift test --package-path swift --filter syntheticPairedBenchmark`
  5. `uv run python scripts/loopflow-dev.py screenshots` — inspect every Portfolio, All records, narrow/wide, and Brief children PNG across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Source of truth & affected surfaces

### Shared tree API for the canvas

Use `store.projection.portfolioRows(store.portfolioQuery)` with `WorkTreeProjection.PortfolioRow`. Bind `preferences.portfolioScope`, `portfolioFilter`, `portfolioSearch` and reset `portfolioFocus` on filter/search changes. Counts call `store.drillDown(id, status)`. A filtered row temporarily shows its matching descendants, so hide disclosure while `row.filtered`. Use `store.toggleBranch` otherwise. Back restores scroll via the existing visit log. Cursor still needs implementing. Sidebar consumes the same projection and has a separate query. `setAsideMatchCount(query)` counts matching Work only, excluding ancestor context. `unreportedMachines` carries labels. For cached-only leaves use `projection.states[id]`, for branches use `row.rollup?.staleMachines` keyed by Machine ID. `row.standing` carries attributed registration reports, including verbatim Rust sentences. Keep `entries` for the full catalog and bind sheet.

### 3. Desktop UI surfaces

- **Sidebar (`WorkSidebarView`):**
  - Order: `InputField.trigger("Search", ...)` (`.frameAnchor(.sidebarFirstControl)` — preserves top-edge alignment), `SidebarRow("Portfolio", selected: store.canvas == .portfolio, shortcut: m)`, filter chips `Waiting n`, `Working n`, `Attended` (wrapping cleanly if counts widen past 228pt), optional Machine `DropdownMenu`, `LazyVStack` of `TreeRow` driven by `portfolioRows`.
  - Single-line `displayName` + optional disambiguator. Collapsed branch shows strongest-status `StatusDot` and `containsSelection`. Attended rows show quiet trailing `bell.fill` in `palette.textTertiary`; hover or keyboard cursor reveals `RexIconButton("bell.slash", ...)` or `RexIconButton("bell", ...)`.
  - Footer: Settings `RexIconButton` on left; quiet `"N set aside"` button on right (switches scope to `.allRecords` and opens `.portfolio`) or `"Nothing set aside"` notice when a Machine has not reported.
- **Portfolio canvas (`WorkOutlinerView` + `WorkOutlinerTable`):**
  - One control row: `SegmentedSwitch` (`Projects | All records`), `FilterChip`s (`All`, `Waiting`, `Working`, `Stopped`, `Idle`), `InputField` search.
  - Single-line fixed-height `NSTableView` rows (`density.rowHeight`), leading disclosure chevron, `StatusDot`, single-line `displayName` (+ quiet disambiguator), trailing `bell.fill` when attended.
  - Wide (`>= 700 pt`): `Work`, `Open`, `Waiting`, `Working`, `Stopped` (right-aligned `.monospacedDigit()`, zero blank; clicking Waiting/Working/Stopped drills down transiently into that branch), `State` (leaf state word: `Waiting`, `Working`, `Stopped`, `Failed`, blank for Idle; stale Machine `as of` notice; or set-aside standing `sentence` in `All records`).
  - Narrow (`< 700 pt`): `Work`, `Open`, `State` (folds counts into `2 waiting · 1 stopped`).
  - Keyboard navigation (`↑`/`↓` cursor, `→` expand/step in, `←` collapse/step out, `Return` open Work) with cursor + scroll offset restored on Back. Right-click context menu offers `Attend` / `Unattend`. Unbound Workspaces/Sessions stay reachable at the bottom when `filter == .all`.
- **Attendance & Brief children (`WorkDetailView`, `WorkTopBarView`):**
  - Brief header: `RexIconButton("bell", "Attend")` when unattended; quiet `bell.fill` + `"Attended"` button when attended (still within 3-control header budget).
  - Help text (traced to `runs.rs:655-689` & `work_local.rs:12-13`):
    - The rule in `checkpoint_session_sql` (`runs.rs:654-676`): an attended Work's own checkpoints go to the person. An unattended Work's go to the nearest attended ancestor's primary conversation when that Session is interactive and open on this Machine, otherwise to the person. Attending never sends descendants' checkpoints to the person; it makes this Work's conversation their answerer.
    - Attend: `"Attend · its checkpoints come to you on This Mac; its conversation answers for unattended Work beneath it"` (or local Machine name).
    - Unattend with attended ancestor: `"Unattend · <ancestor.displayName>'s conversation answers its checkpoints while open here, otherwise you"`.
    - Unattend with no attended ancestor: `"Unattend · checkpoints still come to you; stops auto-waking this conversation"`.
    - `WorkPortfolioTests` pins each sentence against a fixture: attended parent with a live primary Session and an unattended child at a checkpoint shows the child's stop addressed to the parent's Session, never counted as the person's.
  - Brief children (`WorkChildrenView`): defaults to `All children` (`@State private var showingAll = true`), keeps `Reporting here | All children` switch for attended Work, renders one line per child (`StatusDot`, single-line `displayName`, compact state word, tabular open count).
  - Top bar (`WorkTopBarView`): root crumb and home title become `"Portfolio"`, ancestor crumbs use `displayName`, active Work title keeps full `work.title`.
- **One word, one membership.** `portfolio` already names this Machine's repository membership in `~/.lf/config.yaml` (`portfolio.rs`, `lf config set portfolio`, `desktop.portfolio.set`). The Place keeps the name and that setting stays its only declared input: `manual` restricts the Place to the listed repositories (`not_selected`), `folder` discovers repositories for Wave registration and sets nothing aside. Rewrite the `PortfolioCommand` doc comment ("which repositories the app shows") and the `docs/config.md` `Desktop portfolio` row to say exactly that.
- **Docs updated (written in place):** `docs/surfaces.md` (Portfolio, sidebar tree, Attend/Unattend, Brief children, `M` / `⌘1–9` / `⌘W`), `docs/view-ontology.md` (Places, "Sidebar inclusion" → "Checkpoint routing / Attendance", `MachineState.repositories` guardrail, ledger), `docs/config.md` (`Desktop portfolio` row), `docs/server.md` (`MachineState.repositories` in JSON example and `machine.state` reference), `DESIGN.md` (retire `All Work` references), `docs/dev/reference.md` (Portfolio row).
- **Open design question from writing docs:** Now that **Unattend** stays in place instead of leaving the Work, should **⌘W** stay bound to `Unattend Work` on attended Work (requiring a second **⌘W** to close the window), or should **⌘W** always close the window and Unattend use another shortcut or UI control? Docs currently describe keeping **⌘W** bound to in-place Unattend on attended Work.

## Boundaries & security

- **Performance / scale:**
  - `WorkTreeProjection.init` post-order rollup + standing fold stays $O(N)$ (`< 1 ms` at 3,000 Work).
  - Unfiltered `portfolioRows` is $O(\text{visible rows})$. Fixed single-line row height eliminates variable height measurement and Run RPC fan-out from the outliner.
  - Benchmark target (`LOOPFLOW_OUTLINER_BENCH=1` at 1,000 / 2,000 / 3,000 Work): first draw, expand/collapse of a 300-child branch, and search keystroke no slower than `#2204`; sidebar tested at 1,000 visible rows.
- **Recovery / freshness:**
  - Browsing, expanding, filtering, and opening Work never emit `work.attend`, start a Session, or start a Run.
  - Cached/unreachable Machine readings are persisted by existing `DesktopSnapshotCache` (8 MiB cap; ~80 registrations add ~10 KB). A Machine that has never reported (or runs an older `lf` whose reading fails to decode) blocks all setting aside rather than hiding remote projects.
  - Unreadable checkout paths stay `Current`.
- **Security & privacy:**
  - `RepositoryRegistration.path` stays on the same authenticated Machine-to-Desktop `machines.state` channel that already carries `Workspace.path`; no new network endpoint, secret, credential forwarding, outbound telemetry, or install path changes. `lf security-review` is not required.
  - Tests and screenshots run strictly on disposable temporary homes; never touch `/Applications/Loopflow.app` or live `~/.lf`.

## What goes

Delete in this PR (do not patch or keep dual paths):
- `pinImage`, `unpinImage` in `NativeTextPalette.swift`; `WorkRowPresentation.Attendance.symbol`; `OutlinerAttendanceButton`; the outliner's `.attendance` column; `"pin"` / `"pin.slash"` buttons in `WorkDetailView.swift` and tests.
- `WorkTreeProjection.sidebarTree`, `computeSidebarTree`, `SidebarEntry`, `SidebarBranch`, `SidebarKey`, and the `hidePersonalRoot` branch in `WorkSidebarView.swift`.
- `DesktopPreferences.collapsedWork` as persisted state (one-way legacy decode only for first-run seed migration).
- `"Nothing attended."` / `"Browse All Work"` sidebar empty state and the navigate-after-unattend branch in `WorkStore.changeAttendance`.
- Outliner Flow and Checkpoints columns, `WorkTable` (SwiftUI table wrapper), `WorkFlowRunLabel`, `resolvedRunNames`/`runTasks` in `WorkOutlinerTable`, and the outliner's variable-row-height cache (`heightCache`, `displayedHeights`, `heightEpoch`, `measureRowHeight`, `syncVisibleRowHeightsIfNeeded`) plus their obsolete tests.
- `"All Work"` UI titles in `WorkAction`, `WorkTopBarView`, `WorkTreeProjection`, `WorkPalette`, `docs/view-ontology.md`, `docs/surfaces.md`, and `DESIGN.md`.

**Exclusions (separate follow-up Tasks, not in this PR):**
- `lf work ls --all` adopting the set-aside default.
- Retiring `task.pinned` from CLI JSON or renaming `work_pins`.
- Loopflow Mobile adopting `displayName` and the standing fold.

## Passes

Land as one coherent PR, built and verified in 5 end-to-end passes (riskiest first):

1. **Built in `952b6134d1`** — Rust and Swift require `MachineState.repositories` with `repositoryId`, `path`, `standing` and `sentence` in Swift. All 23 focused Rust and 86 Swift tests passed. Disposable CLI confirmed the same ID through temporary → not selected → missing. Use `swift/Loopflow/Models/Contract/MachineState.swift` and `tests/fixtures/dto/contract_machine_state.json` for the fold. Only a distinct selected ID makes a locator earlier.

2. **Built in `1e049622d8`, `b2316af038`, `c99ad66079`** — Portfolio navigation, shared projection, sidebar tree, expansion migration, cached Machine absence and in-place attendance. Focused Swift checks passed including 3,000 Work, 34 set-aside records and zero transport calls on deep open. Debug cold projection 5.72 ms vs 4.10 ms baseline, refresh 1.65 ms, ID/title 7.85/3.32 ms. The <1 ms target was already missed before this pass. Recheck with the new table.

3. **Portfolio canvas (`WorkOutlinerView` + `WorkOutlinerTable`).**
   - Rewrite `WorkOutlinerTable` to fixed single-line rows with disclosure chevron, `StatusDot`, `displayName` + disambiguator, trailing `bell.fill`, wide/narrow (`< 700 pt`) column layouts, clickable count drill-down, keyboard navigation (`↑`/`↓`/`←`/`→`/`Return`) + cursor/scroll restore on Back, right-click Attend/Unattend menu, and `All records` standing sentences.
   - Delete `WorkTable`, Flow/Checkpoints/Attendance columns, `WorkFlowRunLabel`, Run-read plumbing in the table, and the variable-height cache.
   - Update `WorkOutlinerView` control row (`SegmentedSwitch`, status chips, search, set-aside match recovery button, unreported-Machine notice) and `WorkOutlinerRegressionTests` + `syntheticPairedBenchmark`.

4. **Sidebar, attendance controls, pushpin removal & Brief children.**
   - In `WorkSidebarView` add `Portfolio` `SidebarRow`, `Attended` chip, quiet `bell.fill` / hover `bell`/`bell.slash`, `N set aside` footer and full-title + tracker help.
   - Update `WorkDetailView` Brief header (`bell` / `bell.fill` + `Attended`), `WorkStore` help copy, `WorkChildrenView` single-line list defaulting to `All children`, and delete `pinImage`/`unpinImage`.
   - Update affected tests (`WorkDesktopTests`, `WorkDesktopNavigationTests`, `WorkStoreTests`, `WindowFrameInvariantTests`, `ChromaBudgetTests`, `DesignDisciplineTests`, `WorkSearchProjectionTests`).

5. **Visual verification & guides.**
   - Update `OffscreenSnapshotHarnessTests` (`desktop-portfolio` at `1440×900` and `900×720`, `All records`, sidebar expanded, Brief children) and run `uv run python scripts/loopflow-dev.py screenshots` in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`. Inspect every rendered PNG directly.
   - Run `LOOPFLOW_OUTLINER_BENCH=1 swift test --package-path swift --filter syntheticPairedBenchmark` (outliner + 1,000-row sidebar check).
   - Verify docs written upfront (`docs/surfaces.md`, `docs/view-ontology.md`, `docs/config.md`, `docs/server.md`, `DESIGN.md`, `docs/dev/reference.md`) match the finished implementation.

## Visual Intent

- **Chrome budget.** Keep the single measured `WindowHeader` (`metrics.topInset`, zero gap to top-row panes) and zero new headers or strips. The Portfolio pane keeps one control row (`Projects | All records` switch, status chips, search). Removed: the attendance column, the Flow and Checkpoints columns, and multi-line row wrapping. The Brief `PaneHeader` stays within 3 trailing controls (`Attend`/`Attended`, Memory, Zoom).
- **Hierarchy.** In a one-second squint, single-line project names dominate at depth 0, followed by right-aligned tabular count columns; Idle rows are bare. Everything below projects is collapsed until expanded or seeded from attended Work. `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` remain invariant because Search stays first in the sidebar.
- **Surfaces and themes.** Compose strictly from `LoopflowDesign`: `Pane`, `TreeRow`, `SidebarRow`, `FilterChip`, `SegmentedSwitch`, `InputField`, `StateView`, `StatusDot`, `RexIconButton`, `Keycap`, and `OutlinerTablePalette`. One stage level; zero leading-edge stripes, `Capsule()` chrome, or nested cards. Amber (`warning`) only on Waiting; Working stays a hollow neutral dot; attended `bell.fill` uses `textTertiary` (zero chroma); no green.
- **Visual verification.** Render real offscreen screenshots via `uv run python scripts/loopflow-dev.py screenshots` for Portfolio (`1440×900` and `900×720`), `All records`, sidebar expanded, and Brief children across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, inspecting every PNG directly before publishing.
