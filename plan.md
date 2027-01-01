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
cargo test -p loopflow-storage --lib sqlite::work_local::
cargo test -p loopflow-execution --lib ops::machine_state::
cargo test -p loopflow-execution --lib ops::task::tests::
cargo test -p loopflow --test dto_fixtures
cargo test -p loopflow --lib server::schema::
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
  - `lf work complete <label> --json` (`mutation.rs:169` → `waves.rs:1219`) and server RPC `work.complete` (`write.rs:1365` → `waves.rs:1219`), producing `TaskCompleted { pending: Some(wait) }`.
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

Single end-to-end pass (change is ~40 lines and every fixture/test pins the same strings):

1. **Rust model & completion op:**
   - `rust/loopflow-model/src/delivery.rs`: drop `label: &str` from `CompletionHold::wait`, return bare `"Completes when …"` sentences; update `QueuedCompletion::of` to call `hold.wait()`; update unit tests (lines 186–205) and add a `CompletionHold::Open(None)` assertion so all three wait variants are pinned.
   - `rust/loopflow-execution/src/ops/task.rs`: rename `TaskCompletion::Waiting.wait` to `reply` (`:2412`); call `hold.wait()` at line 2473 and compose `reply: format!("{label}: {wait}")` at line 2480.
   - `rust/loopflow/src/lf/commands/mutation.rs:174` and `waves.rs:1219`: destructure `reply` instead of `wait`; no formatting at either site.
   - `rust/loopflow/src/lf/commands/waves.rs:1170`: the `pending` doc comment says "Waiting sentence for a queued request", which is now `completion.sentence`, not this field. Reword to "Reply naming the Work for a queued request, null once completed." and regenerate the pinned description with `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json` (`:16853`; annotation only, no wire-shape or revision change).
2. **Rust tests & DTO fixtures:**
   - `rust/loopflow-storage/src/sqlite/work_local.rs:205, 222`: rename test; expect `"Completes when PR #2 merges"`.
   - `rust/loopflow-execution/src/ops/machine_state.rs:1220`: expect `"Completes when PR #1979 merges"`.
   - `rust/loopflow-execution/src/ops/task/tests.rs:3153, 3176`: destructure `reply` at `:3146`; expect `"WORK-1: Completes when its pull request opens and merges"` (reply) and `"Completes when PR #1979 merges"` (snapshot sentence).
   - `rust/loopflow/tests/work/pr_tests.rs:1449–1482`: split `waiting` into `reply = "INF-123: Completes when PR #912 merges"` (for `complete` stdout and `receipt["pending"]`) and `sentence = "Completes when PR #912 merges"` (for `detail[field]["completion"]["sentence"]`, `  completion: {sentence}`, and `status.matches(sentence).count() == 1`).
   - `rust/loopflow/tests/work/task_graph_launch_tests.rs:225, 3854, 3936`: labelled reply at `:225` (`"INF-123: Completes when its pull request opens and merges"`), bare wire sentence at `:3854` and `:3936` (`"Completes when PR #42 merges"`).
   - `tests/fixtures/dto/contract_work_executions.json:47, 60`: bare `"Completes when PR #1979 merges"`.
   - `tests/fixtures/dto/work_completed.json:30`: labelled `"INF-123: Completes when PR #912 merges"`.
3. **Swift test pins (no Swift production changes):**
   - `swift/LoopflowTests/DTOFixtureTests.swift:22` (`"INF-123: Completes when PR #912 merges"`).
   - `swift/LoopflowTests/WorkFixtureTransport.swift:438` (`"\(node.displayName): Completes when \(wait)"`).
   - `swift/LoopflowTests/WorkPortfolioTests.swift:32, 37` (`"LOO-12: Completes when PR #1979 merges"`, `"Completes when PR #1979 merges · Desk"`).
   - `swift/LoopflowTests/WorkDesktopNavigationTests.swift:1069` (`"fixture-6: Completes when PR #1979 merges"`).
   - `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift:529` (`"Resume after sleep: Completes when PR #1979 merges"`).
   - `swift/LoopflowiOSTests/WorkFeedTests.swift:1488, 1715` (`"LOO-1: Completes when PR #912 merges"`, `"LOO-2: Completes when PR #912 merges"`).
4. **Docs (edited in place):**
   - `docs/server.md`: clarified `TaskCompleted.pending` (`:765–769`) as the `<label>: <sentence>` reply; removed the PR-wait `<label>` exception sentence and updated the `QueuedCompletion` table row to the bare `"Completes when …"` variants (`:961–970`).
   - `docs/work.md`: updated the `lf work complete` example reply to `LOO-12: Completes when PR #1979 merges` and updated the `lf work show` sentence to quote `Completes when PR #1979 merges` directly (`:619–629`).
   - `docs/surfaces.md`: updated the Desktop Notice example to `LOO-12: Completes when PR #1979 merges` (`:1410–1412`).
5. **Verify:**
   - Focused Rust tests listed in Outcome & demo (`cargo test -p loopflow-model --lib delivery::`, `loopflow-storage`, `loopflow-execution`, `dto_fixtures`), plus empty `rg -n "will complete when" rust swift docs tests`.
   - CLI suites under `rust/loopflow/tests/work/` and Swift suites (`DTOFixtureTests`, `WorkPortfolioTests`, `WorkDesktopNavigationTests`, `OffscreenSnapshotHarnessTests`, iOS `WorkFeedTests`) run via `gate`/CI (and focused `scripts/test_desktop.sh` / screenshot check on Desktop).

## Visual Intent

No Swift production code or layout changes; one displayed string gets 3 characters shorter.

- **Chrome budget.** Unchanged: `WindowHeader` and `PaneHeader` keep existing heights and controls, and nothing is added or removed. The Workflow facet's completion line no longer repeats the Work name shown in `WindowHeader`.
- **Hierarchy.** Unchanged: Work title dominates, `Heading > Content > Control/Metadata` stays monotonic, and `sidebarFirstControl.minY == topRowStage.minY` is untouched. The completion line remains content-weight under the Machine evidence line.
- **Surfaces and themes.** Reuses existing `WorkFacet`, `Notice`, and tooltips with existing tones (`warning` only on failed completions; waiting stays neutral across all 24 themes). No new ink or controls.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect the Desktop Brief (`queuedWaiting`) and `workNoticeLeafWaiting` PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, plus iOS `notice-leaf-waiting-*` captures. Confirm the Notice wraps/truncates no worse than before and Brief → Workflow reads `Completes when PR #1979 merges` once under the title.

## Deferred findings

For `ship-review`. None blocks this change.

- **d1 — the Notice names the Work differently from the Notice it replaces.** Mobile posts `Completed <shortName ?? identifier ?? title>` (`swift/LoopflowiOS/WorkListView.swift:233, 386`) and then replaces it, under the same key, with `pending`, which Rust labels `<path name | tracker identifier | short ID>` (`work_label`). They agree while a path name or identifier exists and part ways on a Work with neither (title versus short ID). Desktop's other triage Notices use `projection.title` (`WorkStore.swift:355`). Older than this Task; the `LOO-12: ` form makes the label read as a heading, so it shows more. Alternative: `pending` carries the bare sentence (then equal to `completion.sentence`) and each surface prefixes the name it already shows — two Swift production lines plus the CLI reply, and a later chance to drop `pending` for the `QueuedCompletion` the row already has. Separate outcome; reversible, since `pending` is opaque display text. Supersedes question 3 in `questions.md`.
- **d2 — note.** `lf work show` prints `  completion: Completes when PR #1979 merges`. The key and sentence stutter, as `  completion: Completion is queued. …` already does. No action proposed.
