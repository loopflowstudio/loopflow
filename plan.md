# b452e0 — Rename Mobile Task* types to Work

**Indivisible change, one PR.** A pure rename: no behavior, wire, or layout changes.
After e61dd9 (#2295) the Mobile list rows, the opened-Work value, the feed, and the
two-panel view all represent repositories, parents and leaf Work alike, so "Task"
in their names is wrong. Desktop already uses `Work*` (`WorkWindowView`,
`WorkFilesView`, …).

## Renames

| Before | After | Where declared |
|---|---|---|
| `MobileTaskRow` | `MobileWorkRow` | `LoopflowMobile/MobileTaskList.swift` → `MobileWorkList.swift` |
| `MobileTask` | `MobileWork` | `LoopflowMobile/MobileTaskCreation.swift` (stays; see below) |
| `TaskFeed` | `WorkFeed` | `LoopflowiOS/TaskListView.swift` |
| `TaskListView` | `WorkListView` | `LoopflowiOS/TaskListView.swift` → `WorkListView.swift` |
| `TaskWorkspaceView` | `WorkPanelsView` | `LoopflowiOS/TaskWorkspaceView.swift` → `WorkPanelsView.swift` |
| `TaskFilesTreeView` | `WorkFilesTreeView` | `LoopflowiOS/TaskFilesTreeView.swift` → `WorkFilesTreeView.swift` |
| `RemoteMobileClient.task(id:)` | `work(id:)` | returns `MobileWork` |

`TaskWorkspaceView` becomes `WorkPanelsView`, not `WorkWorkspaceView`: Workspace is
a defined concept (branch + checkout on one Machine), and this view is the Chat and
Companion panels, which its doc comment and the ontology table already say.
`TaskFilesTreeView` is outside the brief's list but follows the same logic. It has 3
references (assumption logged in `questions.md`).

Tests follow their subjects:
- `LoopflowiOSTests/TaskFeedTests.swift` / `TaskFeedTests` → `WorkFeedTests`
- `TaskActionsTests` → `WorkActionsTests`
- `MobileRemoteTaskWorkspaceTests` → `MobileRemoteWorkTests`, also updating `swift/LoopflowiOS/README.md:18`
- `LoopflowTests/TaskWorkspaceFixture.swift`: rename it the same way if it only fixtures the renamed types.

Doc comments switch from "Task" to "Work" where they describe these types. Examples:
`TaskFeed`'s "The Machine's Tasks under one filter", `MobileTask`'s "The Task as its
phone workspace shows it", and `TaskWorkspaceView`'s "The Task's two panels".

`docs/view-ontology.md`: the `TaskFeed` mentions at lines ~254 and ~272, plus the
two file-table rows at ~416–417 (and the `TaskFilesTreeView` row).

### Local identifiers

Rename a parameter or property to `work` / `row` when its type is one of the
renamed types (`let task: MobileTask` → `let work: MobileWork`,
`MobilePanelDeck.task` → `.work`, `select(_ task:)` → `select(_ work:)`,
`TaskFeed.tasks` → `WorkFeed.work`). Known collision:
`TaskWorkspaceView.swift:55` already has `private var work: WorkId { WorkId(task.id) }`.
Rename that accessor to `workID`. Leave `task` alone where it means a Swift
`Task {}` or a real Task-creation value.

## Not renamed

These name Task *creation*. They mirror the wire's `TaskCreated`, while the UI
already says **New Work**. They are left out to keep this diff to the brief's
list, and a follow-up can rename them together with `MobileNewTaskView`.
- `MobileTaskCreation`, `MobileTaskDraft`, `MobileTaskSubmission`, `MobileTaskCreationClient`
- `MobileTaskCreation.swift` keeps its name even though `MobileWork` lives in it.
  Optionally move `MobileWork` into `MobileWorkList.swift` beside `MobileWorkRow`,
  since it is built from a row. Do it only if it falls out naturally.
- Wire DTO fields (`taskId`, `receipt.task`) and Rust types. Wire shapes don't change.
- `TaskChildPolicy` (shared `Loopflow` module, used by Desktop too).

## Delete — do not maintain

No `typealias` shims from old names to new ones, and no deprecated aliases.
Nothing outside `swift/` and `docs/` references these names, so no shims are needed.

## Constraints

- `swift/ios.yml` uses directory sources (`path: LoopflowiOS`, `path: LoopflowiOSTests`),
  so file renames need no project edits. Use `git mv` so history follows.
- `WorkFeed` already exists as a `private typealias` in
  `LoopflowTests/WorkFixtureTransport.swift`. That is a different module (macOS
  tests) and file-private, so there is no clash. Renaming that alias to
  `WorkListStream` would avoid grep confusion; it is optional.
- No `MobileWork*`, `WorkListView`, or `WorkPanelsView` exists today. Checked
  with grep: only `MobileWorkTree`, `MobileWorkTreeTests` and `MobileWorkflowView`.
- No visual change, so no screenshots are needed. It still runs on the `mobile` flow per AGENTS.md.

## Verify

```bash
# no stale names (expect only the kept creation types)
grep -rnE '\b(MobileTaskRow|MobileTask|TaskFeed|TaskListView|TaskWorkspaceView|TaskFilesTreeView)\b' swift docs
# shared logic + iOS tests build and pass
uv run python scripts/test.py --list   # pick the swift-mobile / ios suites it names
```
Expected: the grep prints nothing. `MobileTaskCreation…` doesn't match the
word-bounded `MobileTask`. The LoopflowMobile macOS tests (`MobilePanelDeckTests`,
`MobileAgentsTests`, `PendingChangesTests`, `WorkScopesTests`,
`MobileRemoteWorkTests`) and the LoopflowiOS tests (`WorkFeedTests`,
`SessionChatTests`, `SessionTerminalTests`, `WorkActionsTests`,
`MobileTaskCreationTests`, `MachineThemeTests`) build and pass unchanged.

## Slices (one commit is fine)

1. `LoopflowMobile`: `MobileTaskRow`→`MobileWorkRow`, `MobileTask`→`MobileWork`,
   `task(id:)`→`work(id:)`, file move, and the dependent `LoopflowTests`. This is
   the riskiest slice because public API crosses modules. Build the macOS tests.
2. `LoopflowiOS`: `TaskFeed`, `TaskListView`, `TaskWorkspaceView`, and
   `TaskFilesTreeView` plus file moves, and the dependent `LoopflowiOSTests` with
   their renames. Build the iOS test target.
3. `docs/view-ontology.md` and `LoopflowiOS/README.md`. Run the stale-name grep.

Size: about 45 files, all mechanical, well under 1,000 changed lines.

## Follow-up (not this PR)

- Rename the creation family (`MobileTaskCreation*`, `MobileTaskDraft`,
  `MobileTaskSubmission`, and `MobileNewTaskView`) to Work. The UI already shows
  **New Work**. Only the wire's `TaskCreated` still says Task.

- `MobileWork.id` is a `String`, while `MobileWorkRow.id` is a `WorkId`. Making
  it `WorkId` would delete the `workID` accessor and the `WorkId(task.id)`
  conversions. It is a type change, not a rename, so it stays out of this diff.
