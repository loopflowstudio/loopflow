# b452e0 — Rename Mobile Task* types to Work

## Outcome & demo

After e61dd9 (#2295), Loopflow Mobile's list rows, opened-Work handle, live feed,
observation pipeline, and two-panel detail view represent repositories, parent Work,
and leaf Work uniformly. This change renames those Swift types, their files, their
tests, and their references in `docs/view-ontology.md` and `swift/LoopflowiOS/README.md`
from `Task*` to `Work*` so Mobile matches Desktop's `Work*` vocabulary (`WorkWindowView`,
`WorkChangesView`, `WorkFilesView`, `MobileWorkTree`) with no half-renamed seam across
the Work list, observation pipeline, or panel views. Pure mechanical rename in one PR:
zero behavior, wire DTO, accessibility-identifier, perf-key, or layout changes.

**Demo / headless acceptance check** (all three pass on the finished diff):
```bash
# 1. Zero stale symbol or filename references outside .lf/
rg -n '\b(MobileTaskRow|MobileTask|TaskFeed|TaskListView|TaskWorkspaceView|TaskFilesTreeView|TaskFilesTree|TaskChangesView|TaskFileView|TaskDiffView|TaskSessionPicker|RemoteTaskObservation|observeTasks|MobileRemoteTaskWorkspaceTests|TaskActionsTests|TaskFeedTests|MobileTaskList)\b' swift docs

# 2. LoopflowMobile + design ratchet/discipline macOS tests pass headless
scripts/test_desktop.sh --filter 'MobilePanelDeckTests|MobileAgentsTests|PendingChangesTests|WorkScopesTests|MobileReadyTests|MobileRemoteWorkTests|DesignDisciplineTests|DesignRatchetTests'

# 3. LoopflowiOS app + unit tests build and pass on a disposable Simulator
uv run python scripts/test_ios.py
```
Expected: command 1 exits non-zero with zero matches (`MobileTaskCreation*` does not
match word-bounded `MobileTask`); commands 2 and 3 build cleanly and pass all tests
with no changes to `design_ratchet_baseline.json`.

## Noun inventory

Pure rename — no new concepts, no new types, no compatibility aliases.

| Before | After | Status | Where declared / distinct role |
|---|---|---|---|
| `MobileTaskRow` | `MobileWorkRow` | survives (renamed) | `LoopflowMobile/MobileTaskList.swift` → `MobileWorkList.swift`; one planning row from `work.ls` joined to fleet `WorkExecution` placements |
| `MobileTask` | `MobileWork` | survives (renamed & moved) | Moved from `MobileTaskCreation.swift` into `MobileWorkList.swift` beside `MobileWorkRow`; opened-Work handle that can exist before `MobileWorkTree` contains the row (cold `loopflow://` deep links, `work.create` receipts, `MobileReadyView` opens), seeding `title`, `primarySession`, and `workspace` until `WorkFeed.row(_:)` resolves live |
| `RemoteTaskObservation` | `RemoteWorkObservation` | survives (renamed) | `LoopflowMobile/RemoteTaskObservation.swift` → `RemoteWorkObservation.swift`; joins `work.ls` and `machines.state` subscriptions into `Reading<MobileWorkTree>` with offline disk restore for `WorkFeed` |
| `RemoteMobileClient.observeTasks` | `RemoteMobileClient.observeWork` | survives (renamed) | `LoopflowMobile/RemoteMobileClient.swift`; starts `RemoteWorkObservation` for `WorkFeed` |
| `RemoteMobileClient.task(id:)` | `RemoteMobileClient.work(id:)` | survives (renamed) | `LoopflowMobile/RemoteMobileClient.swift`; fetches one `MobileWork` via `work.show` + primary Session lookup |
| `TaskFilesTree` | `WorkFilesTree` | survives (renamed) | `LoopflowMobile/TaskFilesTree.swift` → `WorkFilesTree.swift`; follows a Work's active Workspace across Machines and pages directories for `WorkFilesTreeView` |
| `TaskFeed` | `WorkFeed` | survives (renamed) | `LoopflowiOS/TaskListView.swift` → `WorkListView.swift`; `@Observable` live feed joining `MobileWorkTree`, `PendingChanges`, `MobileReadyFeed`, `MobileSubmissions`, and `SessionChats` |
| `TaskListView` | `WorkListView` | survives (renamed) | `LoopflowiOS/TaskListView.swift` → `WorkListView.swift`; scoped Mobile Work list, embedded `AgentsGrid`, pending creations, filter/search, and completion trigger |
| `TaskWorkspaceView` | `WorkPanelsView` | survives (renamed) | `LoopflowiOS/TaskWorkspaceView.swift` → `WorkPanelsView.swift`; Chat + Companion panel pair and nested sheet host (`WorkPanelsView`, not `WorkWorkspaceView`, because Workspace means a branch/checkout on a Machine) |
| `TaskChangesView`, `TaskFileView`, `TaskDiffView`, `TaskSessionPicker` | `WorkChangesView`, `WorkFileView`, `WorkDiffView`, `WorkSessionPicker` | survive (renamed) | Internal companion/sheet/menu views inside `WorkPanelsView.swift`; renamed with their host file so no `Task*` views sit beside `WorkFilesTreeView` |
| `TaskFilesTreeView` | `WorkFilesTreeView` | survives (renamed) | `LoopflowiOS/TaskFilesTreeView.swift` → `WorkFilesTreeView.swift`; Workspace directory tree view (removes the last `Task*.swift` view in `LoopflowiOS/`) |
| `TaskFeedTests` | `WorkFeedTests` | survives (renamed) | `LoopflowiOSTests/TaskFeedTests.swift` → `WorkFeedTests.swift` |
| `TaskActionsTests` | `WorkActionsTests` | survives (renamed) | `LoopflowiOSTests/TaskActionsTests.swift` → `WorkActionsTests.swift` |
| `MobileRemoteTaskWorkspaceTests` | `MobileRemoteWorkTests` | survives (renamed) | `LoopflowTests/MobileRemoteTaskWorkspaceTests.swift` → `MobileRemoteWorkTests.swift` |
| Old `Task*` `typealias` shims | — | deleted (never added) | Zero deprecated aliases; all callers live inside this repository |

**Migration-only pieces:** none. `swift/Package.swift`, `swift/project.yml`, and
`swift/ios.yml` all discover Swift sources by directory (`path: LoopflowMobile`,
`path: LoopflowiOS`, `path: LoopflowTests`, `path: LoopflowiOSTests`), and
`scripts/test_ios.py` regenerates `swift/LoopflowMobile.xcodeproj` via `xcodegen`.
Use `git mv` for every renamed file so Git history follows.

## Source of truth & affected surfaces

Canonical declarations live in `swift/LoopflowMobile/` (shared macOS/iOS logic) and
`swift/LoopflowiOS/` (iOS views). Every consumer across the repository (35 files
verified by `rg`):

- **`swift/LoopflowMobile/` (9 files):**
  - `MobileTaskList.swift` → `MobileWorkList.swift`: `MobileWorkRow`, `MobileWork` (moved here from `MobileTaskCreation.swift` — uses only `Foundation` and `Loopflow`), `MobileWorkTree`, `PendingChanges.apply(to:readAt:)`.
  - `RemoteTaskObservation.swift` → `RemoteWorkObservation.swift`: `RemoteWorkObservation` (joins `work.ls` + `machines.state` into `Reading<MobileWorkTree>`).
  - `TaskFilesTree.swift` → `WorkFilesTree.swift`: `WorkFilesTree` (model for `WorkFilesTreeView`).
  - `MobileTaskCreation.swift`: drop `MobileTask` definition (now in `MobileWorkList.swift`); update `submit(defaultAgent:finish:)` to `(MobileWork?) -> Void`.
  - `MobileAgents.swift`: extensions on `MobileWorkRow` and `[MobileWorkRow]`.
  - `MobilePanelDeck.swift`: `public private(set) var work: MobileWork?`, `public func select(_ work: MobileWork)`.
  - `MobileSubmissions.swift`: `Answer.created(MobileWork)`, `live: [WorkId: MobileWorkRow]`, `observed(_ rows: [WorkId: MobileWorkRow])`.
  - `RemoteMobileClient.swift`: `observeWork(deliver:) -> RemoteWorkObservation`, `work(id:) -> MobileWork`, `primarySession(of:)` placement type `MobileWorkRow.Placement` / `MobileWorkRow`.
  - `TerminalLink.swift`: `let work: MobileWork`, `init(client:work:target:timing:)`.
- **`swift/LoopflowTests/` (6 files):**
  - `MobileAgentsTests.swift`, `MobilePanelDeckTests.swift`, `MobileReadyTests.swift`, `PendingChangesTests.swift` (`RemoteWorkObservation`), `WorkScopesTests.swift`
  - `MobileRemoteTaskWorkspaceTests.swift` → `MobileRemoteWorkTests.swift` (struct + file rename; calls `client.work(id:)`, `client.observeWork`, `WorkFilesTree`, and `TerminalLink(client:work:target:)`).
- **`swift/LoopflowiOS/` (13 files):**
  - `TaskListView.swift` → `WorkListView.swift`: `WorkFeed` (internal `private var works: Reading<MobileWorkTree>`, `private var observation: RemoteWorkObservation?`, `client.observeWork`, `complete(_ work: MobileWorkRow, ...)`, `extension MobileWorkRow`), `WorkListView` (`open: (MobileWork) -> Void`, `grouped(_ rows: [MobileWorkRow])`, `link(_ row: MobileWorkRow)`).
  - `TaskWorkspaceView.swift` → `WorkPanelsView.swift`: `WorkPanelsView` (`feed: WorkFeed`, `work: MobileWork`, `openWork: (MobileWork) -> Void`, `private var workID: WorkId { WorkId(work.id) }` to resolve the collision with the existing `private var work: WorkId` accessor, `@State private var files: WorkFilesTree`); internal child views renamed in place to `WorkSessionPicker`, `WorkChangesView`, `WorkFileView`, `WorkDiffView` taking `let work: MobileWork`.
  - `TaskFilesTreeView.swift` → `WorkFilesTreeView.swift`: `WorkFilesTreeView` (`let tree: WorkFilesTree`).
  - `AgentsGrid.swift`, `MachineConnectionView.swift`, `MissingCheckoutReconnect.swift`, `MobileDeckView.swift`, `MobileNewTaskView.swift`, `MobileReadyView.swift`, `MobileReviewView.swift`, `SessionChatContainerView.swift` (`SessionFileReferenceView` takes `let work: MobileWork`), `TerminalView.swift` (`MobileTerminal.open(_:client:work:)`), `README.md` (line 18: `MobileRemoteWorkTests`).
- **`swift/LoopflowiOSTests/` (6 files):**
  - `TaskFeedTests.swift` → `WorkFeedTests.swift`, `TaskActionsTests.swift` → `WorkActionsTests.swift`
  - `MachineThemeTests.swift` (`WorkFileView`, `WorkDiffView`), `MobileTaskCreationTests.swift`, `SessionChatTests.swift` (`WorkPanelsView`, `WorkSessionPicker`), `SessionTerminalTests.swift`.
- **`docs/` (1 file):**
  - `docs/view-ontology.md`: `WorkFeed` mentions at lines ~254 and ~272; file-table rows for `WorkFilesTreeView.swift`, `WorkListView.swift`, `WorkPanelsView.swift` moved after `TerminalView.swift` to preserve alphabetical order in the `swift/LoopflowiOS/` table.

**Local identifiers & doc comments:**
- Rename parameters/properties whose type is one of the renamed types (`task: MobileTask` → `work: MobileWork`, `deck.task` → `deck.work`, `TaskFeed.tasks` → `WorkFeed.works`).
- Keep `task` where it refers to Swift concurrency (`Task {}`), a wire DTO field (`taskId`, `receipt.task`), or an unrenamed `Task*` type (`TaskCheckout`, `TaskNotStarted`, `TaskSession`, `MobileTaskSubmission`).
- Update doc comments on the renamed types from "Task" to "Work" (e.g. `WorkFeed`, `MobileWork`, `RemoteWorkObservation`, `WorkFilesTree`, `WorkPanelsView`, `WorkFilesTreeView`, `WorkChangesView`, `WorkFileView`, `WorkSessionPicker`, `WorkActionsTests`).

**Absent/error states & runtime keys:** unchanged. All `Reading`, `Loaded`, `FailureText`, offline cached tree, `PendingChanges`, accessibility identifiers (`"task-agents"`, `"task-metadata-menu"`, `"task-actions-refusal"`, etc.), notice keys (`"tasks"`, `"task-sessions-..."`), and perf keys (`"tasks_saved"`, `"tasks_current"`) keep exact current semantics and strings.

## Boundaries & security

- Zero runtime, latency, scale, persistence, auth, Tailscale, or outbound-data changes.
- No `lf security-review` needed.
- Verified collision checks:
  - `LoopflowTests/WorkFixtureTransport.swift` declares a `private typealias WorkFeed` in the macOS test target; it is file-private in a separate module so it cannot collide with `LoopflowiOS.WorkFeed`.
  - `LoopflowMac/Work/WorkChangesView.swift` declares `internal struct WorkChangesView`; `LoopflowiOS` and `LoopflowiOSTests` never import `LoopflowMac`, and `LoopflowTests` never imports `LoopflowiOS`, so `LoopflowiOS.WorkChangesView` cannot collide.
  - No `MobileWorkRow`, `MobileWork`, `RemoteWorkObservation`, `observeWork`, `WorkFilesTree`, `WorkListView`, `WorkPanelsView`, `WorkFilesTreeView`, `WorkFileView`, `WorkDiffView`, or `WorkSessionPicker` symbol exists anywhere in `swift/` today.

## Visual Intent

This change edits files under `swift/LoopflowiOS/` and runs on the `mobile` flow, with **zero visual, layout, token, or chrome changes** — rendered pixels are strictly invariant:

- **Chrome budget:** unchanged. `MobileDeckView` keeps the existing `DeckTabBar` (`Waiting · Work` on Home; `Work · Chat · Companion` inside Work), scrollable `ModeStrip` above tabs in Companion, single inline navigation bar on `WorkListView`, and single `HitTarget.touch` panel header on `WorkPanelsView`. No chrome added, folded, or removed.
- **Hierarchy:** unchanged. `WorkListView` keeps `AgentsGrid` above repository/Work rows with existing `Typography` scale (`textStrong` / `text` / `meta`), `RowChrome` / `TaskRow` layout, and `WorkPanelsView` keeps full-bleed Chat and Companion panels.
- **Surfaces and themes:** unchanged. Continues composing strictly from `LoopflowDesign` primitives (`StateView`, `BorderedSurface`, `ModeStrip`, `DeckTabBar`, `AgentsHeading`, `StatusDot`, `MetaLine`, `MetaText`, `CodeSurface`, `DiffSurface`, `InlineCallout`, `.ground(.stage)` / `.listRowGround()`) across all 24 themes. `DesignDisciplineTests` and `DesignRatchetTests` baselines remain unchanged.
- **Visual verification:** because zero view markup, tokens, copy, or layout metrics change, `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'` plus full `uv run python scripts/test_ios.py` prove behavioral and token invariance; during Mobile QA, capture Simulator screenshots with `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/WorkFeedTests` and inspect affected PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` if required before publishing.

## What goes

- **Deleted / moved via `git mv`:**
  - `swift/LoopflowMobile/MobileTaskList.swift` → `swift/LoopflowMobile/MobileWorkList.swift`
  - `swift/LoopflowMobile/RemoteTaskObservation.swift` → `swift/LoopflowMobile/RemoteWorkObservation.swift`
  - `swift/LoopflowMobile/TaskFilesTree.swift` → `swift/LoopflowMobile/WorkFilesTree.swift`
  - `swift/LoopflowiOS/TaskListView.swift` → `swift/LoopflowiOS/WorkListView.swift`
  - `swift/LoopflowiOS/TaskWorkspaceView.swift` → `swift/LoopflowiOS/WorkPanelsView.swift`
  - `swift/LoopflowiOS/TaskFilesTreeView.swift` → `swift/LoopflowiOS/WorkFilesTreeView.swift`
  - `swift/LoopflowTests/MobileRemoteTaskWorkspaceTests.swift` → `swift/LoopflowTests/MobileRemoteWorkTests.swift`
  - `swift/LoopflowiOSTests/TaskFeedTests.swift` → `swift/LoopflowiOSTests/WorkFeedTests.swift`
  - `swift/LoopflowiOSTests/TaskActionsTests.swift` → `swift/LoopflowiOSTests/WorkActionsTests.swift`
- **Explicit exclusions (stay untouched in this PR):**
  - `swift/LoopflowTests/TaskWorkspaceFixture.swift` — verified to be a Desktop JSON snapshot fixture (`placingTaskWorktrees(in:at:)`), unrelated to Mobile.
  - Creation family: `MobileTaskCreation`, `MobileTaskDraft`, `MobileTaskSubmission`, `MobileTaskCreationClient`, `MobileTaskCreation.swift`, `MobileNewTaskView.swift`, `MobileTaskCreationTests.swift` (follow-up Task; ties to wire `TaskCreated`).
  - Checkout lookup helpers: `TaskCheckout`, `TaskNotStarted` (`LoopflowMobile/TaskCheckout.swift` — pairs with the `WorkId` boundary cleanup).
  - Shared `Loopflow` / wire DTO types & fields: `TaskRow`, `TaskRowStatus`, `TaskChildPolicy`, `TaskCreated`, `taskId`, `receipt.task`.
  - Runtime strings: accessibility identifiers (`task-agents`, `task-metadata-menu`, `task-actions-refusal`, etc.), notice keys (`"tasks"`), perf keys (`"tasks_saved"`, `"tasks_current"`), and `MobileWork.id: String` (changing it to `WorkId` belongs with the wider `LoopflowMobile` `WorkId` boundary migration).

## Passes

Land as one coherent PR in 3 ordered verification passes:

1. **`LoopflowMobile` + macOS tests (highest-risk cross-module API boundary):**
   `git mv MobileTaskList.swift MobileWorkList.swift`, `RemoteTaskObservation.swift RemoteWorkObservation.swift`, `TaskFilesTree.swift WorkFilesTree.swift`, and `MobileRemoteTaskWorkspaceTests.swift MobileRemoteWorkTests.swift`. Move `MobileWork` into `MobileWorkList.swift`, rename `MobileTaskRow`→`MobileWorkRow`, `MobileTask`→`MobileWork`, `RemoteTaskObservation`→`RemoteWorkObservation`, `RemoteMobileClient.observeTasks`→`observeWork`, `RemoteMobileClient.task(id:)`→`work(id:)`, `TaskFilesTree`→`WorkFilesTree`, `MobilePanelDeck.task`→`.work`, and `TerminalLink.init(client:work:target:timing:)`. Update all 9 `LoopflowMobile` files and 6 `LoopflowTests` files. Run `scripts/test_desktop.sh --filter 'MobilePanelDeckTests|MobileAgentsTests|PendingChangesTests|WorkScopesTests|MobileReadyTests|MobileRemoteWorkTests|DesignDisciplineTests|DesignRatchetTests'`.
2. **`LoopflowiOS` + iOS tests:**
   `git mv` the 3 `LoopflowiOS` view files and 2 `LoopflowiOSTests` files. Rename `TaskFeed`→`WorkFeed`, `TaskListView`→`WorkListView`, `TaskWorkspaceView`→`WorkPanelsView` (with `workID: WorkId`), `TaskChangesView`→`WorkChangesView`, `TaskFileView`→`WorkFileView`, `TaskDiffView`→`WorkDiffView`, `TaskSessionPicker`→`WorkSessionPicker`, `TaskFilesTreeView`→`WorkFilesTreeView`, `WorkFeedTests`, and `WorkActionsTests`. Update all 12 `LoopflowiOS` Swift files and 6 `LoopflowiOSTests` files. Run `uv run python scripts/test_ios.py`.
3. **Docs + stale-name sweep:**
   Docs updated in `write-docs` (`docs/view-ontology.md`, `swift/LoopflowiOS/README.md`). After code renames, run the stale-name `rg` check and `uv run python scripts/check_repo_rules.py` / `uv run python scripts/check_swift_multiplatform_boundaries.py`.

## Edited docs

- `docs/view-ontology.md` — renamed `TaskFeed` / `TaskFeed.tree` to `WorkFeed` / `WorkFeed.tree` and updated the `swift/LoopflowiOS/` table rows to `WorkFilesTreeView.swift`, `WorkListView.swift`, and `WorkPanelsView.swift` (in alphabetical order).
- `swift/LoopflowiOS/README.md` — renamed `MobileRemoteTaskWorkspaceTests` to `MobileRemoteWorkTests`.

## Deferred findings

Recorded during `concept-review` for `ship-review` disposition (separate outcomes, not blocking this mechanical rename):

- **`MobileWork.id: String` and the `LoopflowMobile` `WorkId` boundary** *(separate outcome, medium cost)*: `MobileWorkRow.id` is `WorkId`, while `MobileWork.id`, `RemoteMobileClient.file(task:)`/`checkout(task:)`/`shell(task:)`/`terminalReplies(for:)`, `WorkFilesTree.issue`, `SessionChats.stream(for:task:)`, `MobileAgents.agentJumpTarget(active:)`, and `RegistryQuery.workDetail(_:)`/`workProof(work:)` still pass raw `String`. That forces repeated `WorkId(work.id)` wrapping (including `WorkPanelsView.workID`) and `row.id.rawValue` unwrapping. Changing `MobileWork.id` alone only shifts the friction to `.rawValue` unwraps; convert the `LoopflowMobile` + `RegistryQuery` ID boundary to `WorkId` in one dedicated pass.
- **Mobile creation cluster** *(separate outcome, medium cost)*: `MobileTaskCreation`, `MobileTaskDraft`, `MobileTaskSubmission`, `MobileTaskCreationClient`, `MobileNewTaskView`, and `MobileTaskCreationTests` still use `Task` naming (tied to wire `TaskCreated` / `receipt.task`).
- **Checkout lookup cluster** *(separate outcome, small cost)*: `TaskCheckout` and `TaskNotStarted` (`LoopflowMobile/TaskCheckout.swift`) use both retired `Task` and retired `Checkout` nouns (`docs/view-ontology.md` uses `Workspace`), though `TaskCheckout` keeps a distinct RPC role from `MobileWorkRow.workspace` (distinguishing unreachable owner from "reachable, no Workspace yet"). Best renamed alongside the `WorkId` boundary pass.
- **Shared `Loopflow` row adapter** *(separate outcome, small–medium cost)*: `TaskRow` and `TaskRowStatus` (`swift/Loopflow/Design/TaskRow.swift`) render repositories, parents, and leaf Work on Mobile and are referenced by `OffscreenSnapshotHarnessTests`, `WorkPaletteTests`, and `swift/README.md`.
- **Retired `Ready` names in `MobileReadyFeed` / `MobileReadyView`** *(separate outcome, small–medium cost)*: UI chrome uses `Waiting` per `docs/view-ontology.md`, while the internal feed and view types still use `Ready`.
- **Note (deliberate constraint):** Runtime accessibility identifiers (`"task-agents"`, `"task-metadata-menu"`, `"task-actions-refusal"`), notice keys (`"tasks"`), and Perf signpost keys (`"tasks_saved"`, `"tasks_current"`) stay unchanged so telemetry and UI test selectors remain invariant.
