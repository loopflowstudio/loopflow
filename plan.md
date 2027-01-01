# Count failed queued completion as Waiting (51272a)

Indivisible change, one PR: flipping `WorkExecution.status` in Rust without
adding a Desktop `WaitingItem` leaves the Waiting chip, top-bar count,
**Next Waiting**, and notifications out of sync with rollups and Mobile.

## Outcome & demo

When a queued `lf work complete` fails (PR closed without merging or settlement
error recorded) and no Run is in the way, the Work counts as **Waiting** on
every surface: Rust `WorkExecution.status == Waiting` (`status_word: "Waiting"`,
`failed: false`), Desktop Waiting chip / top-bar count & popover / Repositories
Waiting / **Next Waiting** / notifications / rollups / `WorkAgentsDrawer`,
Mobile Waiting page & detail / Work-list counts & `Waiting` status /
`AgentsGrid`, `lf ready` (text, `--json`, `-s`), and `lf work ls`.
**Completes on merge** and **Ready to complete** stay **Idle**.

**Walkthrough.** Task `LOO-12` has open PR `#1979` and an ended Run. Run
`lf work complete LOO-12` → row reads **Completes on merge** (Idle). Close
PR `#1979` on GitHub without merging and re-sync: Desktop's Waiting chip and
top-bar count increment by 1, a notification arrives (`LOO-12 …` /
`PR #1979 was closed without merging; publish again or abandon the Task`),
**Next Waiting** opens `LOO-12` focused on `.companion`, Mobile's Waiting list
and detail show the sentence, and `lf ready` prints the sentence. Running
`lf work reopen LOO-12` clears all of them.

**Headless acceptance check.**
1. `cargo test -p loopflow-execution --lib ops::machine_state::` passes with
   closed-PR and settlement-error completions reading `Waiting` /
   `Some("Waiting")` / `!failed`, and a Running Run with a closed PR reading
   `Working`.
2. `cargo test -p loopflow --test step4_single_writer_e2e` (or focused `lf ready`
   CLI test) confirms `lf ready` prints the failed completion sentence and
   `lf work ls` reports `Waiting` for a request-only failed Work.
3. `scripts/test_desktop.sh --filter 'ContractFixtureTests|WorkPortfolioTests|WorkAttentionTests|WorkDesktopNavigationTests|DesignDisciplineTests|DesignRatchetTests'`
   passes with `.completion` in `projection.waiting`, `activity.waiting == 1`,
   parent rollup `waiting == 1`, one notification on appearance (none on
   baseline), and **Next Waiting** visiting `.completion`.
4. iOS test confirms `MobileReadyDetail` renders the failed completion sentence.
5. Rendered Desktop PNGs (`Loopflow Dark`, `Loopflow Light`, `Terracotta`) and
   iOS Simulator capture of Mobile Waiting detail inspected directly.

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `WorkExecution.status` / `status_word` / `completion` | **survives** | Canonical wire fields on protocol 79; zero wire shape or schema change. |
| `waiting: Option<String>` (`project_execution`) | **survives, replaced `failed_completion`** | One value built from a person checkpoint, a blocked landing, or a failed completion (Run absent or Ended); `work_status` reads `is_some()` and the sentence is the value, ahead of `repair`. |
| Fleet membership by `completion_request` (`machine_facts`, index `work_local_completion`) | **survives** | Every queued request is local state like an open view or hold; a request-only **Ready to complete** Work now shows in `lf machine state` as Idle. Bounded: nulled on settle, reopen, abandon. |
| `QueuedCompletionStatus::{Waiting, Failed}` | **survives, misnamed** | After this change completion `waiting` means the Work is Idle and completion `failed` means the Work is Waiting with `failed: false`. Renaming the values is a protocol bump; deferred. |
| Typed wire `waits` list on `WorkExecution` | **collapsed** | Clients already derive wait reasons from `status == waiting` + existing fields (`checkpoints`, `workspaces[].landing`, now `completion`); avoids an unnecessary protocol 80 bump. |
| `WorkExecution.failedCompletion` (`CheckpointReply.swift`) | **survives** | Shared Swift accessor beside `waitingStops(on:)`: returns `completion` when `status == .waiting && completion?.status == .failed`, used by Desktop and Mobile so both agree on one guard. |
| `WaitingItem.completion(work:machine:sentence:)` + `ID.completion(machine:work:)` | **survives** | Distinct Desktop wait target alongside `.stop` and `.landing`; plugs failed completion into `collectWaiting()`, Waiting chip, top-bar popover, Repositories Waiting, portfolio `.waiting` filter, **Next Waiting**, and `AttentionNotificationService` with no parallel plumbing. |
| `WorkOutlinerTable` / `WorkDetailView` state text | **collapsed** | Existing `[statusWord, completion?.word]` composition renders `"Waiting · Completion failed"` (secondary + warning ink via `applyDetail`), matching `"Stopped · Completion failed"` without special-casing. |

One partial SQLite index for request-only Work. No wire protocol bump.

## Source of truth & affected surfaces

**Canonical rule (Rust, one place).** In `project_execution`
(`rust/loopflow-execution/src/ops/machine_state.rs:353`):

```rust
// One binding feeds both the status and the sentence.
let failed_completion = facts
    .completion
    .as_ref()
    .filter(|_| matches!(run_state, None | Some(RunState::Ended)))
    .filter(|c| c.status == QueuedCompletionStatus::Failed);
let (status, failed) = work_status(
    facts.held,
    person_checkpoint.is_some() || blocked_landing.is_some() || failed_completion.is_some(),
    run_state,
    workspaces
        .iter()
        .any(|workspace| workspace.ended_at.is_none() && workspace.ci_incident.is_some()),
);
```

In the `sentence` match, the `(false, None, None)` arm reads
`failed_completion.map(|c| c.sentence.clone()).or(repair).or(progress)`, so a
Work that is Waiting only for a failed completion always says so. Today
`repair.or(progress)` lets a landing repair sentence from another Workspace
outrank it, which would leave a Waiting row (Mobile Waiting list,
`lf ready --json`) naming no wait. Checkpoint and blocked-landing arms are
unchanged and still win when present.

- `Held` → `Stopped` (outranks all waits).
- `RunState::Running | RunState::Waiting` → `Working` (or `Waiting` only if a
  checkpoint/blocked landing also exists); starting a repair Run quiets the
  count and notification while keeping the inline warning label.
- `RunState::Failed | RunState::Interrupted` → `Stopped` (with `failed` for
  Failed); Run failure already draws attention and is more specific.
- Ended Run with a CI incident + failed completion → `Waiting` (person wait
  outranks `ci_failed`, same as checkpoints).
- `failed` stays `false`; `status_word` becomes `Some("Waiting")`.
- `QueuedCompletionStatus::Waiting` (**Completes on merge**,
  **Ready to complete**) stays `Idle`.

**Consumers.**
- **CLI `lf ready` (`rust/loopflow/src/lf/commands/machine.rs:141`, `lf/mod.rs:814`)**:
  `lf ready --json` and `lf ready -s --json` work automatically via
  `Read::MachinesState { status: Some(vec![Waiting]) }`. In `print_state`
  (`ready == true`), after checkpoints and blocked landings, print
  `  {label}{attended}: {completion.sentence}` when
  `completion.status == QueuedCompletionStatus::Failed`. Update `ready` doc
  comments in `machine.rs:69` and `lf/mod.rs:814`.
- **CLI `lf work ls` (`rust/loopflow-execution/src/ops/work.rs:339`)**: add
  `|| state.status == WorkExecutionStatus::Waiting` to the local-status filter
  so a request-only Work (no workspace, Session, Run, or checkpoint) with a
  failed completion reports `Waiting` instead of `Unstarted`. Not
  `completion.is_some()`: that would also move a never-started Work that is
  **Ready to complete** from Unstarted to Idle, in both state and section,
  which nothing here asks for.
- **Shared Swift (`swift/Loopflow/Services/CheckpointReply.swift`)**: add
  `WorkExecution.failedCompletion: QueuedCompletion?` (`guard status == .waiting,
  let completion, completion.status == .failed else { return nil }`). If a Work
  is already Waiting for a checkpoint or blocked landing while a completion is
  also failed, showing both reasons is true and avoids duplicating Rust's
  `run_state` predicate in clients.
- **Desktop (`swift/LoopflowMac/`)**:
  - `WorkTreeProjection.swift`: add `WaitingItem.completion(work:machine:sentence:)`
    and `WaitingItem.ID.completion(machine:work:)`. In `collectWaiting()`, append
    it after stops and blocked landings for each live report with
    `report.value.failedCompletion`.
  - Switch sites: `WorkStore.openWaiting` (`WorkWindow.swift:647`) focuses
    `.companion` (same as `.landing`); `WorkTopBarView.rows`
    (`WorkTopBarView.swift:103`) uses `machine` as detail (same as `.landing`);
    `RepositoryWaiting.waitingRow` (`RepositoryWaiting.swift:54`) already shows
    `MetaText(item.sentence)` with no Reply button.
  - Automatic via `status == .waiting` + `WaitingItem`: Waiting chip
    (`activity(in:)`), top-bar count & popover, portfolio `.waiting` filter
    (`matchesFilter`), **Next Waiting**, `AttentionNotificationService.changes`
    (notifies once per newly appearing `WaitingItem.ID`, skips focused Work and
    baseline/cached reports), `WorkScopes.Rollup`, `WorkAgentsDrawer`
    (`status.isAgent`), sidebar amber `StatusDot`, **All Work** State cell and
    parent **Brief → Children** (`"Waiting · Completion failed"`).
- **Mobile (`swift/LoopflowiOS/MobileReadyView.swift`)**: in `MobileReadyDetail`,
  render `if let completion = work?.failedCompletion { Text(completion.sentence).listRowGround() }`
  beside blocked-landing rows. `MobileReadyView` list rows, `WorkListRow`
  (`Waiting` in warning ink), `MobileWorkList` `.waiting` filter & rollups, and
  `AgentsGrid` follow `status == .waiting` automatically. Mobile has no
  `UNUserNotificationCenter` system notifications.
- **Wire fixtures & docs**: update `tests/fixtures/dto/contract_work_executions.json`
  row 4 (`00000000-0000-4000-8000-000000000084`) to `"status": "waiting"`,
  `"status_word": "Waiting"`. Update `docs/server.md`, `docs/surfaces.md`,
  `docs/view-ontology.md`, and `docs/work.md` in `write-docs`.

**Absent, cached, and recovery states.**
- Cached or unreachable Machines never populate `WorkTreeProjection.waiting` and
  never fire notifications; the first live report after launch or reconnect is a
  baseline.
- Recovery clears the Waiting item through the same paths that clear the label:
  publishing a replacement PR (hold → **Completes on merge**, `Idle`), retry
  settlement, or `lf work reopen` / abandon (`completion: None`, `Idle`).
- Starting a Run drops the item while the Run is active; if the Run ends with
  completion still failed, the item re-enters `waiting` after being absent and
  Desktop notifies again.

## Boundaries & security

- **Performance & scale:** one boolean check per Work in `project_execution`,
  one optional unwrap per live Waiting execution in `collectWaiting()` and
  `print_state`. The existing batched delivery read now includes queued requests without other activity. No added IPC round-trips or wire fields.
- **Security & privacy:** no changes to auth, secrets, outbound data, credential
  forwarding, server endpoints, or untrusted input parsing. `lf security-review`
  is not required.

## What goes

Delete or replace assertions and prose that pin failed queued completion to Idle
(no shims, flags, or fallbacks):

- `rust/loopflow-execution/src/ops/machine_state.rs:1209`, `:1237` (asserting
  `WorkExecutionStatus::Idle` on failed completion).
- `tests/fixtures/dto/contract_work_executions.json` row 4 (`"status": "idle"`,
  `"status_word": null` → `"waiting"`, `"Waiting"`).
- `swift/LoopflowTests/ContractFixtureTests.swift:200-209` (asserting all rows
  with `completion != nil` have `.idle` and `statusWord == nil`).
- `swift/LoopflowTests/WorkPortfolioTests.swift:41,43,49` (`"Completion failed"`
  → `"Waiting · Completion failed"`, `.idle` → `.waiting`, collapsed parent
  `activity.waiting == 0` → `1`).
- `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift:708` (`row:
  "Completion failed"` → `row: "Waiting · Completion failed"`, since
  `renderPortfolio` matches `NSTextField.stringValue` exactly).
- Outdated doc statements in `docs/server.md:973`, `docs/surfaces.md:1410`,
  `docs/view-ontology.md:220`, `docs/work.md:632`.

**Exclusions.** No wire protocol bump; `"Ready to complete"` and
`"Completes on merge"` stay Idle; `tests/fixtures/dto/task_delivery_rows.json`
is `RoadmapTask` (`runtime.status: "moving"`), not `WorkExecution`, so it stays
unchanged; no Mobile push/local notifications.

## Passes

Built all three in `26eeae037b`. Request-only Work needed an indexed fleet read. Rust, CLI, migration, 21 Desktop checks and the iOS 26.2 test passed. Inspected 12 Desktop and six Mobile captures under `.lf/scratch/screenshots/`.

## Visual Intent

- **Chrome budget.** Zero new chrome. Reuses the existing `WindowHeader`
  (`metrics.topInset`), `WaitingPopover`, `RepositoryWaiting` list, and Mobile
  `MobileReadyDetail` list — one additional row when a completion fails. Nothing
  folded or added.
- **Hierarchy.** Unchanged: Work title over sentence; monotonic
  `Heading > Content > Control/Metadata` and top-edge alignment
  (`sidebarFirstControl.minY == topRowStage.minY`) untouched. The row gains the
  existing amber `StatusDot(.filled(.warning))` beside its title; the sidebar
  shows **Completion failed** in warning ink with no duplicate text badge; **All
  Work** State and parent **Brief → Children** show `Waiting · Completion failed`
  with warning ink on the trailing `Completion failed` only.
- **Surfaces and themes.** Reuses `CheckpointCard`, `MetaText`, `MetaLine`,
  `StatusDot(.filled(.warning))`, `FilterChip`, and `OutlinerTablePalette.applyDetail`.
  Single stage level, no new colors, green untouched, healthy/idle/Working rows
  stay neutral across all 24 themes.
- **Visual verification.** Render Desktop scenes
  `LoopflowMac.WorkWindowView · Completion failed`,
  `LoopflowMac.WorkWindowView · Queued completion rows`, and
  `LoopflowMac.WorkWindowView · Queued completion children` via
  `uv run python scripts/loopflow-dev.py screenshots`, plus an iOS Simulator
  capture of Mobile Waiting list/detail, and inspect every PNG in
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Deferred findings

From the built concept review at `f139f9002e` (`.lf/scratch/concept-review.html`).
No `## Review targets`: the outcome holds and nothing met the bar. Each item
is reversible.

- **Wait causes have one owner in Rust, none on the wire.** `waiting` in
  `project_execution` is the single list; `print_state`, Desktop
  `collectWaiting()`, and `MobileReadyDetail` still re-derive the three causes.
  A typed `waits` list on `WorkExecution` costs a protocol bump and Swift
  mirrors. Separate outcome; file when a fourth cause appears.
- **Clients omit the Run gate.** A repair Run parked at a person checkpoint
  with the completion still failed lists both reasons on Desktop, Mobile, and
  `lf ready`. Kept, since both are true.
- **`lf ready` strips the Work label out of the sentence.** Settlement-error
  sentences start with the label, closed-PR ones do not; Desktop's card and
  notification repeat the label under the title. Root is `QueuedCompletion::of`
  baking the label in; changing it changes wire text. Separate outcome, small.
- **`QueuedCompletionStatus` names collide with Work status.** Rename
  (e.g. `pending` / `refused`) is a wire change. Separate outcome.
- **"Ready to complete" sentence tells a person to run the command already
  queued.** More visible now that request-only Work shows in
  `lf machine state`. Separate outcome, small.
- **Left to gate:** no Swift run since compress edited `collectWaiting()` and
  `WorkAttentionTests`; CLI test not rerun (untouched). Rust
  `ops::machine_state::` reran green at HEAD (17 passed).
- **Note, no real case found:** a failed request for one Work on two Machines
  yields two Waiting rows and two notifications, keyed by Machine.

## Docs edited

Updated in place during `write-docs`:
- `docs/work.md`
- `docs/server.md`
- `docs/surfaces.md`
- `docs/view-ontology.md`
- `docs/lf-reference.md`
- `docs/dev/reference.md`

## Implementation finding

The plan assumed that the fleet retained every request returned by
`observed_execution`. In `sqlite/machine_state.rs`, `machine_facts` only
selected Work with a Run, Workspace, open or held mark, or Session. A queued
request alone therefore never reached the CLI or clients. Include pending
requests using the partial `work_local_completion` index (one additive
migration). This keeps the existing batched delivery read and the same DTO.
Landing projection also requires a matching published PR. Test the overlap
with the watcher still reporting a repair on the closed PR.
