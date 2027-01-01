# Queued completion as one standing state — 482414

Follow-up to #2515 (queue leaf completion), #2522 (settle on observed merge), and #2527
(re-sync settles hand merges/closures). One indivisible PR on the `desktop` flow: wire
contract, Rust sentence projection, and Desktop rows ship together.

## Outcome & demo

When completion is queued on an open Task (waiting on a PR merge, ready to finish, or stuck
after a closed PR / failed settlement), that state is one typed fact (`QueuedCompletion`)
owned by Rust and shown consistently everywhere the Task's state appears:

- **Desktop sidebar & outliner rows** keep the standing state after the transient Notice
  expires: **Completes on merge** (neutral `textSecondary`), **Ready to complete** (neutral), or
  **Completion failed** (`warning` ink). Hovering shows the full Rust sentence; narrow
  sidebars drop the fact whole before truncating the title.
- **At Run end** (both `WorkExecution.sentence` on Machine state / Desktop Workflow facet
  and the paused and finished reasons on `TaskSnapshot` and roadmap rows), a queued
  leaf carries one sentence — the queued completion sentence — instead of pairing a refusal
  (`merge it or abandon the Task`) or `Reached the end of <flow>.` beside it.
- **`lf work show`, `lf work status --json`, `lf task status --json`, roadmap rows,
  Desktop, and Mobile** read the same `QueuedCompletion` type from Rust.

### Demo

1. `lf work complete LOO-12` on a leaf with open PR #1979 →
   `LOO-12 will complete when PR #1979 merges` (unchanged receipt + Notice).
2. In Desktop, after the Notice expires, LOO-12's sidebar row still shows
   `Completes on merge` (and its outliner State cell and parent's Brief children list show
   it too); hovering shows `LOO-12 will complete when PR #1979 merges · <machine>`; the
   Workflow facet shows that sentence instead of `Reached the end of desktop.`.
3. Close PR #1979 on GitHub without merging and observe it via re-sync → the row updates to
   **Completion failed** in `warning` ink and the sentence reads
   `PR #1979 was closed without merging; publish again or abandon the Task`.
4. `lf work reopen LOO-12` → the queued word disappears and the sentence returns to Run end.

### Concrete headless acceptance check

```bash
# Rust: model, sentence rules, indexed machine_facts query plan, wire fixtures, server schema
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model --lib -- delivery:: contract:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage machine_facts_cover_live_work_and_unowned_workspaces_by_search < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib -- ops::task_actions:: ops::machine_state:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration dto_fixtures:: < /dev/null
uv run python scripts/check_repo_rules.py

# Swift: strict contract fixtures, protocol 79, Desktop rows, chroma & discipline, screenshots
swift test --disable-sandbox --package-path swift --filter 'ContractFixtureTests|ServerProtocolTests|WorkDesktopNavigationTests|WorkPortfolioTests|ChromaBudgetTests|DesignDisciplineTests'
uv run python scripts/loopflow-dev.py screenshots
```

## Noun inventory

| Noun | Disposition | Role / target |
|---|---|---|
| `QueuedCompletion` (`status`, `word`, `sentence`) | **survives** (new in `loopflow-model::delivery`, re-exported in `contract`) | Single wire DTO for a standing queued completion across `WorkExecution`, `TaskSnapshot`, and `TaskRuntimeSnapshot`. Carries typed `status` so clients pick ink without string matching. |
| `QueuedCompletionStatus` (`waiting`, `failed`) | **survives** (new, `#[non_exhaustive]`) | Typed status driving `warning` ink on `failed` vs. neutral on `waiting`. |
| `QueuedCompletionFacts` (`label`, `error`, `pr`) | **deleted before it is built** | Storage already depends on `loopflow-model`, so the one reader returns `QueuedCompletion` itself; `WorkFacts.completion: Option<QueuedCompletion>`. |
| `task_deliveries_in(conn, ids_json)` → `TaskDelivery { pr, completion }` | **survives** (built in `sqlite/task_details.rs`; replaces the planned completion-only `queued_completions_in`) | The only place that joins request, error, label, and active PR. Returning the PR beside the sentence keeps both in one snapshot; it also replaced `TaskDetailFacts.active_prs`. |
| `TaskDetailFacts.completion_pending` and `.active_prs` | **collapsed** into `delivery: HashMap<WorkId, TaskDelivery>` | Filled by `task_deliveries_in`. |
| `CompletionHold` (`Opening`, `Open`, `Closed`) | **survives** | Owns PR-specific wait and refusal sentences (`wait`, `refusal`), reused verbatim by `QueuedCompletion::of` and un-queued `completion_refusal`. |
| `WorkExecution.completion` | **survives** (new required-nullable field) | Delivers queued completion on Machine state without altering `status` / `failed` / `status_word` (which stay Run/checkpoint/CI state). |
| `TaskSnapshot.completion` & `TaskRuntimeSnapshot.completion` | **collapsed** from `completion_pending: Option<String>` | Replaces unstructured string fields with `Option<QueuedCompletion>`. |
| `completion_pending_text`, `ops::work::local_status` | **deleted** | `QueuedCompletion::of` builds the sentence; `lf work show` reads `WorkDetail.execution.completion` and keeps `local_auto` for the auto setting. |
| `CompletionReason { Queued, Refused, Clear }` | **survives** (built in `ops/task_actions.rs`) | What a Task's end says about completion, for paused and finished reasons. Replaces `completion_refusal: Option<&str>`, `paused_task_reason`, and the `Finished` enum (`RoadmapTask.finished` is now a `bool`). |
| `TaskCompleted.pending: Option<String>` | **survives** | One-shot command receipt feeding the transient Notice and Mobile Undo path (always the waiting sentence; left unchanged). |
| `QueuedCompletion.tone` / `.fact` | **survives** (Swift, `WorkExecution+StatusMark.swift`) | Single Swift adapter from typed `status` to warning ink and a `MetaLine.Fact`, shared by sidebar, children list, Workflow facet, and the native State cell. |
| `PortfolioRow.ownExecution`, `Report.completionHelp` | **survives** (Swift, `WorkTreeProjection.swift`) | `ownExecution` stops a collapsed parent borrowing a child's request; `completionHelp` is the one hover string (`sentence · Machine`). |
| `WorkExecution.completionPriority` | **deleted before it is built** | The request is Machine-local, so two Machines never both hold one for the same Work; `failed > waiting` orders nothing real. `strongestLive` breaks an equal `statusPriority` inline on `completion != nil`. |
| `WorkSidebarRow` `ViewThatFits { Text(remote) … }` | **collapsed** into `MetaLine(_, truncatesLastFact: false)` | One caller. Drops the last fact whole so the title keeps its width; `WorkRow` gives the title layout priority. |

**Migration-only pieces:** None. No SQLite migration is needed: `work_local.completion_request`
and `work_local.completion_error` already exist and already advance the `planning` revision
via `store_revision_work_local_update`. Wire protocol bumps from `78` to `79` (exact-match
`REVISION = 79`, `MIN_REVISION = 79` in Rust and Swift).

## Source of truth & affected surfaces

### Canonical records & construction

- **Storage truth:** `work_local(work_id, completion_request, completion_error)` (Machine-local)
  joined with the Work's active PR (`pull_requests` where `historical = 0`, newest
  `sequence`) and the Work label.
- **One reader:** `task_deliveries_in(conn, ids_json) -> StoreResult<HashMap<WorkId, TaskDelivery>>`
  in `rust/loopflow-storage/src/sqlite/task_details.rs`. Every surface gets its
  `QueuedCompletion` from it: `work_facts_in` (Machine state, and `lf work show` through
  `WorkDetail.execution`), `TaskDetailFacts.delivery` (roadmap rows), and
  `SqliteStore::task_delivery` (`ops/task/snapshot.rs`). No caller assembles label + PR +
  error itself.
- **One label rule:** `work_tree::label_sql` (path name, else tracker identifier, else shortest unique ID) — the rule the
  `lf work complete` receipt and `lf work show` already use. Today `snapshot.rs:215` and
  `waves.rs:1902` pass `task.identifier` instead, so a named Work reads
  `platform/sync will complete…` in one place and `LOO-12 will complete…` in another.
- **Open Work only:** the reader returns nothing for a completed or abandoned Work. The
  local store holds five queued requests; four sit on abandoned Tasks. #2537 clears new
  ones at abandon, sync end and delete but has no backfill, so the filter stays.
- **Single constructor:** `QueuedCompletion::of(label: &str, hold: Option<CompletionHold>, error: Option<&str>) -> Self` in `rust/loopflow-model/src/delivery.rs`:

  | `hold` | `error` | `status` | `word` | `sentence` |
  |---|---|---|---|---|
  | `Opening` / `Open` | any | `waiting` | `Completes on merge` | `hold.wait(label)` (unchanged) |
  | `Closed` | any | `failed` | `Completion failed` | `hold.refusal()` (unchanged) |
  | `None` | `Some(err)` | `failed` | `Completion failed` | `{label} could not complete: {err}. Retry: lf work complete {label}` |
  | `None` | `None` | `waiting` | `Ready to complete` | `{label} is ready to complete; run lf work complete {label}` |

### Storage query design

Machine state selects queued IDs in its existing `work_local` join. `task_deliveries_in`
reads open Work labels and errors, `task_details::active_prs_in` seeks the newest current PR
per queued ID, and `children::short_task_prefixes` checks unnamed local IDs in a batch.
The query-plan check treats repeated SQL aliases as the same table, so keep `local`
distinct from `work_path`'s recursive lineage alias `l`.

### Projection & sentence rules

1. **`ops/machine_state.rs::project_execution`:**
   - Populates `WorkExecution.completion: Option<QueuedCompletion>`.
   - Sentence precedence:
     `held` › `person_checkpoint` / `blocked_landing` › `repair` › **non-ended Run sentence**
     (`run_state != Some(RunState::Ended)`) › **`completion.sentence`** › **ended Run
     sentence** (`Reached the end of <flow>.`) › `Checked out at …` › `A Session is here.` ›
     `Attending here with nothing running.` › `Idle here.`.
   - `status`, `failed`, and `status_word` are unchanged (Run/checkpoint/CI state only).
2. **`ops/task_actions.rs`:** `CompletionReason::recorded(store, pr, at_end, completion)`
   yields `Queued(sentence)`, `Refused(reason)`, or `Clear`. `paused_reason` and
   `TaskActionEvidence::finished_reason` return the queued sentence in place of the refusal
   or the prompt to complete. An open PR at `end` keeps its own action reason. Both callers
   (`ops/task/snapshot.rs`, `lf/commands/waves.rs`) build it from the same `TaskDelivery`.

### Every consumer & absent/error semantics

- **Rust wire & CLI:**
  - `loopflow-model::contract::WorkExecution` (`completion: Option<QueuedCompletion>`,
    `#[serde(deserialize_with = "Option::deserialize")]`), `MachineState`, `WorkAttendance`,
    `WorkAutoChange`, `WorkDetail`.
  - `TaskSnapshot` (`ops/task.rs`) and `TaskRuntimeSnapshot` (`lf/commands/waves.rs`):
    `completion_pending` → `completion: Option<QueuedCompletion>`.
  - `lf work show` reads completion directly from `WorkDetail.execution` and auto via `ops::work::local_auto`.
  - `lf work show` (`lf/commands/work.rs`) and `lf task status` (`bin/lf.rs`) continue
    printing `  completion: {sentence}` (matching `pr_tests.rs:1467` and `docs/work.md`).
  - `lf work show` / `lf work status` stay strictly offline (saved PR rows only).
- **Wire fixtures & schema (all verified via ripgrep):**
  - `tests/fixtures/dto/contract_work_executions.json` (pin `null`, `waiting`, and `failed`),
    `contract_machine_state.json`, `contract_work_attendance.json`.
  - `rust/loopflow-execution/tests/fixtures/dto/server/{machine_stated,work_attended,work_auto_answered}.json`.
  - `tests/fixtures/dto/{work_first_entry,local_task,roadmap_snapshot,closed_task_page,task_condition_states,task_delivery_rows,task_lifecycle,task_checkout,task_concepts}.json`
    (`completion_pending` → `completion`).
  - `tests/fixtures/dto/server_schema.json` regenerated via `lf server describe --json`.
  - `docs/server.md` example payloads updated; `docs/work.md` & `docs/surfaces.md` note the
    inline Desktop row state.
- **Swift contract & Desktop/Mobile consumers:**
  - `swift/Loopflow/Services/ServerProtocol.swift`: `revision = 79`, `minRevision = 79`.
  - `swift/Loopflow/Models/Contract/MachineState.swift`: `QueuedCompletion`,
    `QueuedCompletionStatus`, `WorkExecution.completion: QueuedCompletion?` decoded via
    `contractFields` + `decode(QueuedCompletion?.self, forKey: .completion)`.
  - `swift/Loopflow/Design/WorkExecution+StatusMark.swift`: `QueuedCompletion.fact`.
  - `swift/LoopflowMac/Work/WorkTreeProjection.swift`: `strongestLive` breaks an equal
    `statusPriority` toward the report with `completion != nil` (an attending laptop and
    the Machine holding the request both report Idle).
  - `swift/LoopflowMac/Work/WorkSidebarView.swift`:
    - Own-execution guard (`entry.execution?.value.workId == entry.id`) so collapsed parents
      and `WorkSummaryRow` never inherit a child's `completionFact` from `rollup?.strongest`.
    - `WorkRow` `facts` slot: `ViewThatFits(in: .horizontal)` over `MetaLine` tiers
      (`[completionFact, remote]` → `[completionFact]` → `Color.clear`) so facts drop whole
      before title truncation while preserving `MetaLine`'s `.frameAnchor(.warningMark)`.
    - Row tooltip (`titleHelp` / help on facts) includes
      `"\(completion.sentence) · \(workEvidence(report))"` so the full sentence stays
      discoverable even when the sidebar is narrow; VoiceOver value includes the word.
    - `WorkSummaryRow.summaryFacts` appends own `completionFact` before `remote`.
  - `swift/LoopflowMac/Work/WorkOutlinerTable.swift` + `NativeTextPalette.swift`:
    - Leaf `PortfolioRow.state` joins `[statusWord, completion?.word]` via `MetaLine.plainText`.
    - `OutlinerTablePalette` adds `warning: NSColor` so `"Completion failed"` renders in
      warning ink in the State cell, with `completion.sentence` in the cell `toolTip`.
  - `swift/LoopflowMac/Work/WorkDetailView.swift`:
    - `runFacet` renders when `primaryRun != nil || !checkpoints.isEmpty || completion != nil`
      (gating `"View Workflow"` on `primaryRun != nil`).
    - When `completion.sentence != report.value.sentence` (e.g., live Run or held Task),
      renders `completion.sentence` right below `report.value.sentence`; when
      `completion.status == .failed`, pairs warning wording + `warning` ink.
    - `WorkChildrenView` renders `[statusWord, completionFact]` via `MetaLine` instead of
      only `statusWord`.
  - **Mobile (`LoopflowMobile` / `LoopflowiOS`):** decodes `WorkExecution.completion` via
    shared `MachineState.swift`; no new Mobile UI rendering in this Task. Test helpers in
    `swift/LoopflowiOSTests/WorkFeedTests.swift` and `WorkFixtureTransport.swift` add
    `"completion": NSNull()`. `WorkPortfolioTests.swift` copies the shared Machine fixture.
- **Absent / error meaning:**
  - `completion: null` means no queued completion request is recorded on *that* Machine
    (`work_local` is Machine-local). A missing key fails decoding in both Rust and Swift.
  - `completion.status == "failed"` means the PR closed without merging or settlement
    recorded `work_local.completion_error`; `sentence` tells what failed and the recovery
    command.

## Visual Intent

- **Chrome budget.** Zero new chrome. The queued word lives in the existing `WorkRow` facts
  slot, `WorkSummaryRow` metadata line, Outliner `State` column, and `WorkChildrenView`
  trailing metadata. Nothing is added to `WindowHeader` or any `PaneHeader`; the transient
  Notice stays unchanged.
- **Hierarchy.** Work titles still dominate a one-second squint (`Heading > Content >
  Metadata`). The queued word is `Typography.meta` in `textSecondary`, placed right of the
  title, and drops whole before the title truncates further. Only **Completion failed**
  uses `warning` ink. No `StatusDot` is added for queued completion: an ended Run remains
  dot-less, and an active Run dot keeps its Run-state meaning.
- **Surfaces and themes.** Reuses `MetaLine`/`MetaLine.Fact`, `WorkRow`, `WorkSummaryRow`,
  `OutlinerCell`/`OutlinerTablePalette`, `WorkFacet`, and `StatusDot` with zero new
  primitives, pills, chips, stripes, or borders. Waiting-on-merge rows stay neutral across
  all 24 bundled themes (`success` green is reserved for landed/completed states); `warning`
  follows Mobile's precedent for a refused request (`WorkListRow` `.pending(_, reason)`),
  always paired with explicit wording. `MetaLine`'s `.frameAnchor(.warningMark)` keeps
  `ChromaBudgetTests` green.
- **Visual verification.** Extend `OffscreenSnapshotHarnessTests` (building on
  `workNoticeLeafWaiting` and dedicated queued-waiting / queued-failed leaf states in
  sidebar, outliner, and detail — without mutating default `WorkWindowSnapshotFixture`
  counts relied on by `ChromaBudgetTests`), run
  `uv run python scripts/loopflow-dev.py screenshots`, and inspect every affected PNG across
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (including selected rows over
  `selectionFill` and narrow sidebar dropping the fact whole).

## Boundaries & security

- **Latency / scale:** One primary-key `work_local` read per Machine-state read; only when
  a Work is queued, the indexed PR and label reads for those IDs (zero table scans, verified
  by `query_plans::growing_scans`). No network or GitHub calls on any read path.
- **Recovery / compatibility:** Protocol bump `78 -> 79` is exact-match across CLI, Server,
  Desktop, and Mobile (same as #2515); note simultaneous upgrade requirement in the PR body
  (and check `release/unreleased/` convention). A Machine restart preserves `work_local`
  rows and immediately re-projects `WorkExecution.completion`.
- **Security:** No auth, secret, credential forwarding, outbound network, or untrusted input
  surface changes. `lf security-review` is not required.

## What goes

- **Deleted symbols & fields:**
  - `loopflow_execution::ops::task::completion_pending_text` and its three direct tests in
    `rust/loopflow-execution/src/ops/task/tests.rs:3265-3277` (replaced by
    `QueuedCompletion::of` unit tests in `rust/loopflow-model/src/delivery.rs`).
  - `completion_pending: Option<String>` on `TaskSnapshot` and `TaskRuntimeSnapshot` (and
    the `completion_pending: None` struct literals in `waves.rs` tests and 9 DTO fixture
    files) → replaced by `completion: Option<QueuedCompletion>`.
  - Standalone `ViewThatFits { Text(remote) … }` in `WorkSidebarRow` → replaced by
    `ViewThatFits` over `MetaLine` tiers.
- **Explicitly kept / excluded:**
  - `CompletionHold::{wait, refusal}` wording stays unchanged.
  - `SqliteStore::task_completion_pending` stays for settlement, which needs the request
    ID and never a sentence.
  - `TaskCompleted.pending: Option<String>` receipt, transient Desktop Notice, and Mobile
    Undo path stay unchanged.
  - `recorded_completion_refusal` for un-queued Tasks stays unchanged.
  - `WorkExecutionStatus`, rollup counts, Next Waiting, and attention notifications stay
    strictly about Run/checkpoint state (a stuck completion does not turn a row Waiting).
  - No Mobile UI rendering changes in this Task (decoding only).

## Passes

Land as one coherent PR on the `desktop` flow, ordered riskiest-first:

1. Built in `7726dd2280` — typed completion, batched storage, Machine state and shared execution fixtures. Ten focused Rust tests passed, including one vs 41 queued Tasks with constant SQL count and no growing scans.
2. Built in `3c93404bb2` — typed Task and roadmap reads, one queued sentence at paused/finished Run end, CLI output and nine DTO fixtures. All 22 focused tests passed, including `work show`, `status`, `pane`, and `reopen`.
3. Built in `f81a009028` — protocol 78 and Swift contract. Passed 29 Rust schema, 53 DTO, 84 Swift wire tests and repository rules.
4. Built in `349ad3d122` — Desktop rows, Workflow, docs and snapshots. 27 focused Swift tests passed. Inspected 12 PNGs in `.lf/scratch/screenshots/` across Loopflow Dark, Loopflow Light and Terracotta.
5. Synced through #2539 in `a2af78eafa`. #2536 took 78, so queued completion requires exact-match 79. Pinned attendance now uses the resident route for all Work. #2537 clears requests on abandon and sync.

## Pass 3 findings

PR #2534 took revision 77 for `run.answer.reason` during implementation. Synced
`d0ce16e9b6` and moved this wire change to 78. Preserve both fields on sync.

## Pass 2 findings

The roadmap is a projection, and the root `lf roadmap` command was retired
(`tests/work/local_planning.rs` asserts its absence). `lf work status <ID> --json`
and its `task` alias return `TaskDetail.runtime.completion`. Exercise both
`TaskSnapshot` and the roadmap row in `lf work pane <ID> --json`. Keep the
original demo. Plain `work show` uses the same `execution.completion` as JSON.

## Deferred findings

For `ship-review`. None blocks the outcome. Built concept review of `851169ca65` (after the
sync to protocol 79 and the second compress) found the code matches the model and recorded
no review targets; page at `.lf/scratch/concept-review.html`.

- **Challenged constraint: a stuck completion does not make the row Waiting.** A blocked
  landing already does (`work_status(waiting_for_person = checkpoint || blocked_landing)`),
  and it is the same kind of fact: delivery stopped and a person must decide. `lf work
  complete` on an open PR is a promise to finish unattended; a closed PR breaks it with
  warning ink on a row nobody was told to look at, no count and no notification. Kept as
  recorded (questions.md 2). Alternative: pass `completion.status == failed` into
  `work_status` as a third Waiting cause — a one-line Rust change that also moves rollup
  counts, Next Waiting, and notifications.
- **Three clients dedupe the queued sentence by string equality.** `lf work show`
  (`commands/work.rs:298`), `lf task status` (`bin/lf.rs:831`), and `WorkDetailView` each
  compare `completion.sentence` with the state or action sentence to print it once. The
  precedence rule lives once in Rust and both strings sit on one DTO, so it is deterministic.
  It was one consumer in the plan. A fourth, or a comparison across two DTOs, is the point
  to send the answer on the wire (one field, one protocol bump).
- **`MetaLine(_, truncatesLastFact: false)` is a mode with one caller** (the sidebar row).
  If a second row wants it, ask whether dropping whole should be the only behavior.
- **`Ready to complete` is short-lived.** `complete_task` clears a request that finds open
  children, so the word only stands between a merge and its observation. Its sentence asks
  for `lf work complete`, which is correct and usually unnecessary.
- **`TaskCompleted.pending: String?`** is the waiting sentence of a `QueuedCompletion`.
  Left as a string (questions.md 5); collapse it when Mobile renders the standing state.
- **Rows only reach Desktop for Work this Machine carries** (live Workspace, unended
  primary Run, open view, or hold). The one open queued Task in the local store has a live
  Workspace. A queued Task whose Workspace was retired would show in `lf work show` and not
  on a row; no real case found.
- **Old errors read twice over.** Rows written before #2515 hold errors such as `Task
  e2f657 cannot complete: its pull request has not merged…`, which the failed sentence
  wraps in `could not complete: … Retry:`. Ages out as those requests settle.
- **Note (speculative):** a Machine reporting Working outranks the Machine holding the
  request, and the row then shows no queued word.

## Docs edited

Pre-implementation user-facing docs updated in place:

- `docs/work.md`
- `docs/surfaces.md`
- `docs/server.md`
- `docs/view-ontology.md`
- `release/unreleased/protocol-79-queued-completion.md`
