# Queued completion as one standing state

Task 482414. Follow-up to #2515 (queue leaf completion) and #2522 (settle on observed merge).
Indivisible change, one PR, `desktop` flow: the wire type, the Rust sentence rule and the
Desktop rows only make sense together.

## The problem, in plain words

Someone asks to complete a Task whose PR has not merged. Loopflow keeps the request and
finishes the Task when the merge is seen. Between the ask and the merge the Task carries one
more fact — *completion is queued* — and today that fact is told badly:

- **Desktop forgets it.** The only sign is a transient Notice
  (`WorkWindow.write`, `Notice(pending, key: "complete-…")`). Once it expires the row looks
  like every other open Task. Nothing stops a second Complete, and nothing says which Tasks
  are already taken care of.
- **A stuck request is silent.** When the queued request fails (PR closed without merging, a
  stacked Task blocks it, the write failed) `work_local.completion_error` is recorded and
  shown nowhere on Desktop.
- **At Run end the Task says two things.** A held leaf at `end` with an open PR reads
  `Task is at the end. PR #42 has not merged; merge it or abandon the Task.`
  (`paused_task_reason` + `completion_refusal`) while the same snapshot carries
  `INF-123 will complete when PR #42 merges` (`completion_pending`). One is a refusal, the
  other a promise, about the same PR. On the Machine row the pair is
  `Reached the end of desktop.` with the queued fact missing entirely.

## Desired experience

A queued completion is a standing state of the Task, said once, everywhere the Task's state
is said:

- The row keeps a quiet word after the Notice is gone: **Completes on merge**.
- If the request gets stuck the word changes to **Completion failed** in warning ink, and
  the sentence says why and what to do.
- The Task's state sentence at Run end *is* the queued sentence. No refusal beside it.
- `lf work show`, `lf work status --json`, Desktop and Mobile read the same words from Rust.

## Observations (from the code at bd6597cd41)

- Desktop rows render `WorkExecution` (`rust/loopflow-model/src/contract/machine_state.rs`),
  built by `ops::machine_state::project_execution` from `WorkFacts`. It knows nothing of
  `completion_request`. `work_facts_in` already joins `work_local l`.
- `completion_pending: Option<String>` exists on `TaskSnapshot` and `TaskRuntimeSnapshot`
  (roadmap JSON). No Swift code decodes it.
- `completion_pending_text(label, pr, error)` (`ops/task.rs:2800`) already has three outcomes
  hiding in one `String`: waiting on a PR hold, failed with a stored error (or a closed PR),
  and requested-but-not-yet-settled.
- `work_local` update triggers already advance the `planning` revision on
  `completion_request` / `completion_error` changes — the same path that makes a pause show
  as `Held here.`. No migration.
- An ended Run is `Idle`: no `status_word`, no dot, no tooltip (`sidebarStatus` only attaches
  help when a word exists). So at Run end a sidebar row currently shows nothing at all.
- Wire protocol is exact-match at revision 76 (`machine/wire.rs`, `ServerProtocol.swift`);
  `WorkExecution` is `deny_unknown_fields`.

## What to build

### 1. One type for the fact — `loopflow-model`

```rust
// rust/loopflow-model/src/delivery.rs, beside CompletionHold
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueuedCompletion {
    pub status: QueuedCompletionStatus,
    /// Short row word: "Completes on merge", "Completing", "Completion failed".
    pub word: String,
    /// Full state sentence, e.g. "LOO-12 will complete when PR #1979 merges".
    pub sentence: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum QueuedCompletionStatus { Waiting, Failed }

impl QueuedCompletion {
    /// `hold` is the active PR's hold; `error` is `work_local.completion_error`.
    pub fn of(label: &str, hold: Option<CompletionHold>, error: Option<&str>) -> Self
}
```

| hold | error | status | word | sentence |
|---|---|---|---|---|
| `Opening` / `Open` | any | waiting | Completes on merge | `hold.wait(label)` (unchanged text) |
| `Closed` | any | failed | Completion failed | `hold.refusal()` |
| none | some | failed | Completion failed | `{label} could not complete: {error}. Retry: lf work complete {label}` |
| none | none | waiting | Completing | `{label} is ready to complete; run lf work complete {label}` |

This is today's `completion_pending_text` with its outcome named. Sentences do not change.

### 2. Replace the string everywhere it travels

- Delete `completion_pending_text`; callers build `QueuedCompletion::of(label, pr.and_then(TaskPr::completion_hold), error)`.
- `TaskSnapshot.completion_pending: Option<String>` → `completion: Option<QueuedCompletion>`.
- `TaskRuntimeSnapshot.completion_pending` → `completion` (same type).
- `ops::work::local_status` returns `Option<QueuedCompletion>`; `lf work show` still prints
  `  completion: {sentence}`.
- `WorkExecution` gains a required-nullable key:

  ```rust
  /// A completion request waiting to settle, or stuck.
  #[serde(deserialize_with = "Option::deserialize")]
  pub completion: Option<QueuedCompletion>,
  ```

  Swift mirror in `MachineState.swift`: `completion = try fields.decode(QueuedCompletion?.self, forKey: .completion)`,
  `QueuedCompletion` + `QueuedCompletionStatus` decoded with `contractFields`, no defaults.
- Protocol revision 76 → 77 (Rust `REVISION`/`MIN_REVISION`, Swift `revision`/`minRevision`).
- `TaskCompleted.pending: String?` (the command receipt that feeds the Notice) stays. It is
  the answer to one command, always the waiting sentence; see questions.

### 3. Machine state reads the request — `loopflow-storage` + `ops/machine_state.rs`

- `WorkFacts` gains `completion: Option<QueuedCompletionFacts>` with
  `{ label: String, error: Option<String>, pr: Option<WorkspacePr> }`, filled in
  `work_facts_in` from `l.completion_request IS NOT NULL`, `l.completion_error`, the Work
  label, and `active_task_pr_on(conn, work)` — the same PR read `lf work show` uses, inside
  the same savepoint. Only queued Works pay the extra reads.
- `project_execution` sets `completion` and folds it into `sentence` at one rank:

  held › person checkpoint › blocked landing › repair › **live or stopped Run sentence** ›
  **queued completion** › Run ended / checked out / Session here / idle.

  So `Reached the end of desktop.` gives way to
  `LOO-12 will complete when PR #1979 merges`; `Running land on desktop.` does not, and the
  row word still carries the queued fact. `status`, `failed`, `status_word` are untouched —
  a queued completion is not a Run state (see questions for the stuck case).

### 4. One sentence at Run end — `ops/task_actions.rs`

- `TaskActionEvidence` gains `completion: Option<&'a QueuedCompletion>`.
- `paused_task_reason(identifier, at_end, refusal, completion)`: at `end` with a queued
  request it returns `completion.sentence`; otherwise unchanged.
- `Finished::reason(open_children, refusal, completion)`: a queued request's sentence wins
  over the refusal; otherwise unchanged.
- Both callers (`ops/task/snapshot.rs`, `lf/commands/waves.rs::roadmap task`) already have
  the pending read in hand; move it above the `hold_reason` computation and pass it in.
- Result for the held-at-end leaf: `actions.reason`, `next_move.reason`, `completion.sentence`
  are the same string from the same constructor. Without a queued request nothing changes
  (`task_graph_launch_tests.rs:2749` keeps passing as written).

### 5. Desktop rows — Swift

One helper, used by every row that shows a Work's state:

```swift
// swift/Loopflow/Design/WorkExecution+StatusMark.swift
public extension WorkExecution {
    /// The queued-completion word for row metadata; warning ink when stuck.
    var completionFact: MetaLine.Fact? {
        completion.map { .init($0.word, tone: $0.status == .failed ? .warning : nil, priority: 1) }
    }
}
```

- **Sidebar `WorkRow`** (`WorkSidebarRow.row`, non-root): the `facts` slot becomes
  `MetaLine([completionFact, remote])` (remote at priority 0, so it drops first). Help on the
  fact: `"\(sentence) · \(workEvidence(report))"`. VoiceOver value includes the word.
- **Root `WorkSummaryRow`**: `summaryFacts` appends `entry.execution?.value.completionFact`.
- **Outliner State column** (`PortfolioRow.state`): `MetaLine.plainText([statusWord, completion?.word])`
  where it returns `statusWord ?? ""` today.
- **Detail child list** (`WorkDetailView`, ~l.375): same pair in the metadata text.
- **Detail Workflow facet**: already prints `report.value.sentence`; it now reads the
  unified sentence with no Swift change.
- **Notice**: unchanged. It acknowledges the click; the row holds the state once the next
  machine-state report lands.
- **Complete action while queued**: unchanged. Re-running it is the documented
  "check immediately" path.
- Mobile: decodes the new key (shared contract) and renders nothing new in this Task.

## Visual Intent

- **Chrome budget.** No new chrome. The word lands in the existing `WorkRow` facts slot and
  existing State column; nothing is added to `WindowHeader` or any `PaneHeader`. Nothing is
  folded; the Notice stays transient.
- **Hierarchy.** Titles still dominate a one-second squint. The queued word is metadata
  (`Typography.meta`, `textSecondary`), right of the title, and drops whole before the title
  truncates further. Only **Completion failed** takes `warning` ink. No dot is added: an
  ended Run stays dot-less, and an existing Run dot keeps its meaning.
- **Surfaces and themes.** Reuses `MetaLine`/`MetaLine.Fact`, `WorkRow`, `WorkSummaryRow`,
  `DataTable`, `StatusDot` unchanged. No new primitive, no pill, chip, stripe or border.
  Waiting-on-merge rows stay neutral in all 24 themes; `success` green is not used (nothing
  has landed yet); `warning` follows Mobile's precedent for a refused request
  (`WorkListRow` `.pending(_, reason)`), paired with wording.
- **Visual verification.** Extend the offscreen fixture (`WorkFixtureTransport`,
  `OffscreenSnapshotHarnessTests` — the existing "will complete when PR #1979 merges" case)
  so one leaf is queued-waiting at Run end and one is queued-failed, then render
  `uv run python scripts/loopflow-dev.py screenshots` and inspect sidebar, outliner and
  detail PNGs in Loopflow Dark, Loopflow Light and Terracotta, Compact and Comfortable,
  including a selected row (ink over `selectionFill`) and a narrow sidebar (fact drops,
  title survives).

## The demo

1. `lf work complete LOO-12` on a leaf with open PR #1979 →
   `LOO-12 will complete when PR #1979 merges` (unchanged).
2. Desktop: Notice shows, then expires. LOO-12's sidebar row still reads
   `LOO-12 title … Completes on merge`; hovering gives the full sentence; the Workflow facet
   reads that sentence instead of `Reached the end of desktop.`.
3. Close the PR on GitHub without merging, let a re-sync observe it → the row reads
   **Completion failed** in warning ink; the sentence reads
   `PR #1979 was closed without merging; publish again or abandon the Task`.
4. `lf work reopen LOO-12` → the word disappears.

## How to verify (headless)

```bash
# model + sentence rule
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model delivery:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task_actions:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null
# wire fixtures, both languages
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model contract:: < /dev/null
# Swift: DTOFixtureTests, WorkDesktopNavigationTests, OffscreenSnapshotHarnessTests via the desktop flow's qa step
uv run python scripts/test.py --list
```

Expected, as tests that break when the feature breaks:

- `QueuedCompletion::of` — the four rows of the table above.
- `paused_task_reason` / `derive_task_actions`: held, at end, open PR, queued →
  reason equals `completion.sentence` and contains no `merge it or abandon`. Not queued →
  today's refusal sentence.
- `project_execution`: ended Run + queued → `sentence` is the queued sentence and
  `completion.status == waiting`; running Run + queued → Run sentence kept, `completion`
  set; closed PR → `failed`; no request → `completion == null` and sentence as today.
- Fixtures under `tests/fixtures/dto/`: `contract_machine_state.json` /
  `contract_work_executions.json` gain `completion` (null, waiting, failed) and round-trip in
  Rust and Swift; a missing key fails to decode in both.
- Swift: a queued fixture Work's sidebar row exposes `Completes on merge` after
  `notices.current` is nil.

## Constraints

- State words and sentences are made in Rust and travel verbatim; Swift picks ink from
  `status`, never by matching text.
- Zero-default DTOs; required-nullable key on both sides; protocol bumps together
  (Desktop, Mobile, CLI, every connected Machine) — say so in the PR body as #2515 did.
- `lf work show` / `lf work status` stay offline: the machine-state read uses saved PR rows
  only.
- Evidence boundaries: `completion: null` means no request on *this* Machine
  (`work_local` is Machine-local). A report from another Machine speaks only for itself;
  Desktop shows the fact from the report it is already rendering for that row.
- Core Don'ts: no pill, chip, dot or stripe for the queued state.

## Delete — do not maintain

- `completion_pending_text` and its three `tests.rs` assertions (`ops/task/tests.rs:3265–3277`)
  → replaced by `QueuedCompletion::of` tests in `loopflow-model`. The sentences survive.
- `completion_pending: Option<String>` on `TaskSnapshot`, `TaskRuntimeSnapshot`, and the five
  `completion_pending: None` literals in `waves.rs` tests → `completion`.
- The `ViewThatFits { Text(remote) … Color.clear }` block in `WorkSidebarRow` → `MetaLine`,
  which already drops facts whole.
- Must survive: `CompletionHold::{wait, refusal}` text, `TaskCompleted.pending`, the Notice,
  `recorded_completion_refusal` for un-queued Tasks.

## Slices (riskiest first, one PR)

1. **Machine state carries it.** `QueuedCompletion` in the model, `WorkFacts.completion`,
   `project_execution` sentence rank, Rust fixtures. Proves the row can know, and that a
   queue/settle/reopen each produce a fresh report (assert via the `planning` revision).
2. **One sentence at Run end.** `TaskActionEvidence.completion`, `paused_task_reason`,
   `Finished::reason`, both callers; retire `completion_pending_text` and the string fields.
3. **Swift contract + protocol 77.** Mirror, fixture round-trip, `WorkFixtureTransport`.
4. **Rows.** `completionFact`, sidebar, summary row, outliner, detail child list.
5. **Screenshots** across the three themes; `docs/work.md` gains one sentence on what
   Desktop shows; check whether the protocol bump wants a `release/unreleased/` note.

Size: roughly 250–350 lines of Rust with tests, 120–180 of Swift, fixtures. Under the split
signal; kept whole because the wire key without the rows is dead weight and the rows
without the key cannot exist.

## Placement

Wave `flow`, parent LOO-1270 (already filed there). No follow-ups filed by this design.
