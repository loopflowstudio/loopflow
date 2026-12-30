# Open assumptions (b452e0)

All choices below are reversible; no irreversible decisions block implementation.

- `TaskWorkspaceView` → `WorkPanelsView`, not `WorkWorkspaceView`: "Workspace" is the branch/checkout concept, and this view is the Chat + Companion panels. Reversible.
- `RemoteTaskObservation` → `RemoteWorkObservation` (and `RemoteMobileClient.observeTasks` → `observeWork`) is included: its only production caller is `WorkFeed`, it emits `Reading<MobileWorkTree>`, and every caller/test file is already edited in this PR. Reversible.
- `TaskFilesTree` → `WorkFilesTree`, `TaskFilesTreeView` → `WorkFilesTreeView`, and the four internal views inside `WorkPanelsView.swift` (`WorkChangesView`, `WorkFileView`, `WorkDiffView`, `WorkSessionPicker`) are included: every external caller is already edited in this PR, leaving zero `Task*.swift` views in `swift/LoopflowiOS/` (only `MobileNewTaskView.swift` remains as part of the Creation cluster) and no split `Task*`/`Work*` seams inside `WorkPanelsView.swift`. Reversible.
- `MobileWork` moves from `MobileTaskCreation.swift` into `MobileWorkList.swift` beside `MobileWorkRow` and `MobileWorkTree` (zero extra imports, cleaner module cohesion). Reversible.
- `swift/LoopflowTests/TaskWorkspaceFixture.swift` is excluded: verified to be a Desktop JSON snapshot fixture (`placingTaskWorktrees(in:at:)`) with no Mobile references.
- Runtime strings (accessibility identifiers like `"task-agents"` / `"task-metadata-menu"`, notice keys like `"tasks"`, and perf keys `"tasks_saved"` / `"tasks_current"`) stay unchanged so this stays a pure type/file rename.
- Deferred to separate Tasks (recorded under `## Deferred findings` in `plan.md`): `MobileWork.id: String` → `WorkId` (alongside the wider `LoopflowMobile` ID boundary), the Creation cluster (`MobileTaskCreation*`, `MobileNewTaskView`), checkout lookup helpers (`TaskCheckout`, `TaskNotStarted`), shared `Loopflow` `TaskRow`/`TaskRowStatus`, and `MobileReadyFeed`/`MobileReadyView`.
- The two-Machine CI group now selects only MobileRemoteWorkTests. Desktop's RemoteTaskWorkspaceTests was removed in c777cc5592 and MobileRemoteWorkTests is the sole remaining withTwoMachines caller.
- SessionChatTests resolves the fixture’s Work chat on each access so forgetting a Machine can still invalidate the old stream.
