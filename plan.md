# Plan: Consolidate WorkTreeProjection and MobileWorkTree rollups into WorkScopes

## Outcome & demo

Live-Agent slicing (`agents(under:)`) and branch rollups (`open`, `waiting`, `working`, `stopped`, `failed`, `strongest`, `staleMachines`) live once in shared `WorkScopes` (`swift/Loopflow/Models/WorkScopes.swift`). Both Desktop (`WorkTreeProjection`) and Mobile (`MobileWorkTree`) consume the same precomputed preorder and summarization pass, removing the duplicated traversal and post-order rollup logic while keeping Desktop's 1,000–3,000-Work outliner and Machine-frame refresh fast.

**Headless acceptance check (demo):**
```bash
# Shared, Desktop, and Mobile rollup/agent parity + outliner regressions
scripts/test_desktop.sh --filter "WorkScopesTests|MobileWorkTreeTests|WorkScopeTests|WorkPortfolioTests|WorkOutlinerRegressionTests|PendingChangesTests|MobileAgentsTests"

# Verify Desktop init/refresh latency at 1,000–3,000 Works does not regress
LOOPFLOW_OUTLINER_BENCH=1 scripts/test_desktop.sh --filter syntheticPairedBenchmark

# Multiplatform boundary check and iOS build/tests
uv run python scripts/check_swift_multiplatform_boundaries.py
uv run python scripts/test_ios.py
```

> **Host probe note:** This checkout's host currently has Xcode with Swift 6.1.2 (macOS 15), whereas `swift/Package.swift` requires `swift-tools-version: 6.2` / `.macOS(.v26)`. Language semantics (conditional conformance `extension WorkTreeProjection.Report: WorkExecutionReading where Value == WorkExecution` and extending `typealias Rollup = WorkScopes.Rollup<Report<WorkExecution>>`) were verified with `swift -e`; full SwiftPM / iOS test runs require a Swift 6.2 / Xcode 26 host or CI.

---

## Noun inventory

| Noun | Disposition | Role / Replacement |
|---|---|---|
| `WorkScopes` (`swift/Loopflow/Models/WorkScopes.swift`) | **survives** (reshaped) | Single owner of planning-tree structure, flat `preorder: [Node]` (with `descendants: Range<Int>`, `openDescendants`, `isOpen`), `subtree(of:)`, `descendants(of:)`, `Rollup<Report>`, `Summary<Report>`, and `summarize(roots:activity:)`. |
| `WorkExecutionReading` (`swift/Loopflow/Models/WorkScopes.swift`) | **survives** (new protocol) | Minimal `Sendable` protocol (`var execution: WorkExecution { get }`) conformed to by `WorkExecution` and `WorkTreeProjection.Report<WorkExecution>` so `Rollup` and `Summary` work uniformly on both platforms without closure boilerplate. |
| `WorkTreeProjection.Rollup` | **collapsed** | `typealias Rollup = WorkScopes.Rollup<Report<WorkExecution>>`; `strongestExecution` renamed to `strongest`. |
| `MobileWorkTree.Rollup` | **collapsed** | `public typealias Rollup = WorkScopes.Rollup<WorkExecution>`; its `index`, `count`, and `descendants` fields are **deleted** in favor of `WorkScopes.Node.descendants`. |
| `WorkTreeProjection.summarize(_:)` | **collapsed** | Replaced by `scopes.summarize` plus a tiny `collectWaiting(from: summary.activeAgents)` loop over only live `.waiting` agents. |
| `WorkTreeProjection.activeReports`, `agentRanges`, `activityCounts` | **deleted** | `activeReports`/`agentRanges` live in `WorkScopes.Summary`; `activity(in:)` counts directly from `summary.activeAgents(under:)`. |
| `WorkTreeProjection.subtree(_:)` | **collapsed** | Replaced by O(1) `scopes.subtree(of:)` slice over `WorkScopes.preorder`. |
| `MobileWorkTree.order`, `activeIndices`, `descendantRange(of:)`, manual DFS + reverse post-order pass | **deleted** | Replaced by `scopes.subtree(of:)`, `scopes.descendants(of:)`, and `scopes.summarize(roots: repositories)`. |
| `MobileWorkTree.agents(under:applying:)` | **survives** | Thin Mobile overlay: maps `summary.activeAgents(under: scope)` to `[MobileTaskRow]`, applies `PendingChanges`, filters `!ended && isAgent`, and sorts by `statusPriority`. |
| `MobileWorkTree.parentRollup(_:)` | **survives** | Thin Mobile lookup: checks `scopes.canScope(id)` and visible `rows[id]`, returning `summary.rollups[id]` or `Rollup(open: 0, including: row.ended ? nil : row.execution)` for childless open repositories. |
| `[MobileTaskRow].agentStatusFacts` (`swift/LoopflowMobile/MobileAgents.swift`) | **survives** (simplified) | Reduces live rows into `WorkScopes.Rollup<WorkExecution>` instead of duplicating the status switch. |
| `WorkTreeProjection.waiting`, `waitingRanges` | **survives** | Desktop-only deduplicated `WaitingItem` list (checkpoints + blocked landings), now built solely from `summary.activeAgents` where `status == .waiting`. |

---

## Source of truth & affected surfaces

- **Canonical planning & rollup owner:** `WorkScopes` in `swift/Loopflow/Models/WorkScopes.swift`.
  - Built once from `[Work]` (deduplicating duplicate `Work.id`s by first occurrence, matching `byID`).
  - Precomputes `preorder: [Node]` (cycle-safe DFS over `roots`) and `indices: [WorkId: Int]`, giving every node its `depth`, contiguous `descendants: Range<Int>`, `openDescendants: Int`, and `isOpen: Bool`.
  - `summarize(roots: [WorkId]? = nil, activity: (WorkId) -> Activity<Report>) -> Summary<Report>` walks each root's contiguous `preorder` slice in one linear pass:
    - Leaves (`!node.hasChildren`): record directly into enclosing branch, **no** `Rollup` entry created in `summary.rollups`.
    - Branches (`node.hasChildren`): seed `Rollup(open: node.openDescendants)`, record own execution (into `branch` and `activeAgents` **before** capturing `agentStart`), visit `node.descendants`, store `agentRanges[node.id] = agentStart..<activeAgents.count` when non-empty and `isOpenWork`, store `rollups[node.id] = branch`, and fold `branch` into `parent` (without double-adding `open`).
    - `Summary.activeAgents(under scope: WorkId?) -> ArraySlice<Report>` returns `activeAgents[...]` for `nil`, or `agentRanges[scope].map { activeAgents[$0] } ?? []` for a named scope. `Summary.agents(under:)` returns that slice sorted descending by `execution.statusPriority` (Timsort preserves tree preorder for ties).
- **Consumers:**
  - **Desktop (`swift/LoopflowMac/`):**
    - `WorkTreeProjection`: reuses `scopes` (including `preorder` and `indices`), `catalog`, and `memo` across Machine frames when `sourceWorks == works`. Calls `scopes.summarize` over `scopes.roots` (returning `.live(best)` or `.stale(staleMachines)`). Builds `waiting`/`waitingRanges` by iterating only `summary.activeAgents` where `status == .waiting`. Exposes `rollups` (`summary.rollups`), `agents(under:)` (`summary.agents(under:)`), and `activity(in:)` (counting from `summary.activeAgents(under:)`). `PortfolioRow.activity` uses `rollup ?? Rollup(including: execution)`.
    - Existing callers (`WorkAgentsDrawer`, `WorkOutlinerTable`, `WorkSidebarView`, `WorkDetailView`, `RepositoriesStore`, `RepositoryGraph`) keep using `WorkTreeProjection.Rollup` with no view changes; `WorkTreeProjection.swift` and `WorkPortfolioTests.swift` update `strongestExecution` → `strongest`.
  - **Mobile (`swift/LoopflowMobile/`, `swift/LoopflowiOS/`):**
    - `MobileWorkTree`: builds `rows` via `scopes.subtree(of: repository)` for each visible open repository, calls `scopes.summarize(roots: repositories)` returning `.live(execution)` or `.none`. `descendants(of:)` uses `scopes.descendants(of:)` / `scopes.subtree(of:)`; `agents(under:applying:)` slices `summary.activeAgents(under:)` before applying `PendingChanges`; `parentRollup(_:)` returns `summary.rollups[id] ?? Rollup(including: row.ended ? nil : row.execution)` when `scopes.canScope(id)` and `rows[id] != nil`.
    - `MobileAgents.swift`: `agentStatusFacts` delegates status counting to `WorkScopes.Rollup<WorkExecution>`.
    - `TaskListView.swift` and `AgentsGrid.swift`: unchanged.
- **Absent / error / edge states:**
  - **Cached-only / offline Machines:** never produce `.live` activity, never enter `activeAgents` or `strongest`. Desktop returns `.stale([machine: cachedAt])` so `Rollup.staleMachines` preserves `"Last known activity"` and `"Away · as of …"` labels; Mobile keeps per-row `unread` on `MobileTaskRow`.
  - **Ended Work:** skipped by `record` (never enters `activeAgents` or execution rollups) and excluded from `openDescendants`, while open descendants beneath an ended Work still roll up into ancestors.
  - **`personalRoot`:** `isOpenWork` is `false`; skipped by `record` and never recorded in `agentRanges`, so `agents(under: personalRoot)` is empty while `activeAgents(under: nil)` covers all top-level descendants.
  - **Set-aside repositories:** Desktop summarizes `scopes.roots` so **All records** retains rollups; Mobile passes visible `repositories` so hidden repositories and non-repository roots (`notes`) never appear in `rows`, `parentRollup`, `descendants`, or `agents(under:)`.
  - **Childless open repository (e.g. `repo_101`):** not in `summary.rollups` (keeps Desktop `PortfolioRow.state` leaf behavior intact); `PortfolioRow.activity` and `MobileWorkTree.parentRollup` both synthesize `Rollup(open: 0, including: directExecution)`.
  - **Cycles & duplicate IDs:** `WorkScopes.init` skips duplicate IDs in `works` and guards `preorder` with `indices[id] == nil`.

---

## Boundaries & security

- **Performance & scale (1,000–3,000+ Works on Desktop):**
  - **Cold init:** `WorkScopes.init` performs one DFS; Desktop builds `catalog` linearly from `scopes.preorder` instead of running a second DFS over `scopes.children`.
  - **Machine-frame refresh (`carrying: previous`):** reuses `scopes`, `catalog`, and `memo`. `scopes.summarize` scans compact `WorkScopes.Node` structs (~56 B vs ~250+ B `WorkTreeProjection.Entry`), allocates `Rollup` entries only for branches (~40 out of 3,000), skips `activityCounts` dictionary allocation completely, and collects `waiting` only across live `.waiting` agents in `summary.activeAgents` (typically < 20 items).
  - **Subtree & agent queries:** `scopes.subtree(of:)`, `scopes.descendants(of:)`, and `summary.activeAgents(under:)` are O(1) `ArraySlice` lookups (replacing Desktop's stack+`Set` `subtree(_:)` DFS and Mobile's linear scan over `activeIndices`).
  - **Empty `staleMachines`:** Swift's empty `[:]` singleton allocates zero heap memory on Mobile and on live Desktop branches.
- **Multiplatform boundary:** `swift/Loopflow/Models/WorkScopes.swift` remains pure Foundation/model code (no `LoopflowDesign` or platform-only imports, no `#if`), verified by `scripts/check_swift_multiplatform_boundaries.py`.
- **Security:** Pure in-memory Swift model refactor; no auth, secrets, storage, wire DTO, or outbound network changes. `lf security-review` is not needed.

---

## What goes

**Deleted in the same change:**
- `WorkTreeProjection.Rollup` struct body and `strongestExecution` property (replaced by `WorkScopes.Rollup` and `strongest`).
- `WorkTreeProjection.summarize(_:)`, `activeReports`, `agentRanges`, `activityCounts`, and `subtree(_:)`.
- `MobileWorkTree.Rollup` struct body (including `index`, `count`, `descendants`), `order`, `activeIndices`, `descendantRange(of:)`, and Mobile's stack DFS + reverse post-order rollup loop.

**Explicitly excluded:**
- No Rust, SQLite, wire DTO, or Swift UI (`swift/LoopflowMac/...View.swift`, `swift/LoopflowiOS/...View.swift`) changes.
- Desktop-only `Report<Value>`, `WaitingItem`, `WorkSearchIndex`, and `PortfolioRow` memoization stay in `WorkTreeProjection.swift`.
- Mobile-only `PendingChanges` overlay stays in `MobileTaskList.swift`.

---

## Passes

### Pass 1: Unify preorder, rollups, and live-agent slicing in `WorkScopes`
Land the whole consolidation coherently (no dual-write or adapter split):
1. Extend `swift/Loopflow/Models/WorkScopes.swift` with `WorkExecutionReading`, `WorkScopes.Node`, `preorder`/`indices` (built once in `init` with duplicate/cycle guards), `subtree(of:)`, `descendants(of:)`, `Activity`, `Rollup`, `Summary`, and `summarize(roots:activity:)`.
2. Update `swift/LoopflowMac/Work/WorkTreeProjection.swift` to typealias `Rollup = WorkScopes.Rollup<Report<WorkExecution>>`, conform `Report` to `WorkExecutionReading where Value == WorkExecution`, build `catalog` from `scopes.preorder`, replace `summarize(_:)`/`activeReports`/`agentRanges`/`activityCounts`/`subtree(_:)` with `scopes.summarize` + `collectWaiting(from:)` + `scopes.subtree(of:)`, and rename `strongestExecution` → `strongest` (updating `WorkPortfolioTests.swift`).
3. Update `swift/LoopflowMobile/MobileTaskList.swift` to typealias `Rollup = WorkScopes.Rollup<WorkExecution>`, build `rows` from `scopes.subtree(of:)`, replace `order`/`activeIndices`/post-order loop with `scopes.summarize(roots: repositories)`, and delegate `descendants(of:)`, `agents(under:applying:)`, and `parentRollup(_:)`. Simplify `MobileAgents.swift`'s `agentStatusFacts` to reduce into `WorkScopes.Rollup<WorkExecution>`.

### Pass 2: Parity, edge-case, and performance verification
1. Expand `swift/LoopflowTests/WorkScopesTests.swift` to test `WorkScopes.summarize` directly and verify parity across: childless open repositories (with and without own live Run), ended parent with open live child, stale-machine aggregation, duplicate IDs and cycles, `personalRoot` exclusion, and repository-level Runs appearing only above the repository.
2. Run `scripts/check_swift_multiplatform_boundaries.py`, focused Desktop/Mobile test suites, `LOOPFLOW_OUTLINER_BENCH=1` benchmark (confirming `proj_init` and `refresh` latency stay at or below baseline), and `scripts/test_ios.py` on a Swift 6.2 host / CI.
