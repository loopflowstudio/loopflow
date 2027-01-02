# Drop the Work label from the PR-wait completion sentence

Task `30f2b0`, follow-up to `e4fdfa` (PR #2552) ship-review `f1`. Small, indivisible change (~40 lines across Rust, DTO fixtures, Swift test pins, and docs) in one pass.

## Outcome & demo

`QueuedCompletion.sentence` is always shown beneath something that already names the Work (the `WindowHeader` title in Desktop Brief → Workflow, a sidebar/table row tooltip, the `lf work show <label>` header). Three of its four variants already omit the leading label; only PR-wait repeats it because the same string doubled as the standalone `lf work complete` reply and Desktop/Mobile Notice.

After this change, the wire sentence describes only the wait, and the standalone reply prepends `{label}: ` once where the reply is produced:

| Surface | Before | After |
|---|---|---|
| `completion.sentence`, `WorkExecution.sentence` when echoing it, `actions.reason` / `next_move.reason` (open PR with number) | `LOO-12 will complete when PR #1979 merges` | `Completes when PR #1979 merges` |
| Publishing, PR not open yet | `LOO-12 will complete when its pull request opens and merges` | `Completes when its pull request opens and merges` |
| Open PR, number unknown | `LOO-12 will complete when its pull request merges` | `Completes when its pull request merges` |
| `lf work complete LOO-12` stdout, `--json` `pending`, `work.complete` RPC `pending`, Desktop & Mobile Notice | `LOO-12 will complete when PR #1979 merges` | `LOO-12: Completes when PR #1979 merges` |

Unchanged: `word` (`Completes on merge`, `Completion queued`, `Completion failed`), the other three sentences (retry/finish keep `<label>` as a CLI argument), statuses, precedence, every DTO shape, and all Swift production code.

### Demo & headless acceptance check

On a leaf Task with an open PR:

```bash
$ lf work complete LOO-12
LOO-12: Completes when PR #1979 merges
$ lf work show LOO-12
LOO-12 · Docs
  completion: Completes when PR #1979 merges
```

Headless acceptance checks (run one Cargo command at a time, `LF_*` unset, `< /dev/null`):

```bash
cargo test -p loopflow-model --lib delivery::
cargo test -p loopflow --test integration dto_fixtures::work_completed_requires_pending_even_when_done
LOOPFLOW_TEST_LF="$PWD/target/debug/lf" cargo test -p loopflow -p loopflow-storage -p loopflow-execution --lib -- --test-threads=1 task_complete_queues_an_open_leaf_and_reports_it_on_show the_checked_in_schema_is_what_describe_prints queued_completion_follows_the_newest_current_pr_while_open queued_completion_replaces_run_end_until_reopened queued_completion_follows_publication_without_a_retry queued_completion_at_paused_end_agrees_across_task_and_roadmap_until_reopened
rg -n "will complete when" rust swift docs tests   # expect zero matches
```

Desktop/Mobile acceptance: the completion Notice reads `LOO-12: Completes when PR #1979 merges`; after it expires, Brief → Workflow shows `Completes when PR #1979 merges` under the title, and the sidebar/table/child-row tooltip reads `Completes when PR #1979 merges · Desk`.

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `CompletionHold` (`rust/loopflow-model/src/delivery.rs`) | `survives` | Classifies how a published PR blocks completion (`Opening`, `Open(Option<u32>)`, `Closed(Option<u32>)`) and renders the bare wait or refusal sentence. |
| `label: &str` parameter on `CompletionHold::wait` | `deleted` | Wait sentences no longer open with `<label>`. |
| `QueuedCompletion` (`status`, `word`, `sentence`) | `survives` | Canonical standing wire DTO on `WorkExecution` and `TaskRuntimeSnapshot`. `QueuedCompletion::of(label, hold, error)` keeps `label` for the retry/finish command sentences. |
| `TaskCompletion::Waiting { task, reply }` (`rust/loopflow-execution/src/ops/task.rs`) | `survives`, field renamed from `wait` | One-shot completion receipt carrying the labelled standalone reply (`format!("{label}: {wait}")`). `wait` now names only the bare `CompletionHold::wait()` sentence, so the labelled string takes its own name. |
| `TaskCompleted.pending` / `TaskCompletionReceipt.pending` | `survives` | Wire field delivering `TaskCompletion::Waiting.reply` to `lf work complete --json`, Desktop Notice, and Mobile Notice. Distinct from `completion.sentence`: a Notice stands alone, so this one string names its Work. Deleting it means each client composes name + sentence (deferred finding `d1`). |
| Separate `{label}: ` formatting at `mutation.rs:174` and `waves.rs:1219` (brief proposal) | `collapsed` | Collapsed into `task_complete` (`ops/task.rs:2473–2480`), the single producer of `TaskCompletion::Waiting`, so one format string feeds stdout, JSON, Desktop, and Mobile. |
| PR-wait `<label>` exception note in `docs/server.md` | `deleted` | No `QueuedCompletion.sentence` opens with `<label>` anymore. |

Migration-only pieces: none (no SQLite schema, DTO key, or `release/unreleased/` changes).

## Source of truth & affected surfaces

- **Canonical bare wait sentence:** `CompletionHold::wait(self) -> Option<String>` in `rust/loopflow-model/src/delivery.rs` (`Opening` → `"Completes when its pull request opens and merges"`, `Open(Some(n))` → `"Completes when PR #{n} merges"`, `Open(None)` → `"Completes when its pull request merges"`, `Closed(_)` → `None`).
- **Canonical standing wire DTO:** `QueuedCompletion::of(label, hold, error)` calls `hold.wait()`. Consumed by:
  - `rust/loopflow-storage/src/sqlite/task_details.rs:309` and `machine_state.rs:495`.
  - `WorkExecution.sentence` (`rust/loopflow-execution/src/ops/machine_state.rs:392`), `CompletionReason::Queued` (`ops/task_actions.rs:120`), and `TaskRuntimeSnapshot.completion` (`rust/loopflow/src/lf/commands/waves.rs:1634`).
  - CLI: `lf work show` (`rust/loopflow/src/lf/commands/work.rs:284, 288`) and `lf work status` (`rust/loopflow/src/bin/lf.rs:749`) print `  completion: <bare sentence>`. `lf machine state` / `lf ready` (`machine.rs:213`) only print `QueuedCompletionStatus::Failed` (untouched).
  - Desktop: `WorkDetailView.runFacet` (`swift/LoopflowMac/Work/WorkDetailView.swift:244–248`) dedupes `execution.sentence == completion.sentence` (both move together, still one line). `WorkTreeProjection.completionHelp` (`swift/LoopflowMac/Work/WorkTreeProjection.swift:1083`) joins `"\($0.sentence) · \(workEvidence(self))"` for sidebar (`WorkSidebarView.swift:356`), outliner (`WorkOutlinerTable.swift:441`), and child rows (`WorkDetailView.swift:393`). `WorkTreeProjection.waiting` (`:752`) only includes failed completions.
  - Mobile: `MobileReadyView.swift:154` renders `completion.sentence` only for `failedCompletion` (untouched).
- **Canonical standalone reply:** `task_complete` (`rust/loopflow-execution/src/ops/task.rs:2472–2481`) calls `let wait = hold.wait().ok_or_else(|| refused(hold.refusal()))?;` and returns `Ok(TaskCompletion::Waiting { task, reply: format!("{label}: {wait}") })`. Consumed verbatim by:
  - `lf work complete <label>` stdout (`rust/loopflow/src/lf/commands/mutation.rs:174`).
  - `lf work complete <label> --json` (`mutation.rs:169` → `waves.rs:1219`) and server RPC `work.complete` (`write.rs:1365` → `waves.rs:1219`), producing `TaskCompleted { pending: Some(reply) }`.
  - Desktop Notice (`swift/LoopflowMac/Work/WorkWindow.swift:193`) and Mobile Notice (`swift/LoopflowiOS/WorkListView.swift:238`), which post `receipt.pending` verbatim. No Swift production code changes.
- **Absent / error states:** `CompletionHold::Closed(_)` returns `None` from `wait()`, so `QueuedCompletion::of` emits `Failed` with `hold.refusal()` and `task_complete` refuses with `hold.refusal()`. Mixed client/server versions degrade cleanly because both old and new strings are opaque display text.

## Boundaries & security

- **History check:** PR #2515 introduced `CompletionHold`/`QueuedCompletion`, #2542 kept queued completion visible after Run end, and #2552 (`e4fdfa`) unified `QueuedCompletion` copy across surfaces while explicitly deferring the PR-wait label exception. This task closes that final exception on an already-minimal model; no redesign warranted.
- **Security & scale:** Pure display-string change; no auth, secrets, outbound data, storage, or untrusted-input changes. `lf security-review` is not needed. Notice text is 3 characters shorter than before.

## What goes

Delete in this same change:
- `label: &str` argument on `CompletionHold::wait`.
- The documented PR-wait `<label>` exception in `docs/server.md:964–966`.
- Stale `"uses_the_work_path"` framing in `rust/loopflow-storage/src/sqlite/work_local.rs:205` (rename test to `queued_completion_follows_the_newest_current_pr_while_open`; `work_label == "sync"` on line 220 still verifies label resolution).

Exclusions:
- No shim for the old `"<label> will complete when…"` phrasing.
- No change to `Notice` using the Work label (not title) — tracked as an explicit reversible assumption in `.lf/scratch/questions.md`.
- No Swift production edits, no DTO schema changes, no migration.

## Passes

Implemented in `4852cfebba` with existing docs from `59b87165b7`. All nine focused Rust tests passed, including the CLI demo. Rust formatting and Swift parsing passed. Desktop and Mobile tests and screenshot inspection remain for gate and review.

## Visual Intent

No Swift production code or layout changes; one displayed string gets 3 characters shorter.

- **Chrome budget.** Unchanged: `WindowHeader` and `PaneHeader` keep existing heights and controls, and nothing is added or removed. The Workflow facet's completion line no longer repeats the Work name shown in `WindowHeader`.
- **Hierarchy.** Unchanged: Work title dominates, `Heading > Content > Control/Metadata` stays monotonic, and `sidebarFirstControl.minY == topRowStage.minY` is untouched. The completion line remains content-weight under the Machine evidence line.
- **Surfaces and themes.** Reuses existing `WorkFacet`, `Notice`, and tooltips with existing tones (`warning` only on failed completions; waiting stays neutral across all 24 themes). No new ink or controls.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect the Desktop Brief (`queuedWaiting`) and `workNoticeLeafWaiting` PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, plus iOS `notice-leaf-waiting-*` captures. Confirm the Notice wraps/truncates no worse than before and Brief → Workflow reads `Completes when PR #1979 merges` once under the title.

## Review targets

From the built concept review at `00538c9a36`. Docs only; no code, fixture, or test changes.

- **t1 — no doc calls `pending` the waiting sentence.** After this change "the waiting sentence" is `completion.sentence`; `pending` is `<label>: <sentence>`, as `docs/server.md:767` already says. Two lines still use the old description:
  - `docs/work.md:1769` — `While queued, \`pending\` holds the waiting sentence and \`children\` is empty.` Say it holds the reply `lf work complete` prints (`<label>: <sentence>`).
  - `docs/surfaces.md:1458` — `Mobile replaces the completion Notice with the Machine’s waiting sentence.` Say the Machine's reply, with the `LOO-12: Completes when PR #1979 merges` example if it helps.
  - Check: `rg -n "waiting sentence" docs` matches only lines that mean `completion.sentence`, or nothing.

## Deferred findings

For `ship-review`. None blocks this change.

- **d1 — the Notice names the Work differently from the Notice it replaces.** Mobile posts `Completed <shortName ?? identifier ?? title>` (`swift/LoopflowiOS/WorkListView.swift:233, 386`) and then replaces it, under the same key, with `pending`, which Rust labels `<path name | tracker identifier | short ID>` (`work_label`). They agree while a path name or identifier exists and part ways on a Work with neither (title versus short ID). Desktop's other triage Notices use `projection.title` (`WorkStore.swift:355`). Older than this Task; the `LOO-12: ` form makes the label read as a heading, so it shows more. Alternative: `pending` carries the bare sentence (then equal to `completion.sentence`) and each surface prefixes the name it already shows — two Swift production lines plus the CLI reply, and a later chance to drop `pending` for the `QueuedCompletion` the row already has. Separate outcome; reversible, since `pending` is opaque display text. Supersedes question 3 in `questions.md`. At HEAD, `swift/LoopflowTests/WorkFixtureTransport.swift` fakes `pending` from `node.displayName`, so Desktop tests pin the title form (`Resume after sleep: Completes when…`) that the Machine does not send for a labelled Work.
- **d2 — note.** `lf work show` prints `  completion: Completes when PR #1979 merges`. The key and sentence stutter, as `  completion: Completion is queued. …` already does. No action proposed.
