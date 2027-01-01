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
  and `paused_task_reason` / `Finished::reason` on `TaskSnapshot` and roadmap), a queued
  leaf carries one sentence — the queued completion sentence — instead of pairing a refusal
  (`merge it or abandon the Task`) or `Reached the end of <flow>.` beside it.
- **`lf work show`, `lf work status --json`, `lf task status --json`, `lf roadmap --json`,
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
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model delivery:: contract:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage machine_facts_cover_live_work_and_unowned_workspaces_by_search < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task_actions:: ops::machine_state:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration dto_fixtures:: < /dev/null
uv run python scripts/check_repo_rules.py

# Swift: strict contract fixtures, protocol 77, Desktop rows, chroma & discipline, screenshots
swift test --disable-sandbox --package-path swift --filter 'ContractFixtureTests|ServerProtocolTests|WorkDesktopNavigationTests|WorkPortfolioTests|ChromaBudgetTests|DesignDisciplineTests'
uv run python scripts/loopflow-dev.py screenshots
```

## Noun inventory

| Noun | Disposition | Role / target |
|---|---|---|
| `QueuedCompletion` (`status`, `word`, `sentence`) | **survives** (new in `loopflow-model::delivery`, re-exported in `contract`) | Single wire DTO for a standing queued completion across `WorkExecution`, `TaskSnapshot`, `TaskRuntimeSnapshot`, and `ops::work::local_status`. Carries typed `status` so clients pick ink without string matching. |
| `QueuedCompletionStatus` (`waiting`, `failed`) | **survives** (new, `#[non_exhaustive]`) | Typed status driving `warning` ink on `failed` vs. neutral on `waiting`. |
| `QueuedCompletionFacts` (`label`, `error`, `pr`) | **deleted before it is built** | Storage already depends on `loopflow-model`, so the one reader returns `QueuedCompletion` itself; `WorkFacts.completion: Option<QueuedCompletion>`. |
| `queued_completions_in(conn, ids_json)` | **survives** (new, `sqlite/work_local.rs`) | The only place that joins request, error, label, and active PR. Replaces three hand-assembled reads that disagree on the label today. |
| `TaskDetailFacts.completion_pending: HashMap<WorkId, Option<String>>` | **collapsed** into `completion: HashMap<WorkId, QueuedCompletion>` | Filled by `queued_completions_in` in the same snapshot. |
| `CompletionHold` (`Opening`, `Open`, `Closed`) | **survives** | Owns PR-specific wait and refusal sentences (`wait`, `refusal`), reused verbatim by `QueuedCompletion::of` and un-queued `completion_refusal`. |
| `WorkExecution.completion` | **survives** (new required-nullable field) | Delivers queued completion on Machine state without altering `status` / `failed` / `status_word` (which stay Run/checkpoint/CI state). |
| `TaskSnapshot.completion` & `TaskRuntimeSnapshot.completion` | **collapsed** from `completion_pending: Option<String>` | Replaces unstructured string fields with `Option<QueuedCompletion>`. |
| `completion_pending_text` | **deleted** | Replaced by `QueuedCompletion::of(label, hold, error)`. |
| `TaskCompleted.pending: Option<String>` | **survives** | One-shot command receipt feeding the transient Notice and Mobile Undo path (always the waiting sentence; left unchanged). |
| `WorkExecution.completionFact` | **survives** (new Swift computed helper in `WorkExecution+StatusMark.swift`) | Single Swift adapter turning `completion` into `MetaLine.Fact` (`warning` tone on `.failed`, priority `1`) for sidebar, summary, and detail child rows. |
| `WorkExecution.completionPriority` | **deleted before it is built** | The request is Machine-local, so two Machines never both hold one for the same Work; `failed > waiting` orders nothing real. `strongestLive` breaks an equal `statusPriority` inline on `completion != nil`. |
| `WorkSidebarRow` `ViewThatFits { Text(remote) … }` | **collapsed** into `ViewThatFits` over `MetaLine` tiers | Reuses `MetaLine` (preserving `.frameAnchor(.warningMark)` for `ChromaBudgetTests`) while dropping facts whole before the title truncates. |

**Migration-only pieces:** None. No SQLite migration is needed: `work_local.completion_request`
and `work_local.completion_error` already exist and already advance the `planning` revision
via `store_revision_work_local_update`. Wire protocol bumps from `76` to `77` (exact-match
`REVISION = 77`, `MIN_REVISION = 77` in Rust and Swift).

## Source of truth & affected surfaces

### Canonical records & construction

- **Storage truth:** `work_local(work_id, completion_request, completion_error)` (Machine-local)
  joined with the Work's active PR (`pull_requests` where `historical = 0`, newest
  `sequence`) and the Work label.
- **One reader:** `queued_completions_in(conn, ids_json) -> StoreResult<HashMap<WorkId, QueuedCompletion>>`
  in `rust/loopflow-storage/src/sqlite/work_local.rs`. Every surface gets its
  `QueuedCompletion` from it: `work_facts_in` (Machine state), `TaskDetailFacts` (roadmap),
  `ops/task/snapshot.rs` (`lf task status`), and `ops::work::local_status` (`lf work show`).
  No caller assembles label + PR + error itself.
- **One label rule:** `work_tree::label` (path name, else short ID) — the rule the
  `lf work complete` receipt and `lf work show` already use. Today `snapshot.rs:215` and
  `waves.rs:1902` pass `task.identifier` instead, so a named Work reads
  `platform/sync will complete…` in one place and `LOO-12 will complete…` in another.
- **Open Work only:** the reader returns nothing for a completed or abandoned Work. The
  local store holds five queued requests; four sit on abandoned Tasks.
- **Single constructor:** `QueuedCompletion::of(label: &str, hold: Option<CompletionHold>, error: Option<&str>) -> Self` in `rust/loopflow-model/src/delivery.rs`:

  | `hold` | `error` | `status` | `word` | `sentence` |
  |---|---|---|---|---|
  | `Opening` / `Open` | any | `waiting` | `Completes on merge` | `hold.wait(label)` (unchanged) |
  | `Closed` | any | `failed` | `Completion failed` | `hold.refusal()` (unchanged) |
  | `None` | `Some(err)` | `failed` | `Completion failed` | `{label} could not complete: {err}. Retry: lf work complete {label}` |
  | `None` | `None` | `waiting` | `Ready to complete` | `{label} is ready to complete; run lf work complete {label}` |

### Storage query design

- `pull_requests` carries `UNIQUE (task_id, sequence)`; its autoindex serves
  `WHERE historical=0 AND task_id IN (SELECT value FROM json_each(?1))` as a SEARCH
  (checked with `EXPLAIN QUERY PLAN` on the local store). `task_details.rs:154`
  (`active_prs`) already runs exactly this. No `UNION ALL` through `workspaces`.
- `queued_completions_in`:
  1. `SELECT work_id,completion_error FROM work_local WHERE completion_request IS NOT NULL
     AND work_id IN (SELECT value FROM json_each(?1))` (primary-key lookups). Empty → return.
  2. For the queued IDs only: the `active_prs` query above (keep the newest `sequence` per
     Work), and labels by the `work_tree::label` rule restricted to open Work. Batch the
     label read if the statement-count assertion needs it.
  3. `QueuedCompletion::of(label, pr.completion_hold(), error)`.
- `work_facts_in` calls it once with the carried IDs inside its savepoint and sets
  `WorkFacts.completion`. `machine_facts_cover_live_work_and_unowned_workspaces_by_search`
  gains a queued Work: `query_plans::growing_scans` stays empty and statement count stays
  constant.
- In `ops::machine_state::observed_execution`: add `&& facts.completion.is_none()` so
  `WorkDetail.execution` does not drop a Work whose only local state is a queued completion.

### Projection & sentence rules

1. **`ops/machine_state.rs::project_execution`:**
   - Populates `WorkExecution.completion: Option<QueuedCompletion>`.
   - Sentence precedence:
     `held` › `person_checkpoint` / `blocked_landing` › `repair` › **non-ended Run sentence**
     (`run_state != Some(RunState::Ended)`) › **`completion.sentence`** › **ended Run
     sentence** (`Reached the end of <flow>.`) › `Checked out at …` › `A Session is here.` ›
     `Attending here with nothing running.` › `Idle here.`.
   - `status`, `failed`, and `status_word` are unchanged (Run/checkpoint/CI state only).
2. **`ops/task_actions.rs`:**
   - `TaskActionEvidence` gains `pub completion: Option<&'a QueuedCompletion>`.
   - `paused_task_reason(identifier, at_end, refusal, completion)`: when `at_end` and
     `completion` is `Some(c)`, returns `c.sentence.clone()`; otherwise unchanged.
   - `Finished::reason(self, open_children, refusal, completion)`: when `completion` is
     `Some(c)`, returns `c.sentence.clone()`; otherwise unchanged.
   - Both callers (`ops/task/snapshot.rs` and `lf/commands/waves.rs`) read
     `completion: Option<QueuedCompletion>` from `queued_completions_in` /
     `TaskDetailFacts.completion` before `hold_reason` / `finished_reason` /
     `TaskActionEvidence` and pass `completion.as_ref()`.

### Every consumer & absent/error semantics

- **Rust wire & CLI:**
  - `loopflow-model::contract::WorkExecution` (`completion: Option<QueuedCompletion>`,
    `#[serde(deserialize_with = "Option::deserialize")]`), `MachineState`, `WorkAttendance`,
    `WorkAutoChange`, `WorkDetail`.
  - `TaskSnapshot` (`ops/task.rs`) and `TaskRuntimeSnapshot` (`lf/commands/waves.rs`):
    `completion_pending` → `completion: Option<QueuedCompletion>`.
  - `ops::work::local_status` returns `(Option<Auto>, Option<QueuedCompletion>)`.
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
  - `swift/Loopflow/Services/ServerProtocol.swift`: `revision = 77`, `minRevision = 77`.
  - `swift/Loopflow/Models/Contract/MachineState.swift`: `QueuedCompletion`,
    `QueuedCompletionStatus`, `WorkExecution.completion: QueuedCompletion?` decoded via
    `contractFields` + `decode(QueuedCompletion?.self, forKey: .completion)`.
  - `swift/Loopflow/Design/WorkExecution+StatusMark.swift`: `WorkExecution.completionFact`.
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
    `swift/LoopflowiOSTests/WorkFeedTests.swift`, `WorkFixtureTransport.swift`, and
    `WorkPortfolioTests.swift` add `"completion": NSNull()`.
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
- **Recovery / compatibility:** Protocol bump `76 -> 77` is exact-match across CLI, Server,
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

1. **Model + Storage + Machine state projection (proves query plan & sentence rank).**
   - Add `QueuedCompletion` / `QueuedCompletionStatus` + `QueuedCompletion::of` + unit tests
     in `rust/loopflow-model/src/delivery.rs`; re-export in `contract`; add required-nullable
     `completion: Option<QueuedCompletion>` to `WorkExecution`.
   - Add `queued_completions_in` in `rust/loopflow-storage/src/sqlite/work_local.rs`
     (tests: named Work uses its label; abandoned Work returns nothing; newest active PR
     wins) and call it from `work_facts_in` for `WorkFacts.completion`; extend
     `machine_facts_cover_live_work_and_unowned_workspaces_by_search` with a queued Work to
     prove zero scans and constant query count.
   - Update `ops/machine_state.rs::project_execution` (sentence rank + `completion`) and
     `observed_execution`; add unit tests for ended+queued, running+queued, closed PR,
     error+no PR, ready+no PR, and `planning` revision bump on queue/settle/reopen.
2. **Unified Run-end sentence & retirement of `completion_pending` strings.**
   - Update `ops/task_actions.rs` (`TaskActionEvidence.completion`, `paused_task_reason`,
     `Finished::reason`) + unit tests.
   - Move `ops/task/snapshot.rs`, `task_details.rs` + `lf/commands/waves.rs`, and
     `ops/work.rs::local_status` onto `queued_completions_in`; update `lf/commands/work.rs`,
     `bin/lf.rs`; delete `completion_pending_text`; update
     `TaskSnapshot` / `TaskRuntimeSnapshot` and their Rust tests (`task_graph_launch_tests`,
     `dto_fixtures`, `ops/task/tests.rs`) and 9 DTO fixture JSONs.
3. **Wire protocol 77, Rust/Swift contract fixtures, and server schema.**
   - Bump `REVISION = 77` / `MIN_REVISION = 77` in `wire.rs` and `ServerProtocol.swift`.
   - Add `QueuedCompletion` / `QueuedCompletionStatus` / `WorkExecution.completion` in `swift/Loopflow/Models/Contract/MachineState.swift`.
   - Update `contract_work_executions.json`, `contract_machine_state.json`,
     `contract_work_attendance.json`, server DTO fixtures, `WorkFixtureTransport.swift`,
     `WorkPortfolioTests.swift`, `WorkFeedTests.swift`, `docs/server.md`; regenerate
     `tests/fixtures/dto/server_schema.json`; verify `ContractFixtureTests`,
     `ServerProtocolTests`, `server::schema::`, `dto_fixtures::`, and `check_repo_rules.py`.
4. **Desktop rows, detail view, tests, screenshots, and docs.**
   - Add `WorkExecution.completionFact` in `WorkExecution+StatusMark.swift` and tie-break in
     `WorkTreeProjection.strongestLive`.
   - Update `WorkSidebarView.swift` (own-execution guard, `ViewThatFits` over `MetaLine`,
     help/VoiceOver, `summaryFacts`), `WorkOutlinerTable.swift` + `NativeTextPalette.swift`
     (State column + warning ink + tooltip), and `WorkDetailView.swift` (`runFacet` +
     `WorkChildrenView`).
   - Add Swift tests (queued row persists after `notices.current == nil`, failed row tone &
     sentence, collapsed parent does not inherit child's `completionFact`, outliner state &
     multi-Machine idle tie-break); extend `OffscreenSnapshotHarnessTests`, render and
     inspect screenshots across Loopflow Dark, Loopflow Light, and Terracotta; run
     `DesignDisciplineTests`, `DesignRatchetTests`, and `ChromaBudgetTests`; update
     `docs/work.md` and `docs/surfaces.md`.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Challenged constraint: a stuck completion does not make the row Waiting.** A blocked
  landing already does (`work_status(waiting_for_person = checkpoint || blocked_landing)`),
  and it is the same kind of fact: delivery stopped and a person must decide. `lf work
  complete` on an open PR is a promise to finish unattended; a closed PR breaks it with
  warning ink on a row nobody was told to look at, no count and no notification. Kept as
  recorded (questions.md 2). Alternative: pass `completion.status == failed` into
  `work_status` as a third Waiting cause — a one-line Rust change that also moves rollup
  counts, Next Waiting, and notifications.
- **Abandoning a Task leaves its queued request behind.** Four of the five requests in the
  local store sit on abandoned Tasks, one with the error `An abandoned Task cannot be
  completed`. This Task hides them in the reader; clearing the request in the abandon
  write (`durable.rs:316-342`) is the root fix. Separate outcome, small.
- **Desktop compares two Rust sentences.** `WorkDetailView` shows `completion.sentence`
  under `report.value.sentence` only when the strings differ. Deterministic, but it is a
  predicate held in Swift. If it grows a second consumer, send the answer on the wire.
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
- `release/unreleased/protocol-77-queued-completion.md`
