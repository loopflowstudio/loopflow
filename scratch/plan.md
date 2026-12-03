# LOO-1227: Remove unused `ServedRead` and `ServedWrite` mirrors from Swift

## Outcome

Desktop, iOS, and `LoopflowMobile` keep the exact same runtime behavior while `swift/Loopflow` drops 26 unused `ServedRead` and `ServedWrite` protocol cases (8 reads, 18 writes), their dead encoders/helpers/DTOs, and their Swift protocol test cases. `ServerProtocolTests` enforces wire-contract fidelity for every operation Swift actually encodes without requiring Swift to mirror server operations Desktop and iOS never call.

## Source of truth

`loopflow-server` (`Read`, `Write`, and `ServerOperation` in Rust, described by `tests/fixtures/dto/server_schema.json` from `lf server describe --json`) stays the complete server catalog. Swift (`swift/Loopflow/Services/RegistryQuery.swift` and `swift/Loopflow/Services/ServerProtocol.swift`) mirrors only the subset Desktop or iOS invoke.

## Verification of candidate cases

Checking all 47 `ServedRead` and 60 `ServedWrite` cases across `swift/Loopflow`, `swift/LoopflowMac`, `swift/LoopflowiOS`, and `swift/LoopflowMobile` (including transitive calls through `RegistryQuery` methods) yields two adjustments to the brief's candidate list:

- **Kept (2 from brief's list have active Desktop callers):**
  - `ServedWrite.waveCreate` (`wave.create`): called by `RegistryQuery.addWave` (`swift/Loopflow/Services/RegistryQuery.swift:983`) ← `WorkModel.addWave` (`swift/LoopflowMac/WorkModel.swift:2033`) ← `swift/LoopflowMac/Views/WavesView.swift:438`, `swift/LoopflowMac/Views/WorkNavigator.swift:468`.
  - `ServedWrite.skillRun` (`skill.run`): called by `RegistryQuery.runSkill` (`swift/Loopflow/Services/RegistryQuery.swift:1106`) ← `DiffReviewState.writeTour` (`swift/LoopflowMac/DiffReviewState.swift:512`).
- **Added to removal (2 verified-unused `ServedRead` cases + 1 dead helper):** *(choice made for review; alternative was leaving them because they were not named in the brief)*
  - `ServedRead.planBoard` (`plan.board`): zero non-test callers; only referenced in `swift/LoopflowTests/DTOFixtureTests.swift:96`. Its Swift DTOs (`PlanBoard`, `PlanBoardTask`, `BoardPr` in `swift/Loopflow/Models/ScreenReads.swift:4-42`) have zero callers outside `DTOFixtureTests.swift`.
  - `ServedRead.sessionCard` (`session.card`): zero non-test callers; only referenced in `swift/LoopflowTests/DTOFixtureTests.swift:100`. Keep the `SessionCard` DTO in `swift/Loopflow/Models/ScreenReads.swift:104-127`, because `swift/LoopflowTests/DesktopPerformanceTests.swift:1513` and `swift/LoopflowTests/DesktopNativeSessionFixture.swift:57` decode `lf session card <id> --json` CLI output with it.
  - `RegistryQuery.runTask` (`swift/Loopflow/Services/RegistryQuery.swift:1112-1114`): zero callers anywhere in `swift/`; Desktop (`WorkModel.swift:2611`) and iOS (`TaskWorkspaceView.swift:204`) send `ServedWrite.taskRun` directly via `PendingChanges`. Keep `ServedWrite.taskRun`.

## Key risk resolved: `everyFixtureIsMirrored`

`ServerProtocolTests/everyFixtureIsMirrored` (`swift/LoopflowTests/ServerProtocolTests.swift:535-553`) scans every JSON file in `rust/loopflow-execution/tests/fixtures/dto/server/` and requires every `ClientMessage` fixture (except a 3-entry hardcoded allowlist) to be encoded in `ServerProtocolTests.swift`. Deleting the unused Swift cases while keeping the shared Rust fixtures will fail this test unless its contract matches the new rule.

**Choice made for review:** Replace the hardcoded fixture allowlist in `everyFixtureIsMirrored` with a source-derived set of operation kinds Swift encodes (`TaggedFields("...")` in `RegistryQuery.swift` + `ServerProtocol.swift`, plus `box.encode("...", forKey: .kind)` in `ServerProtocol.swift`). For each `ClientMessage` fixture:
- Skip cross-machine fixtures with non-null `sender` (`machine_request.json`; Swift always encodes `sender: nil`).
- If `operation.kind` is present and not in Swift's encoded kinds, skip it (Swift has no encoder for it to drift from).
- Otherwise (all 39 client fixtures Swift still encodes, including `hello`, `status_request`, `checkpoint`, `cancel`, `ticket`, `attach_ticket`, `skill_run`, `skill_list`, `task_run`, `memory_*`, etc.), keep asserting `ServerProtocolTests.swift` encodes the fixture.
- For all server-to-client fixtures (responses, readings, events, errors, `ended.json`), keep asserting `try message(name)` decodes without error.

*Passed over:* Extending the hardcoded skip list with 21 more fixture names, which would drift every time Rust adds a server-only operation fixture.

## What goes

- **`swift/Loopflow/Services/RegistryQuery.swift`**
  - Remove 8 `ServedRead` cases (declaration, `argv`, and `tagged` arms): `graphRunGet`, `planBoard`, `prChecks`, `prReviews`, `repoCi`, `sessionCard`, `taskRuns`, `taskWait`.
  - Remove 18 `ServedWrite` cases (declaration, `argv`, and `tagged` arms): `checkoutCommit`, `checkoutCreate`, `checkoutSync`, `graphRun`, `prAbandon`, `prArm`, `prLand`, `prOpen`, `prPublish`, `prReconcile`, `prRequestReview`, `prSubmit`, `repoRelease`, `sessionMove`, `sessionSteer`, `taskReport`, `wavePlanConnect`, `wavePlanReteam`.
  - Remove dead `ServedWrite` helpers: `prArgv` property (`L556-582`), `static func prArgv` (`L590-596`), and `static func flags` (`L585-587`, inlining `(run ? ["--run"] : [])` into `.taskUnpause` at `L466`).
  - Remove dead `RegistryQuery.runTask` (`L1112-1114`).
  - Add brief doc comments on `ServedRead` and `ServedWrite` stating Swift mirrors only the server operations Desktop or iOS invoke.
- **`swift/Loopflow/Models/ScreenReads.swift`**
  - Remove unused `PlanBoard`, `PlanBoardTask`, and `BoardPr` (`L4-42`). Keep `TaskDetail`, `TaskChecks`, and `SessionCard`.
- **`swift/LoopflowTests/ServerProtocolTests.swift`**
  - Remove the deleted cases from `coreLoopWritesShareTheRustWriteContract` (keep `task_run`, `task_auto_on`, `task_auto_off`, `task_steer`, `task_pause`, `task_unpause`, `task_interrupt`, `session_status`, `skill_run`, `skill_list`/`skill_entries`, and kept response assertions; remove assertions for `task_report`, `session_steer`, `wave_plan_connect`, `wave_plan_reteam`, `repo_release`, `checkout_*`, `graph_run`, `pr_*`, `repo_ci`).
  - Replace `aWaitEndsAfterTheReadingThatReachedIt` (`L457-462`) with an assertion on `ServerMessage.ended` (`ended.json`) without encoding `.taskWait`.
  - Update `everyFixtureIsMirrored` (`L535-553`) to check `ClientMessage` fixtures against Swift's encoded operation kinds and non-null `sender`.
- **`swift/LoopflowTests/DTOFixtureTests.swift`**
  - Remove `PlanBoard` decode/rejection checks (`L27-29`, `L83-85`) and the `.planBoard` and `.sessionCard` cases from `screenReadOperationsKeepCliAndWireNames` (`L96-97`, `L100-101`), keeping `TaskDetail` and `SessionCard` checks.
- **Docs**
  - `AGENTS.md` (DTOs section around `L260-262`): note that Swift mirrors only the server operations Desktop or iOS invoke.
  - `swift/README.md` (around `L1214`): note the same rule beside the `ServedRead`/`ServedWrite` description.

## Affected surfaces and consumers

- `Loopflow` library (`swift/Loopflow/`)
- `LoopflowMac` (`swift/LoopflowMac/`) — verified no broken callers (`waveCreate` and `skillRun` kept)
- `LoopflowMobile` & `LoopflowiOS` (`swift/LoopflowMobile/`, `swift/LoopflowiOS/`) — verified no references to removed cases
- `LoopflowTests` (`swift/LoopflowTests/`) — `ServerProtocolTests` and `DTOFixtureTests` updated

## Exclusions

- Rust `loopflow-server`, `Read`, `Write`, `tests/fixtures/dto/server_schema.json`, and `rust/loopflow-execution/tests/fixtures/dto/server/*.json` remain untouched.
- `tests/fixtures/dto/plan_board.json` remains untouched (still tested by Rust `rust/loopflow/src/lf/commands/screens.rs`).
- `ServerOperation.sessionBoundary` in `swift/Loopflow/Services/ServerProtocol.swift:238` is left untouched (outside `ServedRead`/`ServedWrite` scope).
- `SessionCard` DTO in `swift/Loopflow/Models/ScreenReads.swift:104` is kept (decoded by Swift performance tests).

## Passes

**Single pass:** Apply all Swift removals, test updates (`ServerProtocolTests` + `DTOFixtureTests`), and documentation notes together, then build and run the headless Swift test suite for the affected test suites (plus full Swift build to verify `Loopflow`, `LoopflowMac`, and `LoopflowMobile` compile cleanly).

## Acceptance check & demo

Run headless:

```bash
scripts/test_desktop.sh --filter "ServerProtocolTests|DTOFixtureTests|RegistryQueryTests"
```

Expected result:
- `Loopflow`, `LoopflowMac`, `LoopflowMobile`, and `LoopflowTests` compile with zero errors.
- `ServerProtocolTests/everyEncodedOperationIsTheDescribedOperation` passes for every remaining Swift operation.
- `ServerProtocolTests/everyFixtureIsMirrored` passes (checking all 39 Swift-encoded client fixtures and all server response fixtures, skipping server-only client fixtures automatically).
- `DTOFixtureTests` and `RegistryQueryTests` pass.

## Done when

- None of the 26 unused `ServedRead` (8) / `ServedWrite` (18) cases, dead `prArgv`/`flags`/`runTask` helpers, or dead `PlanBoard` DTO types exist in `swift/`.
- `ServedWrite.waveCreate` and `ServedWrite.skillRun` still compile and back Desktop wave creation and tour generation.
- `scripts/test_desktop.sh --filter "ServerProtocolTests|DTOFixtureTests|RegistryQueryTests"` passes headless.
- `RegistryQuery.swift`, `AGENTS.md`, and `swift/README.md` state the Swift-mirrors-only-invoked-operations rule.
- `git diff rust/ tests/` is empty.
