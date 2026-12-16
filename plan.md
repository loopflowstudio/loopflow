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

### 1. Canonical Rust wire contract (`MachineState.repositories`)

Each Machine already reads its own store inside a single `ReadSnapshot` in `ops::machine_state::machine_state` (watched by `Watch::Machine`, which triggers on non-history `store_revisions` — already covering `repository_plans` via `store_revision_repository_plans_*` — plus `observe` file/metadata dependencies).

Add to `rust/loopflow-model/src/contract/machine_state.rs` (zero defaults, `#[serde(deny_unknown_fields)]`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RegistrationStanding {
    Current,
    EarlierId,
    NotSelected,
    CheckoutMissing,
    Temporary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepositoryRegistration {
    pub repository_id: WorkId,
    pub path: String,    // checkout path from repository_plans.repo (used for disambiguation & tooltips)
    pub standing: RegistrationStanding,
    pub sentence: String,
}
// MachineState gains: pub repositories: Vec<RepositoryRegistration>
```

Standing evaluation in `ops::machine_state::repository_registrations(store)` (first match wins, reading `repository_plans` joined with `selected = 1` on `repo` in `loopflow-storage/src/sqlite/machine_state.rs`):
1. `EarlierId`: `p.selected == 0` and a distinct `selected = 1` row exists for the same `p.repo`. The selected ID travels only in the sentence (no `selects` field: nothing reads it). Sentence: `"Earlier ID at {path}; checkout selects {selected_id}."`
2. `NotSelected`: `config.yaml` (read through `config::files::read` → `observe::read_to_string`, exposing `portfolio::selection` as `pub(crate)`) is in `PortfolioMode::Manual` and neither `Path::new(&p.repo)` nor its canonical path matches any path (raw or canonical) in `selection.paths`. Unparseable/absent portfolio config degrades to no manual exclusion. Sentence: `"Not in this Machine's portfolio ({path})."`
3. `CheckoutMissing`: `observe::try_exists(Path::new(&p.repo))` returns `Ok(false)`. Sentence: `"Checkout missing at {path}."`
   - **Absent/error invariant:** if `observe::try_exists` returns `Err(_)` (unreadable volume/permissions), immediately return `Current` (`"Checkout unreadable at {path}."`). Never hide an unreadable path.
4. `Temporary`: raw or canonical path lies under a Machine temp root (`std::env::temp_dir()`, its canonical path, plus `/tmp`, `/private/tmp`, `/var/tmp`, `/private/var/tmp` on Unix so macOS `/var/folders` vs `/private/var/folders` symlinks match). Sentence: `"Temporary checkout at {path}."`
5. `Current`: else. Sentence: `"Checkout at {path}."`

`MachineState::filter` leaves `repositories` intact.

**Wire consumers & fixtures updated together:**
- Rust: `loopflow-model/src/contract/machine_state.rs`, `loopflow-storage/src/sqlite/machine_state.rs`, `loopflow-execution/src/ops/machine_state.rs`, `loopflow-execution/src/portfolio.rs`, `loopflow/src/server/machines.rs` (inline test JSON), `loopflow/src/server/subscriptions.rs` (check inline JSON).
- Fixtures: `tests/fixtures/dto/contract_machine_state.json`, `tests/fixtures/dto/contract_machine_reading.json`, `rust/loopflow-execution/tests/fixtures/dto/server/machine_stated.json`, `rust/loopflow-execution/tests/fixtures/dto/server/machines_stated.json`, `tests/fixtures/dto/server_schema.json` (regenerated via `cargo run -p loopflow --bin lf -- server describe --json`).
- Swift: `swift/Loopflow/Models/Contract/MachineState.swift` (strict `contractFields`), `swift/Loopflow/Models/Contract/WorkContract.swift` (`Work.displayName`), `swift/LoopflowTests/WorkFixtureTransport.swift`, `swift/LoopflowiOSTests/TaskFeedTests.swift`, `ContractFixtureTests.swift`, `DTOFixtureTests.swift`, `ServerProtocolTests.swift`.

### 2. Cross-Machine fold & shared tree projection (`WorkTreeProjection`)

One `WorkTreeProjection` serves both Portfolio canvas and sidebar (while `entries(_:search:)` stays for `WorkPalette` full-catalog search and `WorkBindSheet`):

- **Personal root unwrapping:** `topLevelIds` unwraps a single top-level personal root (`rootIds.count == 1`, `!root.isRepository`, `root.parentId == nil`) when it has children, placing repository roots (and any personal non-repository top-level Work) at depth 0.
- **Set-aside rule (`standing(of: WorkId) -> RecordStanding`, memoized at init):**
  A repository root is `.setAside([Report<RepositoryRegistration>])` iff ALL three hold:
  1. Every Machine in `machines` holds a reading (`machine.state != nil`). If any Machine has `state == nil` (never reported, or older `lf` whose reading failed to decode), `unreportedMachines` is non-empty and NOTHING is set aside; Portfolio footer says `"<Name> has not reported, so nothing is set aside"` (or `"N Machines have not reported, so nothing is set aside"`). If `machines.isEmpty`, nothing is set aside.
  2. At least one held reading registers this repository ID, and every registration of it across all held readings has `standing != .current`.
  3. No held reading (live OR cached) shows execution anywhere in the repository's subtree (no `attended`, no `sessions`, no `workspaces`, no `primaryRun`, no non-idle status). Open planned Work alone does not keep a record.
  - Repositories unregistered on every Machine, repositories with no remote and a present checkout, and personal non-repo Work remain `.project`.
  - Passing `attended: Set<WorkId>` (including optimistic `pendingAttendance`) to `portfolioRows` keeps a newly attended repo visible immediately before the server round-trip lands.
- **One post-order walk at `init` (`rollups: [WorkId: Rollup]`):**
  - `Rollup`: `open` (unended descendants), `waiting`, `working`, `stopped` (unended Work in subtree counted by strongest live status; `waiting` counts Work while header `● N` counts stops), `strongestExecution: Report<WorkExecution>?` (for collapsed-branch dot), `staleMachines: [String: UnixSeconds]` (Work known only from cached/held reports so stale branches show `<machine> as of HH:MM` rather than reading as idle).
  - Leaf nodes have `rollup == nil`.
- **Names & disambiguation:**
  - `Work.displayName`: `shortName` if non-empty, else `title` (single line, tail-truncated). Full title + tracker identifier move to tooltip and Brief.
  - Same-name repository roots (colliding `displayName.lowercased()` among the depth-0 rows of the queried scope) get a `disambiguator: String?`: parsed remote `owner/repo` (e.g., `loopflowstudio/api`), else preferred registration's checkout parent folder name (`URL(fileURLWithPath: reg.path).deletingLastPathComponent().lastPathComponent`), else reporting Machine label. Each step is kept only if it makes the colliding rows distinct; otherwise all of them fall to the short Work ID. Earlier IDs share one checkout path with the ID that replaced them, so in `All records` they always end on the short ID beside their standing sentence.
- **Visible rows (`portfolioRows(_ query: PortfolioQuery, active: WorkId?) -> [PortfolioRow]`):**
  - `PortfolioScope`: `case projects, allRecords` (stored in `DesktopPreferences.portfolioScope`, never enters Back/Forward history).
  - `PortfolioQuery`: `scope`, `filter`, `attendedOnly`, `attended: Set<WorkId>`, `machine: String?`, `search`, `expanded: Set<WorkId>`, `focusBranch: WorkId?`.
  - **One tree, two queries.** Shared by sidebar and canvas: `expandedWork` and the selection, so a branch opened in either is open in both. Canvas only: `scope`, the status filter, search and `focusBranch`. Sidebar only: its existing `WorkSidebarFilter` (`Waiting`, `Working`, `Attended`, Machine). The sidebar always queries `.projects`; set-aside records appear only in the canvas under `All records`.
  - Unfiltered (`filter == .all && !attendedOnly && search.isEmpty && machine == nil && focusBranch == nil`): walks only `topLevelIds` and recurses only into `query.expanded` — $O(\text{visible rows})$.
  - Filtered/searched/drilled-down: uses existing `WorkSearchIndex` (ASCII fast path) and transiently expands matching branches without mutating `preferences.expandedWork`. When `scope == .projects` yields 0 search matches, compute `setAsideMatchCount` so the empty state offers `"N matches in set-aside records"`.
- **Preferences & navigation (`ViewAddress`, `DesktopPreferences`, `WorkStore`):**
  - Rename `ViewAddress.Place.allWork` → `.portfolio` (still decoding saved `"allWork"` and `"ready"` entries to `.portfolio`).
  - Rename `WorkAction.allWork` → `.portfolio` (title `"Portfolio"`, shortcut `m` unchanged).
  - Replace `preferences.collapsedWork` with `preferences.expandedWork: Set<WorkId>?` (`nil` = unseeded; seeded once on first populated projection to ancestors of `attendedWork` minus any legacy `collapsedWork`, so upgraded users keep their expanded attended branches and fresh installs start with projects collapsed at depth 0). Add `preferences.portfolioScope: PortfolioScope = .projects`.
  - `WorkStore.toggleBranch(_:)`, `WorkStore.reveal(_:)` (expands ancestors of navigated Work without altering attendance), `WorkStore.drillDown(_ branch: WorkId, _ status: WorkStatusFilter)`.
  - `WorkStore.changeAttendance` stops navigating away on Unattend (and defaults `reveal: false` on Attend) so toggling attendance never yanks navigation.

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

1. **Rust `RepositoryRegistration` contract & Swift mirror.**
   - Add `RegistrationStanding`, `RepositoryRegistration` (with `path`), and `MachineState.repositories` in `loopflow-model`.
   - Implement `repository_plan_facts` in `loopflow-storage` and `repository_registrations` in `loopflow-execution/src/ops/machine_state.rs` (using `observe::try_exists`, `config::files::read`, and canonicalized temp-dir checks).
   - Update all DTO fixtures (`contract_machine_state.json`, `contract_machine_reading.json`, `machine_stated.json`, `machines_stated.json`, `server_schema.json`), `server/machines.rs` test JSON, Swift `MachineState.swift`, `WorkFixtureTransport.swift`, and `TaskFeedTests.swift`.
   - Verify: Rust `ops::machine_state::` tests (all 5 standings + unreadable path staying `Current` + macOS temp symlink) and Swift `ContractFixtureTests` / `DTOFixtureTests` / `ServerProtocolTests`.

2. **Shared projection (`standing`, `rollup`, `portfolioRows`) & benchmark gate.**
   - Add `Work.displayName`, personal-root unwrapping, same-name project disambiguation, three-part set-aside fold, single-pass post-order `Rollup`, and `portfolioRows(_:active:)`.
   - Rename `ViewAddress.Place.allWork` → `.portfolio` (decoding legacy `allWork`/`ready`), replace `collapsedWork` with `expandedWork: Set<WorkId>?` + `portfolioScope`, add `toggleBranch`/`reveal`/`drillDown`.
   - Build synthetic 3,000-Work fixture and `WorkPortfolioTests` covering: 4-level unattended branch, 300-char titles, 30 missing temp repos with open Tasks, 4 earlier IDs, two real `api` repos (remote vs parent-folder disambiguation), no-remote project, 3 Machines (live, cached/unreachable, never reported → nothing set aside until it reports → then exact 34 set aside), zero `attendWork` calls on deep open.
   - Verify: `WorkPortfolioTests` + projection/search timing in `syntheticPairedBenchmark`.

3. **Portfolio canvas (`WorkOutlinerView` + `WorkOutlinerTable`).**
   - Rewrite `WorkOutlinerTable` to fixed single-line rows with disclosure chevron, `StatusDot`, `displayName` + disambiguator, trailing `bell.fill`, wide/narrow (`< 700 pt`) column layouts, clickable count drill-down, keyboard navigation (`↑`/`↓`/`←`/`→`/`Return`) + cursor/scroll restore on Back, right-click Attend/Unattend menu, and `All records` standing sentences.
   - Delete `WorkTable`, Flow/Checkpoints/Attendance columns, `WorkFlowRunLabel`, Run-read plumbing in the table, and the variable-height cache.
   - Update `WorkOutlinerView` control row (`SegmentedSwitch`, status chips, search, set-aside match recovery button, unreported-Machine notice) and `WorkOutlinerRegressionTests` + `syntheticPairedBenchmark`.

4. **Sidebar, attendance controls, pushpin removal & Brief children.**
   - Move `WorkSidebarView` onto `portfolioRows`, add `Portfolio` `SidebarRow`, `Attended` chip, quiet `bell.fill` / hover `bell`/`bell.slash`, `N set aside` footer, and one-time `expandedWork` seed on first populated projection; delete `computeSidebarTree`, `SidebarEntry`, `hidePersonalRoot`, and `"Nothing attended."`.
   - Update `WorkDetailView` Brief header (`bell` / `bell.fill` + `Attended`), `WorkStore` help copy and no-navigate Unattend, `WorkChildrenView` single-line list defaulting to `All children`, `WorkTopBarView`, `WorkActions`, `WorkPalette`, and delete `pinImage`/`unpinImage`.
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
