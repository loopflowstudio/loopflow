# 958e9a — Name the Work in a waiting-completion Notice the way its surface does

Indivisible change, one PR: Rust reply, Swift receipt use, fixture, pinned DTO, docs.

## Observations (at 538b3ae193)

- `task_complete` builds the whole reply in Rust: `format!("{label}: {wait}")`
  (`rust/loopflow-execution/src/ops/task.rs:2479`). `label` is
  `store.sqlite.work_label` — path name, else tracker identifier, else short ID.
  That string is `TaskCompleted.pending` on the wire and the CLI's stdout line.
- Each surface already has its own name for Work, and none of them is `work_label`:

  | Surface | Names Work as | Where |
  |---|---|---|
  | CLI | `work_label` (path / tracker ID / short ID) | `lf work show`, every reply |
  | Desktop | `Work.displayName` = short name, else title | sidebar, "Completed X", failure Notices |
  | Mobile | `MobileWorkRow.noticeName` = short name, else tracker ID, else title | "Completed X", failure Notices |

- So the waiting Notice is the one Notice on either app that names Work by CLI
  address. Unnamed, unticketed Work reads `a1d142: Completes when PR #912 merges`.
  Named Work nested under a parent reads `platform/sync: …` where Desktop's
  sidebar says `sync`. On Mobile the Notice it replaces says
  `Completed Update the guide`, then the name changes under the reader.
- `WorkFixtureTransport.completeWork` composes `"\(node.displayName): Completes when …"`
  (`swift/LoopflowTests/WorkFixtureTransport.swift:440`), which no Machine sends.
  Desktop tests and the offscreen snapshot pin that fiction
  (`fixture-6: …`, `Resume after sleep: …`).
- `WorkExecution.completion.sentence` already carries the bare wait sentence.
  #2559 settled that the sentence describes only the wait.

## What to build

The Machine sends the wait sentence; the surface that shows it names the Work.

- `TaskCompleted.pending` holds the bare sentence (`Completes when PR #912 merges`),
  the same text as `completion.sentence`. Key, nullability and shape unchanged.
- CLI stdout is unchanged: `<label>: <sentence>`, composed where it prints.
- Desktop Notice: `<displayName>: <sentence>`.
- Mobile Notice: `<noticeName>: <sentence>`, the same name as the
  `Completed <noticeName>` Notice it replaces.
- The fixture returns the bare sentence, like a Machine.

What a person sees for an unnamed, unticketed leaf titled "Update the guide"
with PR #912 open:

| Surface | Before | After |
|---|---|---|
| `lf work complete a1d142` | `a1d142: Completes when PR #912 merges` | same |
| `--json` `pending` | `a1d142: Completes when PR #912 merges` | `Completes when PR #912 merges` |
| Desktop Notice | `a1d142: Completes when …` | `Update the guide: Completes when PR #912 merges` |
| Mobile Notice | `a1d142: Completes when …` | `Update the guide: Completes when PR #912 merges` |

Tracker Work on Desktop changes too: `LOO-12: …` becomes `<title>: …`, matching
the sidebar row and `Completed <title>`. Mobile keeps `LOO-12: …`.

## Data structures

```rust
// rust/loopflow-execution/src/ops/task.rs
pub enum TaskCompletion {
    Done { task: Task, label: String, settled: ParentCompletion },
    Waiting { task: Task, label: String, wait: String },   // was { task, reply }
}
```

`TaskCompleted.pending: Option<String>` — doc comment becomes "The wait sentence
for a queued request, null once completed." `task_completed` maps
`Waiting { wait, .. }` to `Some(wait)`.

Swift `TaskCompletionReceipt` keeps its fields. One shared composer so both apps
hold one format:

```swift
// swift/Loopflow/Models/Contract/WorkContract.swift
public extension TaskCompletionReceipt {
    /// The waiting Notice text under the name this surface shows for the Work.
    func waiting(naming name: String) -> String? { pending.map { "\(name): \($0)" } }
}
```

## Key edits

- `ops/task.rs:2477` — return `label` and `wait` apart.
- `commands/mutation.rs:174` — `writeln!("{label}: {wait}")`.
- `commands/waves.rs:1219` — `pending` from `wait`; update the field doc.
- `LoopflowMac/Work/WorkWindow.swift:193` — `receipt.waiting(naming: work.displayName)`
  (`work` is already unwrapped in that branch).
- `LoopflowiOS/WorkListView.swift:238` — `.waiting(naming: row.noticeName)`.
- `WorkFixtureTransport.swift:440` — `pending: "Completes when \(wait)"`.

## Constraints

- The sentence stays authored in Rust (`CompletionHold::wait`); Swift adds only
  the name and colon. No Swift copy of the wording.
- No new wire key, no default, no fallback parsing of a label out of `pending`.
- No protocol revision bump proposed (see questions.md): shape is unchanged and
  the field is documented as opaque display text. A mismatched pair shows a
  doubled or missing name in a six-second Notice, nothing else.
- Notice controls, layout and timing are untouched; only the text changes.

## Delete — do not maintain

- `reply` on `TaskCompletion::Waiting` and the Rust-side `format!("{label}: {wait}")`.
- The fixture's `displayName`-prefixed reply. Must survive: the fixture's
  publishing/open wording split and its `conflict` refusal.
- Doc wording "`pending` holds the `<label>: <sentence>` reply" in
  `docs/server.md:768` and "the Machine's reply, such as `LOO-12: …`" in
  `docs/surfaces.md:1466`.

Observed, not in scope: Swift decodes `AbandonOutcome.label` and never reads it;
the fixture fills it with `displayName` too. Nothing visible depends on it.

## Slices

1. Rust: split `Waiting`, CLI prints label + wait, `pending` is bare. Update
   `rust/loopflow/tests/work/pr_tests.rs:1538` (assert stdout has the label and
   `receipt["pending"]` does not), `ops/task/tests.rs:3153`,
   `task_graph_launch_tests.rs:225`, and `tests/fixtures/dto/work_completed.json`.
2. Swift: composer, both call sites, fixture. Update `DTOFixtureTests.swift:22`,
   `WorkDesktopNavigationTests.swift:1069`, `OffscreenSnapshotHarnessTests.swift:533`,
   `WorkFeedTests.swift:1488,1715` (server sends bare sentence; Notice expects
   `LOO-2: …`). Add the case this Task is about on each app: a leaf with no short
   name and no tracker ID shows its title, never an ID. Desktop's snapshot fixture
   ("Resume after sleep") already is that case once the fixture stops composing.
3. Docs: `docs/server.md` `pending` paragraph, `docs/surfaces.md` Desktop and
   Mobile lines, `docs/work.md` unchanged (CLI output is the same). Amend
   `release/unreleased/protocol-72-pending-completion.md` and the `--json` note:
   `pending` is the sentence alone; name it from the Task fields.

## How to verify

```bash
U=$(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /')
env $U cargo test -p loopflow --lib pr_tests::task_complete_queues_an_open_leaf_and_reports_it_on_show < /dev/null
env $U cargo test -p loopflow --test dto_fixtures work_completed < /dev/null
```

Expected: CLI stdout `<label>: Completes when PR #912 merges`; JSON `pending`
equals `completion.sentence`. Swift: `DTOFixtureTests`, `WorkDesktopNavigationTests`,
`WorkPortfolioTests`, iOS `WorkFeedTests` queued-completion tests. Real check per
`.lf/qa/pr-states.md`: private Home, stand-in GitHub, an unnamed unticketed leaf
with an open PR; complete it from the CLI and read both stdout and `--json`.

## Visual Intent

- **Chrome budget.** No chrome added, folded or removed. The existing bottom
  Notice bar (Desktop) and Notice sheet (Mobile) carry one changed string.
- **Hierarchy.** Unchanged. In the Notice the Work's name leads and the wait
  follows the colon; the name now matches the row it refers to, so the eye
  lands on the same words in both places.
- **Surfaces and themes.** Reuses `Notice` and `NoticeCenter` as they are. No
  color, no new primitive; the waiting Notice stays neutral in all themes.
- **Visual verification.** Inspect the Desktop waiting-Notice snapshot from
  `uv run python scripts/loopflow-dev.py screenshots` and the iOS
  `notice-leaf-waiting-*` captures in Loopflow Dark, Loopflow Light and
  Terracotta. Include one long title and record how the Notice truncates it
  (questions.md 2).
