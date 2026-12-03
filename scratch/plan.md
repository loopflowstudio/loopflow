# LOO-1227: Remove unused `ServedRead` and `ServedWrite` mirrors from Swift

## Outcome

Desktop, iOS, and `LoopflowMobile` keep the exact same runtime behavior while `swift/Loopflow` drops every server operation no app sends: 26 `ServedRead`/`ServedWrite` cases (8 reads, 18 writes), 4 `ServerOperation` cases, and their dead encoders, helpers, DTOs and Swift protocol test cases. `ServerProtocolTests` holds Swift to the Rust wire contract for every operation Swift actually encodes without requiring Swift to mirror server operations Desktop and iOS never call.

## Source of truth

`loopflow-server` (`Read`, `Write`, and `ServerOperation` in Rust, described by `tests/fixtures/dto/server_schema.json` from `lf server describe --json`) stays the complete server catalog. Swift (`swift/Loopflow/Services/RegistryQuery.swift` and `swift/Loopflow/Services/ServerProtocol.swift`) carries only the operations Desktop or iOS send. The rule covers all three enums (`ServedRead`, `ServedWrite`, `ServerOperation`), not two type names.

## Verification of candidate cases

Checking all 47 `ServedRead` and 60 `ServedWrite` cases across `swift/Loopflow`, `swift/LoopflowMac`, `swift/LoopflowiOS`, and `swift/LoopflowMobile` (including transitive calls through `RegistryQuery` methods) yields two adjustments to the brief's candidate list:

- **Kept (2 from brief's list have active Desktop callers):**
  - `ServedWrite.waveCreate` (`wave.create`): called by `RegistryQuery.addWave` (`swift/Loopflow/Services/RegistryQuery.swift:983`) ← `WorkModel.addWave` (`swift/LoopflowMac/WorkModel.swift:2033`) ← `swift/LoopflowMac/Views/WavesView.swift:438`, `swift/LoopflowMac/Views/WorkNavigator.swift:468`.
  - `ServedWrite.skillRun` (`skill.run`): called by `RegistryQuery.runSkill` (`swift/Loopflow/Services/RegistryQuery.swift:1106`) ← `DiffReviewState.writeTour` (`swift/LoopflowMac/DiffReviewState.swift:512`).
- **Added to removal (2 verified-unused `ServedRead` cases + 1 dead helper):** *(choice made for review; alternative was leaving them because they were not named in the brief)*
  - `ServedRead.planBoard` (`plan.board`): zero non-test callers; only referenced in `swift/LoopflowTests/DTOFixtureTests.swift:96`. Its Swift DTOs (`PlanBoard`, `PlanBoardTask`, `BoardPr` in `swift/Loopflow/Models/ScreenReads.swift:4-42`) have zero callers outside `DTOFixtureTests.swift`.
  - `ServedRead.sessionCard` (`session.card`): zero non-test callers; only referenced in `swift/LoopflowTests/DTOFixtureTests.swift:100`.
  - `RegistryQuery.runTask` (`swift/Loopflow/Services/RegistryQuery.swift:1112-1114`): zero callers anywhere in `swift/`; Desktop (`WorkModel.swift:2611`) and iOS (`TaskWorkspaceView.swift:204`) send `ServedWrite.taskRun` directly via `PendingChanges`. Keep `ServedWrite.taskRun`.
- **Added to removal after concept review (4 `ServerOperation` cases):** *(choice made for review; alternative was keeping them and wording the rule as "ServedRead and ServedWrite only", passed over because the rule would then be about type names and false the day it lands)* `sessionStart`, `sessionSteers`, `serverDiagnostics`, `sessionBoundary` (`swift/Loopflow/Services/ServerProtocol.swift:224-331`). Re-checked at realign: no reference outside `swift/LoopflowTests`, and `origin/main` has no new `swift/` commits since base. The earlier "outside `ServedRead`/`ServedWrite` scope" exclusion came from the Task title, not a product reason.
- **`SessionCard` DTO goes too:** both remaining users (`DesktopPerformanceTests.swift:1513`, `DesktopNativeSessionFixture.swift:57`) read only `.session`; each decodes a private `{ session: SessionRecord }` struct instead. Rust's test keeps `session_card.json` honest.

## Key risk resolved: `everyFixtureIsMirrored`

`ServerProtocolTests/everyFixtureIsMirrored` (`swift/LoopflowTests/ServerProtocolTests.swift:535-553`) scans every JSON file in `rust/loopflow-execution/tests/fixtures/dto/server/` and requires every `ClientMessage` fixture (except a 3-entry hardcoded allowlist) to be encoded in `ServerProtocolTests.swift`. Deleting the unused Swift cases while keeping the shared Rust fixtures will fail this test unless its contract matches the new rule.

**Choice made for review:** Rename the test to say what it checks (e.g. `everyFixtureSwiftSendsIsEncodedHere`, with a matching doc comment) and replace the hardcoded fixture allowlist in `everyFixtureIsMirrored` with a source-derived set of operation kinds Swift encodes (`TaggedFields("...")` in `RegistryQuery.swift` + `ServerProtocol.swift`, plus `box.encode("...", forKey: .kind)` in `ServerProtocol.swift`), computed by one private helper shared with `everyEncodedOperationIsTheDescribedOperation`, which already extracts the same set — not a second pair of regexes. Simulated at concept review against all 106 fixtures: 39 client fixtures stay required, 24 are skipped, and today's named skips (`mobile_status_request`, `configure_remote`) fall out of the rule. For each `ClientMessage` fixture:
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
  - Add brief doc comments on `ServedRead` and `ServedWrite` stating Swift carries only the server operations Desktop or iOS send. Don't restate "what argv prints" as the definition of an operation in the new sentence.
- **`swift/Loopflow/Services/ServerProtocol.swift`**
  - Remove `ServerOperation.sessionStart`, `sessionSteers`, `serverDiagnostics`, `sessionBoundary` and their encoder arms; same doc-comment rule on `ServerOperation`.
- **`swift/Loopflow/Models/ScreenReads.swift`**
  - Remove unused `PlanBoard`, `PlanBoardTask`, `BoardPr` (`L4-42`) and `SessionCard` (`L104-127`). Keep `TaskDetail` and `TaskChecks`.
- **`swift/LoopflowTests/DesktopPerformanceTests.swift`, `DesktopNativeSessionFixture.swift`**
  - Decode `lf session card --json` through a private struct holding `session: SessionRecord`.
- **`swift/LoopflowTests/ServerProtocolTests.swift`**
  - Remove the deleted cases from `coreLoopWritesShareTheRustWriteContract` (keep `task_run`, `task_auto_on`, `task_auto_off`, `task_steer`, `task_pause`, `task_unpause`, `task_interrupt`, `session_status`, `skill_run`, `skill_list`/`skill_entries`, and kept response assertions; remove assertions for `task_report`, `session_steer`, `wave_plan_connect`, `wave_plan_reteam`, `repo_release`, `checkout_*`, `graph_run`, `pr_*`, `repo_ci`).
  - Replace `aWaitEndsAfterTheReadingThatReachedIt` (`L457-462`) with an assertion on `ServerMessage.ended` (`ended.json`) without encoding `.taskWait`.
  - Drop the encode half of `commandTraceAndHeldTerminalShareRustFixtures`, `hookBoundarySharesTheRustServerContract`, `sessionSteersUsesTheSharedRequest`, `serverDiagnosticsSharesTheRustContract`; keep their response decodes.
  - Rename and update `everyFixtureIsMirrored` (`L535-553`) as above.
- **`swift/LoopflowTests/DTOFixtureTests.swift`**
  - Remove `PlanBoard` and `SessionCard` decode/rejection checks (`L27-34`, `L78-90`) and the `.planBoard` and `.sessionCard` cases from `screenReadOperationsKeepCliAndWireNames` (`L96-101`), keeping `TaskDetail` checks.
- **Docs:** the enum doc comments plus `rust/loopflow/src/server/README.md` (updated in place: removed the claims that `ServerProtocol.swift` mirrors every wire operation and that every screen read has a Swift DTO mirror). `AGENTS.md` and `swift/README.md` don't imply full mirroring (AGENTS.md's DTO section is about defaults; the README says every served operation crosses one protocol), so they stay unchanged.

## Affected surfaces and consumers

- `Loopflow` library (`swift/Loopflow/`)
- `LoopflowMac` (`swift/LoopflowMac/`) — verified no broken callers (`waveCreate` and `skillRun` kept)
- `LoopflowMobile` & `LoopflowiOS` (`swift/LoopflowMobile/`, `swift/LoopflowiOS/`) — verified no references to removed cases
- `LoopflowTests` (`swift/LoopflowTests/`) — `ServerProtocolTests` and `DTOFixtureTests` updated

## Exclusions

- Rust `loopflow-server`, `Read`, `Write`, `tests/fixtures/dto/server_schema.json`, and `rust/loopflow-execution/tests/fixtures/dto/server/*.json` remain untouched.
- `tests/fixtures/dto/plan_board.json` remains untouched (still tested by Rust `rust/loopflow/src/lf/commands/screens.rs`).
- Answer fixtures for operations Swift no longer sends (`pr_published`, `checkout_committed`, …) stay decoded as bare envelopes; harmless, and avoids a second skip rule.
- The argv half of each served operation stays (see Deferred findings).

## Passes

**Single pass (next):** Apply all Swift removals, test updates (`ServerProtocolTests`, `DTOFixtureTests`, the two `SessionCard` fixtures), and doc comments together, then build and run the headless Swift test suite for the affected test suites (plus full Swift build to verify `Loopflow`, `LoopflowMac`, and `LoopflowMobile` compile cleanly).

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
- The `ServedRead`, `ServedWrite` and `ServerOperation` doc comments and `rust/loopflow/src/server/README.md` state the rule; `AGENTS.md` and `swift/README.md` are unchanged.
- `git diff rust/ ':!rust/loopflow/src/server/README.md' tests/` is empty.

## Review targets

The next concept review passes when:

1. `grep -rn` for each of the 30 removed cases (26 served + `sessionStart`, `sessionSteers`, `serverDiagnostics`, `sessionBoundary`), `runTask`, `prArgv`, `PlanBoard`, `BoardPr` and `SessionCard` in `swift/` finds nothing outside fixture JSON names.
2. Every remaining case of the three enums has a non-test caller in `swift/Loopflow`, `LoopflowMac`, `LoopflowiOS` or `LoopflowMobile`.
3. The fixture test's name and doc comment say it checks fixtures Swift sends; its encoded-kind set comes from the same helper as `everyEncodedOperationIsTheDescribedOperation`; it has no hardcoded fixture-name list.
4. The rule appears once per enum as a doc comment and in `rust/loopflow/src/server/README.md`, and nowhere in `AGENTS.md` or `swift/README.md`.
5. The acceptance check above passes headless and `git diff dc202b50b7 -- rust/ ':!rust/loopflow/src/server/README.md' tests/` is empty.

## Deferred findings

- **Served operations are written twice (wire + argv).** No shipped app runs the argv spelling; ~330 `RegistryQuery { args, _ in … }` test stubs and `DiffScrollMeasurement` use it. Separate outcome after this lands: tests stub `serve`/`write` by operation; delete `argv`, the argv-derived cwd/input fallback and the default closures; `screenReadOperationsKeepCliAndWireNames` loses its CLI half. Keep `RegistryRunner` for execution launches and the direct `run(` calls; `DiffScrollMeasurement` names its own command. Needs a Task (concept review question 2, recommended 2a).
- **Fixture test only checks the name string appears in the test file.** Pre-existing weakness; this change doesn't widen it.
