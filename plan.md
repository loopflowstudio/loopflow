# Portfolio: browse projects and nested Work in Loopflow Desktop

Indivisible change, one PR, built in the slices at the end. Flow: `desktop`. Wave: flow.

## Observations (this Machine, 2026-12-15, read-only)

- `lf work ls --all --json`: 869 Work, 80 repository roots under My Work. 30 are named `.tmpXXXX`, 18 are named `repo`, 5 are named `loopflow`.
- `repository_plans`: 70 selected rows and 10 unselected (earlier IDs kept for a checkout; 4 of them are the extra `loopflow` rows). 59 selected rows point at a checkout that no longer exists, 49 of those under the temporary directory, and 38 of those still hold one open test Task. 10 rows have a present checkout outside the temporary directory.
- Open Work sits 1 to 5 levels deep (394 at depth 3, 210 at depth 4). 13 titles exceed 120 characters; area titles such as `apps` are whole goal paragraphs with the short name in `short_name`.
- The sidebar (`WorkTreeProjection.computeSidebarTree`) includes a row only when it or a descendant is attended. Attendance decides visibility.
- `pin` / `pin.slash` symbols survive in `WorkDetailView`, `WorkOutlinerView.Attendance` and `NativeTextPalette`.
- None of the registration facts above reach Desktop. `machines.state` carries Work execution only.
- "Portfolio" already names a Rust concept: this Machine's repository selection (`portfolio.rs`, folder or manual mode, `lf config set portfolio`). Desktop does not read it in the Work window.
- The browser sketch the brief mentions was not found in either checkout's `.lf/scratch/`. This design is drawn from the brief alone.

## What to build

Portfolio is the home Place of the Work window, and the sidebar is the same tree in a narrow rendition. Both show every real project and all of its nested Work. Browsing never writes anything. Attending is a separate, deliberate act about checkpoint routing.

**Sidebar.** Search, then a `Portfolio` row (selected while the home Place is open, shortcut `m`), then filter chips `Waiting n`, `Working n`, `Attended`, then the tree: projects at depth 0, collapsed on first run, each expandable through area, Work and nested Work whether or not anything below is attended. Rows show the short name on one line. A collapsed branch keeps today's strongest-status dot. An attended row carries a quiet trailing `bell.fill` glyph, and hover or keyboard cursor reveals the Attend or Unattend button. Selecting a row opens that Work and its existing conversation; the tree, expansion and selection stay put. A quiet footer line reads `69 set aside` and opens Portfolio on all records.

**Portfolio canvas.** The existing native outliner taught expansion. Columns at wide width: Work, Open, Waiting, Working, Stopped (right-aligned tabular counts, zero is blank), then State for leaf rows (`Waiting`, `Working`, `Stopped`, `Failed`, blank for Idle; full Rust sentence and Machine evidence in the tooltip). Below about 700 pt the three state counts fold into one State cell (`2 waiting · 1 stopped`). Every row is one line, so row height is fixed. Clicking a count sets that status filter and expands only that branch; filter expansion is transient and never saved. Search matches title, short name or ID and shows matches with their ancestors. When the default scope has no match but set-aside records do, the empty state offers `3 matches in set-aside records`.

**Scope switch.** `SegmentedSwitch`: `Projects | All records`. All records shows every root, with each set-aside root's reason sentence from its Machine. Deep links, the palette and history open any Work in either scope.

**Names.** `Work.displayName` = `shortName ?? title`, single line, tail-truncated. The tracker identifier and full title move to the tooltip and the Brief. Same-name projects gain a disambiguating fact: remote owner (`loopflowstudio/api`), else the checkout's parent folder, else the Machine.

**Brief children.** One line per child with display name, compact state word and open count, in place of the multi-line compact table. The `Reporting here | All children` switch stays for attended Work and now defaults to All children.

**Attendance.** The pushpin is gone. Brief header: `bell` icon button when unattended, `bell.fill` plus the word `Attended` when attended. Help text says who receives checkpoints: `Attend · checkpoints under this Work come to you on This Mac`, and the existing `Unattend · <ancestor> answers its checkpoints`. Unattending no longer navigates away, because the row no longer disappears.

## Which records are real projects

One rule, computed from positive evidence. Each Machine reports its registrations inside the reading it already sends; Desktop folds them.

A repository root is **set aside** only when all three hold:

1. At least one held reading registers it, and every registration of it, across every held reading, has a standing other than `current`.
2. No held reading, live or cached, shows execution under it: no attended Work, Session, Workspace or Run.
3. Every Machine in the fleet holds a reading. A Machine that has never reported blocks all setting aside, and the Portfolio footer says so (`Mac mini has not reported, so nothing is set aside`).

Standings, decided once in Rust, first match wins: `earlier_id` (an unselected `repository_plans` row for a checkout that selects another ID), `not_selected` (the Machine's portfolio is in manual mode and omits it), `checkout_missing` (the registered path is observed absent), `temporary` (the path lies under the Machine's temporary directory), else `current`. An unreadable path is `current`.

Consequences worth stating: a project with no remote and a present checkout is `current`. Open planned Work alone does not keep a record whose only checkout is gone. A repository no Machine registers has no evidence against it and stays. Nothing is deleted, merged or rewritten, and names are never inspected.

Expected on this Machine: 80 roots become about 10 projects, with about 70 set aside.

## Data structures

Rust, `loopflow-model/src/contract/machine_state.rs`:

```rust
#[non_exhaustive]
pub enum RegistrationStanding { Current, EarlierId, NotSelected, CheckoutMissing, Temporary }

pub struct RepositoryRegistration {
    pub repository_id: WorkId,
    pub selects: WorkId,            // equals repository_id unless EarlierId
    pub standing: RegistrationStanding,
    pub sentence: String,           // "Checkout missing at /Users/…/cadenza"
}
// MachineState gains: pub repositories: Vec<RepositoryRegistration>
```

Swift, `WorkTreeProjection`:

```swift
enum RecordStanding { case project, setAside([Report<RepositoryRegistration>]) }
struct Rollup { var open = 0, waiting = 0, working = 0, stopped = 0; var staleMachines: Set<String> = [] }
struct PortfolioRow: Identifiable {
    let work: Work; let depth: Int; let expanded: Bool?      // nil for a leaf
    let rollup: Rollup?; let execution: Report<WorkExecution>?
    let attended: Bool; let containsActive: Bool
}
enum PortfolioScope: String, Codable { case projects, allRecords }
struct PortfolioQuery: Hashable {
    var scope: PortfolioScope; var filter: WorkStatusFilter; var attendedOnly: Bool
    var machine: String?; var search: String; var expanded: Set<WorkId>
}
```

`ViewAddress.Place.allWork` is renamed `.portfolio`; saved `allWork` and `ready` entries decode to it. Preferences gain `expandedWork: Set<WorkId>` and `portfolioScope`. Scope and expansion are view state and never enter Back and Forward history.

## Key functions

- `ops::machine_state::repository_registrations(store) -> Vec<RepositoryRegistration>`: joins `repository_plans` with the portfolio selection; path presence goes through `observe`.
- `WorkTreeProjection.standing(of: WorkId) -> RecordStanding`: the three-part fold, memoized per projection.
- `WorkTreeProjection.rollup(for: WorkId) -> Rollup?`: one post-order walk at init. Counts use live reports only; Work known only from a cached report adds its Machine to `staleMachines`, and the row says `mini as of 14:02` where a zero would read as idle.
- `WorkTreeProjection.portfolioRows(_ query: PortfolioQuery, active: WorkId?) -> [PortfolioRow]`: emits visible rows only, so cost follows what is expanded. One memo serves sidebar and canvas. Replaces `sidebarTree` and the outliner's use of `entries`.
- `WorkStore.toggleBranch(_:)`, `reveal(_:)` (expands ancestors of the active Work on navigation) and `drillDown(_ branch: WorkId, _ status: WorkStatusFilter)`.

## Constraints

- Navigation sends no `work.attend`, starts no Session and starts no Run.
- Status, sentences and standings come from Rust. Desktop adds only the cross-Machine fold.
- No new table, file or cache. `machines.state` gains one required field; pin it in `tests/fixtures/dto/contract_machine_state.json` with Rust and Swift round-trips. A Machine on an older `lf` fails the reading and shows as such, which under rule 3 sets nothing aside.
- Only `LoopflowDesign` controls: `TreeRow`, `SidebarRow`, `FilterChip`, `SegmentedSwitch`, `InputField`, `StateView`, `StatusDot`, `RexIconButton`.
- Disposable test homes only. No live app, store, install or service change.

## Demo

Launch Loopflow Dev on a disposable home seeded from the portfolio fixture. The window opens on 6 projects with counts. Press `m` from anywhere to return. Expand `loopflow` to a fourth-level Work nobody attends, press Return, and its existing conversation opens with the tree still expanded beside it. Back restores the Portfolio scroll and selection. Switch to All records and read why each test repository is set aside.

## Verify

- `cargo test -p loopflow-execution --lib ops::machine_state::` : each standing from a seeded store, including an unreadable path staying `current`.
- `swift test --filter WorkPortfolioTests` on a fixture with 3,000 Work: a four-level unattended branch, 300-character titles, 30 missing temporary repositories each holding one open Task, 4 earlier IDs, two real projects both named `api`, a project with no remote, three Machines (live, unreachable with a held reading, never reported). Expect: with the third Machine unread, nothing set aside; once it reports, exactly the 34; both `api` rows present and told apart; expanding and opening the deep Work records zero `attendWork` calls and leaves `attendedOwners` unchanged; Back restores expansion and scroll.
- `LOOPFLOW_OUTLINER_BENCH=1 swift test --filter syntheticPairedBenchmark` at 1,000, 2,000 and 3,000 Work: first draw, expand and collapse of a 300-child branch, and search keystroke no slower than the #2204 table. The sidebar gets the same check at 1,000 visible rows.
- `uv run python scripts/loopflow-dev.py screenshots`: Portfolio at 1440×900 and 900×720 in Loopflow Dark, Loopflow Light and Terracotta, plus sidebar-expanded, All records, and Brief children. Inspect each PNG.

## Delete, do not maintain

- `pinImage` and `unpinImage` in `NativeTextPalette`, `Attendance.symbol`, the outliner's `.attendance` column, and the `pin` buttons in `WorkDetailView`. Context-menu Attend and Unattend survive.
- `computeSidebarTree`, `SidebarEntry`, `SidebarKey` and the `hidePersonalRoot` branch in `WorkSidebarView`. Collapsed-branch status rollup and `containsActive` survive inside `portfolioRows`.
- `preferences.collapsedWork`, seeded once into `expandedWork` as the ancestors of attended Work so today's sidebar opens looking the same.
- The `Nothing attended` and `Browse All Work` empty state, and the navigate-after-unattend branch in `changeAttendance`.
- The outliner's Flow and Checkpoints columns and its per-row height cache with their tests, once every row is one line. Flow and checkpoint text stay in Brief, Workflow and the Waiting popover.
- "All Work" as a title in `WorkAction`, `WorkTopBarView` crumbs, `docs/view-ontology.md` and `DESIGN.md`.

## Slices, riskiest first

1. Rust `RepositoryRegistration` on `machines.state`, the DTO fixture and the Swift mirror.
2. `standing`, `rollup` and `portfolioRows` with the fixture and `WorkPortfolioTests`; rerun the benchmark here.
3. Portfolio canvas on the outliner: expansion, count columns, scope switch, search, drill-down.
4. Sidebar on `portfolioRows`, the `Portfolio` row, the `Attended` chip and the preference seed.
5. Attendance controls and copy, pushpin removal, Brief children.
6. Screenshots, `docs/view-ontology.md` (the "Sidebar inclusion" row, Places, ledger), `DESIGN.md`, `docs/dev/reference.md` (Portfolio row).

Past 1,000 lines is likely. The change stays whole because slices 2 to 4 share one projection and the sidebar cannot ship half-converted.

## Follow-ups, not in this PR

- `lf work ls --all` applying the same default with a flag for all records.
- Retiring `task.pinned` from CLI JSON and renaming `work_pins` (a staged migration).
- Loopflow Mobile adopting `displayName` and the standing fold.

## Visual Intent

- **Chrome budget.** No new header or strip. The Portfolio pane keeps one control row (scope switch, status chips, search). Removed: the attendance column, the Flow and Checkpoints columns, and second lines in rows. The Brief header stays at 3 trailing controls.
- **Hierarchy.** In a one-second squint the project names dominate, then the count columns; Idle rows are bare. Everything below projects is collapsed until asked for. `sidebarFirstControl.minY == topRowStage.minY` is unchanged, since Search stays first.
- **Surfaces and themes.** `Pane`, `TreeRow`, `SidebarRow`, `FilterChip`, `SegmentedSwitch`, `InputField`, `StateView`, `StatusDot`, `RexIconButton`, and the outliner's `OutlinerTablePalette`. One stage level. Amber only on Waiting; Working stays a hollow neutral dot; the attended glyph is tertiary ink; no green.
- **Visual verification.** The screenshot runs listed under Verify, each PNG inspected in the three proof themes at both widths before publishing.
