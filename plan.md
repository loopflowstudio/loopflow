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
| `WorkScopes` (`swift/Loopflow/Models/WorkScopes.swift`) | **survives** (reshaped) | Single owner of planning-tree structure, flat `preorder: [Node]` (with `descendants: Range<Int>`, `openDescendants`, `isOpen`), `subtree(of:)`, `descendants(of:)`, `Reading<Report>`, `Rollup<Report>`, `Summary<Report>`, and `summarize(under:reading:)`. `Node.isOpen` is the one openness predicate (`ended == nil && id != personalRoot`, i.e. `isOpenWork`); no second `isOpen`/`isOpenWork` pair. |
| `WorkScopes.Reading<Report>` | **survives** (new; replaces the drafted `Activity`) | What one Work's Machines say now: `.live(Report)` or `.lastKnown([String: UnixSeconds])`; the closure returns `nil` when no Machine reports the Work. Named `Reading` after `MachineReading` because Desktop already uses "activity" for the chip counts (`activity(in:)`) and for `PortfolioRow.activity`. |
| `WorkExecutionReading` (`swift/Loopflow/Models/WorkScopes.swift`) | **survives** (new protocol) | Minimal `Sendable` protocol (`var execution: WorkExecution { get }`) conformed to by `WorkExecution` and `WorkTreeProjection.Report<WorkExecution>` so `Rollup` and `Summary` work uniformly on both platforms without closure boilerplate. |
| `WorkTreeProjection.Rollup` | **collapsed** | `typealias Rollup = WorkScopes.Rollup<Report<WorkExecution>>`; `strongestExecution` renamed to `strongest`. |
| `MobileWorkTree.Rollup` | **collapsed** | `public typealias Rollup = WorkScopes.Rollup<WorkExecution>`; its `index`, `count`, and `descendants` fields are **deleted** in favor of `WorkScopes.Node.descendants`. |
| `WorkTreeProjection.summarize(_:)` | **collapsed** | Replaced by `scopes.summarize` plus `collectWaiting()`, a loop over `summary.activeAgents(under: nil)` where status is `.waiting`. |
| `WorkTreeProjection.activeReports`, `agentRanges`, `activityCounts` | **deleted** | `activeReports`/`agentRanges` live in `WorkScopes.Summary`; `activity(in:)` derives both counts from `summary.activeAgents(under:)`. |
| `WorkTreeProjection.activity(in:)` | **survives** (derived) | Chip counts for a scope, excluding the scope's own Run. `working` = agents under the scope with `status == .working`. `waiting` = agents under the scope that have a `waitingRanges` entry — Work with a **visible stop or blocked landing**, never a plain `status == .waiting` count (`chipsCountMatchingWorkOnceWithoutContextRowsOrSessionStops` holds `rollups[wave].waiting == 1` beside `activity(in: wave).waiting == 0`). |
| `MobileTaskRow.Placement` vs `WorkTreeProjection.Report<WorkExecution>` | **both survive here** | Same concept (one Machine's answer about one Work, with `cachedAt`) in two types; it is why `Rollup` is generic and `WorkExecutionReading` exists. Merging them is a separate outcome — see `## Deferred findings`. |
| `WorkTreeProjection.subtree(_:)` | **collapsed** | Replaced by O(1) `scopes.subtree(of:)` slice over `WorkScopes.preorder`. |
| `MobileWorkTree.order`, `activeIndices`, `descendantRange(of:)`, manual DFS + reverse post-order pass | **deleted** | Replaced by `scopes.subtree(of:)`, `scopes.descendants(of:)`, and `scopes.summarize(under: repositories)`. |
| `MobileWorkTree.agents(under:applying:)` | **survives** | Thin Mobile overlay: maps `summary.activeAgents(under: scope)` to `[MobileTaskRow]`, applies `PendingChanges`, filters `!ended && isAgent`, and sorts by `statusPriority`. |
| `MobileWorkTree.parentRollup(_:)` | **survives** | Thin Mobile lookup: checks `scopes.canScope(id)` and visible `rows[id]`, returning `summary.rollups[id]` or `Rollup(open: 0, including: row.ended ? nil : row.execution)` for childless open repositories. |
| `[MobileTaskRow].agentStatusFacts` (`swift/LoopflowMobile/MobileAgents.swift`) | **survives** (simplified) | Reduces live rows into `WorkScopes.Rollup<WorkExecution>` instead of duplicating the status switch. |
| `WorkTreeProjection.waiting`, `waitingRanges` | **survives** | Desktop-only deduplicated `WaitingItem` list (checkpoints + blocked landings), now built solely from `summary.activeAgents` where `status == .waiting`. |

---

## Source of truth & affected surfaces

- **Canonical planning & rollup owner:** `WorkScopes` in `swift/Loopflow/Models/WorkScopes.swift`.
  - Built once from `[Work]` (deduplicating duplicate `Work.id`s by first occurrence, matching `byID`).
  - Precomputes `preorder: [Node]` (one DFS over `roots`, no visited set: after deduplication every Work has one parent, so everything reachable from a root is a tree, and a parent cycle has no root and stays out of `preorder` exactly as it stays out of today's catalog) and `indices: [WorkId: Int]`, giving every node its `depth`, contiguous `descendants: Range<Int>`, `openDescendants: Int`, and `isOpen: Bool`.
  - `summarize(under subtrees: [WorkId]? = nil, reading: (WorkId) -> Reading<Report>?) -> Summary<Report>` walks each named subtree's contiguous `preorder` slice (`nil` = every root; the label is `under:` because Mobile passes visible repositories, which are not `scopes.roots`) in one linear pass:
    - Leaves (`node.descendants.isEmpty`): record directly into enclosing branch, **no** `Rollup` entry created in `summary.rollups`.
    - Branches (everything else): seed `Rollup(open: node.openDescendants)`, record own execution (into `branch` and `activeAgents` **before** capturing `agentStart`), visit `node.descendants`, store `agentRanges[node.id] = agentStart..<activeAgents.count` when non-empty and `node.isOpen`, store `rollups[node.id] = branch`, and fold `branch` into `parent` (without double-adding `open`).
    - `Summary.activeAgents(under scope: WorkId?) -> ArraySlice<Report>` returns `activeAgents[...]` for `nil`, or `agentRanges[scope].map { activeAgents[$0] } ?? []` for a named scope. Sorting stays at the two consumers; `Summary` has no sorted accessor.
- **Consumers:**
  - **Desktop (`swift/LoopflowMac/`):**
    - `WorkTreeProjection`: reuses `scopes` (including `preorder` and `indices`), `catalog`, and `memo` across Machine frames when `sourceWorks == works`. Calls `scopes.summarize` over `scopes.roots` (returning `.live(best)`, `.lastKnown(staleMachines)`, or `nil`). Builds `waiting`/`waitingRanges` by iterating only `summary.activeAgents` where `status == .waiting`. Exposes `rollups` (`summary.rollups`), `agents(under:)` (`summary.activeAgents(under:)` sorted by `statusPriority`), and `activity(in:)` (counting from `summary.activeAgents(under:)`). `PortfolioRow.activity` uses `rollup ?? Rollup(including: execution)`.
    - Existing callers (`WorkAgentsDrawer`, `WorkOutlinerTable`, `WorkSidebarView`, `WorkDetailView`, `RepositoriesStore`, `RepositoryGraph`) keep using `WorkTreeProjection.Rollup` with no view changes; `WorkTreeProjection.swift` and `WorkPortfolioTests.swift` update `strongestExecution` → `strongest`.
  - **Mobile (`swift/LoopflowMobile/`, `swift/LoopflowiOS/`):**
    - `MobileWorkTree`: builds `rows` via `scopes.subtree(of: repository)` for each visible open repository, calls `scopes.summarize(under: repositories)` returning `row.execution.map(Reading.live)`. `descendants(of:)` uses `scopes.descendants(of:)` / `scopes.subtree(of:)`; `agents(under:applying:)` slices `summary.activeAgents(under:)` before applying `PendingChanges`; `parentRollup(_:)` returns `summary.rollups[id] ?? Rollup(including: row.ended ? nil : row.execution)` when `scopes.canScope(id)` and `rows[id] != nil`.
    - `MobileAgents.swift`: `agentStatusFacts` delegates status counting to `WorkScopes.Rollup<WorkExecution>`.
    - `TaskListView.swift` and `AgentsGrid.swift`: unchanged.
- **Absent / error / edge states:**
  - **Cached-only / offline Machines:** never produce `.live` activity, never enter `activeAgents` or `strongest`. Desktop returns `.lastKnown([machine: cachedAt])` so `Rollup.staleMachines` preserves `"Last known activity"` and `"Away · as of …"` labels; Mobile keeps per-row `unread` on `MobileTaskRow`.
  - **Ended Work:** skipped by `record` (never enters `activeAgents` or execution rollups) and excluded from `openDescendants`, while open descendants beneath an ended Work still roll up into ancestors.
  - **`personalRoot`:** `isOpenWork` is `false`; skipped by `record` and never recorded in `agentRanges`, so `agents(under: personalRoot)` is empty while `activeAgents(under: nil)` covers all top-level descendants.
  - **Set-aside repositories:** Desktop summarizes `scopes.roots` so **All records** retains rollups; Mobile passes visible `repositories` so hidden repositories and non-repository roots (`notes`) never appear in `rows`, `parentRollup`, `descendants`, or `agents(under:)`.
  - **Childless open repository (e.g. `repo_101`):** not in `summary.rollups` (keeps Desktop `PortfolioRow.state` leaf behavior intact); `PortfolioRow.activity` and `MobileWorkTree.parentRollup` both synthesize `Rollup(open: 0, including: directExecution)`.
  - **Cycles & duplicate IDs:** `WorkScopes.init` skips duplicate IDs in `works` before filling `children` (today a repeated child is appended twice and Desktop lists it twice). That is the whole fix: with unique IDs the DFS cannot revisit a node, so `preorder` carries no `indices[id] == nil` guard. A test builds a parent cycle and a duplicated record and expects termination, no duplicate rows, and the cycle's Works absent.
  - **Scopes that are not open:** `activity(in:)` and Mobile `agents(under:)` now answer empty for an ended branch (Desktop used to keep chip counts for it; Mobile used to list its live descendants). No caller passes one: both platforms resolve scope through `resolvedScope`/`canScope`.
  - **A Run reported on `personalRoot`:** no longer rolled up or listed (Desktop used to include it). No such Run exists in practice.

---

## Boundaries & security

- **Performance & scale (1,000–3,000+ Works on Desktop):**
  - **Cold init:** `WorkScopes.init` performs one DFS; Desktop builds `catalog` linearly from `scopes.preorder` instead of running a second DFS over `scopes.children`.
  - **Machine-frame refresh (`carrying: previous`):** reuses `scopes`, `catalog`, and `memo`. `scopes.summarize` scans compact `WorkScopes.Node` structs (~56 B vs ~250+ B `WorkTreeProjection.Entry`), allocates `Rollup` entries only for branches (~40 out of 3,000), skips `activityCounts` dictionary allocation completely, and collects `waiting` only across live `.waiting` agents in `summary.activeAgents` (typically < 20 items).
  - **Subtree & agent queries:** `scopes.subtree(of:)`, `scopes.descendants(of:)`, and `summary.activeAgents(under:)` are O(1) `ArraySlice` lookups (replacing Desktop's stack+`Set` `subtree(_:)` DFS and Mobile's linear scan over `activeIndices`).
  - **Empty `staleMachines`:** Swift's empty `[:]` singleton allocates zero heap memory on Mobile and on live Desktop branches.
- **Equatable:** `MobileWorkTree` is `Equatable` and stores the summary, so `Rollup` and `Summary` are `Equatable where Report: Equatable`; Desktop's `Report<WorkExecution>` stays non-`Equatable`.
- **Generic code across modules:** `summarize` and `Rollup.include` are generic in `Loopflow` and called from `LoopflowMac`, so they run unspecialized unless marked `@inlinable`. Measure first; add `@inlinable` (with `@usableFromInline` storage) only if `refresh` regresses against the baseline.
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

Pass 1 landed locally in cd8051d30. Boundary check and eight isolated Swift 6.1 tests passed, including the unchanged delegated-wait check and a temporary 3,000-Work refresh smoke test. Full suites and paired timings remain unverified.

### Pass 2: Verification on a macOS 26 / Swift 6.2 host
0. The repository package requires a newer toolchain than this host (Xcode 16.4, Swift 6.1.2). The benchmark is opt-in, prints numbers without asserting, and CI does not run it. So: record `proj_init` and `refresh` at the base commit `385d6b273` and at HEAD on the same macOS 26 host, three runs each, and put both tables in the PR. If no such host is reached, say so in the PR instead of claiming the bar.
1. Run focused Desktop/Mobile test suites, `LOOPFLOW_OUTLINER_BENCH=1` benchmark (confirming `proj_init` and `refresh` latency stay at or below baseline), and `scripts/test_ios.py` on a Swift 6.2 host / CI.

---

## Review targets

Built review of cd8051d30 (2026-12-27): targets 1–4 and 6 hold. 1, 4 and 6 were checked directly; 2 and 3 by reading, since this host cannot compile the package. One target remains, owed at publish and not by another `implement` pass:

1. The PR shows base-vs-HEAD `proj_init` and `refresh` at 1,000 / 2,000 / 3,000 Works from one macOS 26 host, HEAD at or below base — or states that it was not measured. If `refresh` regresses, the first suspect is `summarize` / `Rollup.include` running unspecialized across the `Loopflow` → `LoopflowMac` module boundary (`@inlinable`).

CI owns the full Desktop and iOS suites; none ran on this host.

## Deferred findings

For `ship-review`:

- **`Placement` and `Report<WorkExecution>` are one concept in two types** (separate outcome, roughly a day: move `Report<Value>` into `Loopflow/Models`, build `MobileTaskRow.placements` from it, delete `Placement`, `WorkExecutionReading`, and the `Report` type parameter on `Rollup`/`Summary`). Until then the generic and the one-requirement protocol are the cost of sharing the pass.
  - Alternative to weigh in that outcome: `Summary` holds Work IDs for `strongest` and the Agent list and the closure returns a plain `WorkExecution`; each platform looks up its own row. Smaller, but Desktop recomputes the strongest live report per lookup, so benchmark first.
- **"Reading" names two unrelated things in `WorkScopes.swift`:** the protocol `WorkExecutionReading` (carries a `WorkExecution`) and the enum `Reading` (live or last known). Not renamed here because the protocol should be deleted by the outcome above, not relabelled.
- **`staleMachines` is filled on Desktop only.** A Mobile parent whose children are all last-known shows no rollup hint; Desktop shows "Last known activity". Mobile could return `.lastKnown` from the same placements at no cost; whether the phone should show it is a product choice (separate outcome, small).
- **Mobile tile after a pending reopen** (questions.md #2): reopening an ended Work that still has a live Run shows its Agent tile on the next reading instead of immediately. Accepted for parity.
- **Note:** `Summary.activeAgents(under:)` is the only accessor; "agent" already means not idle, so `agents(under:)` would match both consumers. Rename only.
- **Note:** `[MobileTaskRow].agentStatusFacts` repeats the `!ended && unread == nil` test that `MobileTaskRow.status` owns.
- **Note:** `MobileWorkTree` equality compares the derived `summary` after `rows`; redundant, not wrong. Mobile rollups carry `waiting`/`working`/`stopped`/`failed` that no iPhone view reads yet.
