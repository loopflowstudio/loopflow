# Drop the Work label from the PR-wait completion sentence

Task 30f2b0, follow-up to e4fdfa (PR #2552) ship-review f1. Indivisible change, one PR, ~40 changed lines, almost all pinned strings.

## Problem

`QueuedCompletion.sentence` is read beneath something that already names the Work: the title in Desktop Brief → Workflow, a row tooltip, the `lf work show <label>` header. Three of its four sentences honour that. The PR wait does not:

```
Docs                                        <- Brief title
Desk
LOO-12 will complete when PR #1979 merges   <- names the Work again
```

It carries the label because the same string is also the standalone `lf work complete` reply and the Desktop/Mobile Notice, which have no title above them. One string, two contexts with opposite needs.

## What to build

The wire sentence describes the wait only. The standalone reply adds the label, once, where the reply is made.

| Where | Before | After |
|---|---|---|
| `completion.sentence`, and `WorkExecution.sentence` when it echoes it | `LOO-12 will complete when PR #1979 merges` | `Completes when PR #1979 merges` |
| publishing, PR not open yet | `LOO-12 will complete when its pull request opens and merges` | `Completes when its pull request opens and merges` |
| open, number unknown | `LOO-12 will complete when its pull request merges` | `Completes when its pull request merges` |
| `lf work complete LOO-12` stdout, `--json` `pending`, Desktop and Mobile Notice | `LOO-12 will complete when PR #1979 merges` | `LOO-12: Completes when PR #1979 merges` |

Unchanged: the words (`Completes on merge`, `Completion queued`, `Completion failed`), the other three sentences, statuses, precedence, every DTO shape. The retry/finish sentences keep `<label>` because there it is a command argument, not a subject.

## Data structures and functions

`rust/loopflow-model/src/delivery.rs`

```rust
impl CompletionHold {
    pub fn wait(self) -> Option<String>   // was wait(self, label: &str)
}
```

`QueuedCompletion::of(label, hold, error)` keeps its signature (label still feeds the two command sentences) and calls `hold.wait()`.

`rust/loopflow-execution/src/ops/task.rs`, `task_complete` — the one place a standalone reply is born:

```rust
let wait = hold.wait().ok_or_else(|| refused(hold.refusal()))?;
...
return Ok(TaskCompletion::Waiting { task, wait: format!("{label}: {wait}") });
```

`TaskCompletion::Waiting { task, wait }` keeps its shape; `wait` is the labelled reply. Its two readers (`mutation.rs:174` prints it, `waves.rs:1219` puts it in `pending`) do not change, so the prefix exists once and the Notice text still comes from Rust. No Swift production code changes: Desktop (`WorkWindow.swift:193`) and Mobile post `receipt.pending` verbatim.

Rejected: carrying `label` on `Waiting` and formatting at both CLI sites — two copies of one format string for no gain.

## Constraints

- Mixed versions are harmless: an older Machine sends the labelled sentence (today's look), a newer one the bare sentence; both are display text. No migration, no `release/unreleased/` file.
- `lf machine state` text already prints `{label}: {sentence}` and only for failed completions; untouched.
- `WorkDetailView.runFacet` dedupes on `sentence == completion.sentence`; both move together, still one line.

## Update with the change

Rust pins:
- `loopflow-model/src/delivery.rs` tests (2 sentences)
- `loopflow-storage/src/sqlite/work_local.rs:222` — `"Completes when PR #2 merges"`. The test name says "uses the work path"; the sentence no longer proves the label, `work_label == "sync"` on the line above does. Rename to `queued_completion_follows_the_newest_current_pr_while_open`.
- `loopflow-execution/src/ops/machine_state.rs:1220`, `ops/task/tests.rs:3153` (reply, labelled) and `:3176` (snapshot sentence, bare)
- `loopflow/tests/work/pr_tests.rs:1449` (reply), `task_graph_launch_tests.rs:225` (reply, labelled: `INF-123: Completes when its pull request opens and merges`), `:3854` and `:3936` (wire sentence, bare)

Fixtures: `tests/fixtures/dto/contract_work_executions.json:47,60` (bare), `work_completed.json:30` (labelled).

Swift tests only: `DTOFixtureTests:22`, `WorkFixtureTransport:438` (`"\(node.displayName): Completes when \(wait)"`), `WorkDesktopNavigationTests:1069`, `OffscreenSnapshotHarnessTests:529`, `WorkPortfolioTests:32,37` (tooltip becomes `Completes when PR #1979 merges · Desk`), `WorkFeedTests:1488,1715`.

Docs:
- `docs/server.md:962-970` — delete "Only the PR wait sentence starts with `<label>` because…"; `<label>` now appears only inside the two command sentences. Fix the table row.
- `docs/work.md:621` — new reply line. Line 624 says `lf work show` "lists the same line"; it now lists the sentence without the label — reword.
- `docs/surfaces.md:1411` — new Notice example.

## Delete — do not maintain

- The `label` parameter of `CompletionHold::wait`.
- The documented exception in `docs/server.md`. After this, no `QueuedCompletion.sentence` opens with the Work's name.

Nothing else is orphaned; no shim for the old wording.

## Demo

A leaf Task with an open PR:

```
$ lf work complete LOO-12
LOO-12: Completes when PR #1979 merges
$ lf work show LOO-12
LOO-12 · Docs
  completion: Completes when PR #1979 merges
```

Desktop: the Notice reads `LOO-12: Completes when PR #1979 merges`; after it expires, Brief → Workflow shows `Completes when PR #1979 merges` under the title, and the sidebar tooltip `Completes when PR #1979 merges · Desk`.

## Verify

Run one at a time, `LF_*` unset, `< /dev/null`:

```bash
cargo test -p loopflow-model --lib delivery::
cargo test -p loopflow-storage --lib sqlite::work_local::
cargo test -p loopflow-execution --lib ops::machine_state::
cargo test -p loopflow-execution --lib ops::task::tests::
cargo test -p loopflow --test dto_fixtures
grep -rn "will complete when" rust swift docs tests   # expect no output
```

Expected: all pass; the grep is empty. Swift: `DTOFixtureTests`, `WorkPortfolioTests`, `WorkDesktopNavigationTests`, `OffscreenSnapshotHarnessTests`, iOS `WorkFeedTests`. CLI suites under `rust/loopflow/tests/work/` belong to gate/CI.

## Slices

1. Model: `wait()` loses the label; `task_complete` prefixes the reply; Rust unit pins. (The only behaviour.)
2. Fixtures, CLI and Swift test strings.
3. Docs.

## Visual Intent

No Swift production code or layout changes; one text line gets shorter.

- **Chrome budget.** Nothing added, folded or removed. The Workflow facet's completion line no longer repeats the header's Work name.
- **Hierarchy.** Unchanged: title dominates, the completion line stays content-weight under the Machine evidence line.
- **Surfaces and themes.** Existing `WorkFacet`, `Notice` and tooltip; existing tone (`warning` only on failed). No new ink.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`; inspect the Brief with a queued completion and the completion Notice in Loopflow Dark, Loopflow Light and Terracotta, plus the iOS `notice-leaf-waiting-*` captures. Check the Notice does not truncate worse than before (it is three characters shorter).

## Placement

Wave `flow`, already set on the Task. No follow-ups.
