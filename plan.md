# 958e9a — Align waiting completion Notice label across Desktop, Mobile, and CLI

Single indivisible PR: Rust completion return and `TaskCompleted.pending` wire value, CLI stdout composition, Swift `TaskCompletionReceipt` composition on Desktop and Mobile, `WorkFixtureTransport` alignment, pinned DTO/schema fixtures, docs, and screenshot verification.

## Outcome & demo

Each surface names a queued-completion Work the same way it names that Work everywhere else, while Rust stays the sole author of the wait sentence (`CompletionHold::wait`):

| Surface | Unnamed, unticketed leaf `"Update the guide"` (`a1d142`, PR #912) | Named or ticketed leaf (`LOO-12`, `"Resume after sleep"`, PR #1979) |
|---|---|---|
| `lf work complete` stdout | `a1d142: Completes when PR #912 merges` | `LOO-12: Completes when PR #1979 merges` |
| `lf work complete --json` / `work.complete` `pending` | `"Completes when PR #912 merges"` | `"Completes when PR #1979 merges"` |
| Desktop Notice (`Work.displayName`) | `Update the guide: Completes when PR #912 merges` | `Resume after sleep: Completes when PR #1979 merges` |
| Mobile Notice (`MobileWorkRow.noticeName`) | `Update the guide: Completes when PR #912 merges` | `LOO-12: Completes when PR #1979 merges` |

**Headless acceptance check (demo):**

```bash
U=$(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /')
env $U cargo test -p loopflow --lib pr_tests::task_complete_queues_an_open_leaf_and_reports_it_on_show < /dev/null
env $U cargo test -p loopflow --test dto_fixtures work_completed_requires_pending_even_when_done < /dev/null
env $U cargo test -p loopflow --lib server::schema::tests::the_checked_in_schema_is_what_describe_prints < /dev/null
scripts/test_desktop.sh --filter 'DTOFixtureTests|WorkDesktopNavigationTests|WorkPortfolioTests|DesignDisciplineTests|DesignRatchetTests'
```

And on iOS Simulator: `WorkFeedTests` queued-completion tests (including unnamed/unticketed leaf) plus rendered screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

Real-CLI check per `.lf/qa/pr-states.md`: private `HOME` + stand-in `gh`, unnamed unticketed leaf with an open PR; run `lf work complete <id>` and `lf work complete <id> --json`, verifying stdout prints `<short-id>: Completes when PR #<n> merges` while `--json` `pending` equals `execution.completion.sentence` (`Completes when PR #<n> merges`).

## Noun inventory

| Noun | Disposition | Reason / replacement |
|---|---|---|
| `TaskCompletion::Waiting.reply` | `deleted` | Pre-baked `format!("{label}: {wait}")` leaked CLI `work_label` into Desktop/Mobile wire responses. Replaced by `label` + `wait`. |
| `TaskCompletion::Waiting { task, label, wait }` | `survives` | Carries the CLI label alongside the bare wait sentence so CLI stdout stays `<label>: <wait>` while `task_completed` emits bare `wait`. |
| `TaskCompleted.pending: Option<String>` | `survives` | Wire receipt field distinguishing queued (`Some(wait)`) from finished (`None`) without changing wire shape or bumping protocol revision. Value now matches `WorkExecution.completion.sentence`. |
| `CompletionHold::wait` | `survives` | Single Rust source of truth for wait wording (`Completes when …`). |
| `TaskCompletionReceipt.waiting(naming:)` | `survives` | One shared Swift formatter (`"\(name): \($0)"`) in `Loopflow` so Desktop and Mobile never drift on `"<name>: <sentence>"`. |
| `Work.displayName` | `survives` | Existing Desktop Work label (`shortName` else `title`) used in sidebar, `WindowHeader`, `Completed`, and failure Notices. |
| `MobileWorkRow.noticeName` | `survives` | Existing Mobile Notice label (`shortName ?? identifier ?? title`) used in `Completed`, `EndingQuestion`, and failure Notices. |
| `QueuedCompletion` (`WorkExecution.completion`) | `survives` | The standing queued state. `pending` is its `sentence` at request time; the two strings must be equal. |
| CLI `work_label` / Desktop `Work.displayName` / Mobile `noticeName` | `survive` | Three per-surface naming rules by recorded direction; none may cross the wire inside a sentence. |
| `AbandonOutcome.label` | `survives (deferred)` | Same CLI-label-on-the-wire shape, decoded and unread in Swift; see `## Deferred findings`. |
| `WorkFixtureTransport` `displayName`-prefixed `pending` | `deleted` | Masked the real Machine bug in Desktop tests and offscreen snapshots; replaced with bare `"Completes when \(wait)"`. |

**Migration-only pieces:** None. No SQLite migration and no protocol revision bump (probed `scripts/check_repo_rules.py`: `_wire_shape()` ignores `"description"` annotations in `server_schema.json`, so updating the `pending` doc comment keeps wire shape identical at revision 83 / min 82).

## Source of truth & affected surfaces

- **Canonical sentence author:** `CompletionHold::wait()` in `rust/loopflow-model/src/delivery.rs` (`Completes when its pull request opens and merges`, `Completes when PR #<n> merges`, `Completes when its pull request merges`). Unchanged.
- **Invariant:** while queued, `TaskCompleted.pending == WorkExecution.completion.sentence` on the next read. Tests assert the equality, not two copies of the literal.
- **Rust op:** `task_complete` in `rust/loopflow-execution/src/ops/task.rs` returns `TaskCompletion::Waiting { task, label, wait }` instead of `{ task, reply }`.
- **CLI plain output:** `rust/loopflow/src/lf/commands/mutation.rs` prints `writeln!(io.output, "{label}: {wait}")?`. Unchanged user-visible output (guarded by `pr_tests.rs` and `task_graph_launch_tests.rs:225`).
- **CLI `--json` & Machine server `work.complete`:** `rust/loopflow/src/lf/commands/waves.rs` (`task_completed`, called by both `mutation.rs` and `write.rs`) maps `Waiting { task, wait, .. }` to `TaskCompleted { pending: Some(wait), .. }` and updates `TaskCompleted.pending`'s doc comment. `tests/fixtures/dto/work_completed.json` and `tests/fixtures/dto/server_schema.json` pin this contract.
- **Loopflow Desktop:** `swift/LoopflowMac/Work/WorkWindow.swift` (`write`, `.end(.complete)` branch) posts `Notice(text, key: "complete-\(id.rawValue)")` from `receipt.waiting(naming: work.displayName)`. `work` is already unwrapped via `guard let work else { throw Self.triageUnavailable }`.
- **Loopflow Mobile:** `swift/LoopflowiOS/WorkListView.swift` (`WorkFeed.answer`, `.complete` branch — the single path behind swipe **Complete**, `···` **Complete Work**, and Review's **Open merged** **Complete**) posts `Notice(text, key: key, action: action)` from `try result.decode(TaskCompletionReceipt.self).waiting(naming: row.noticeName)`. Replaces the optimistic `"Completed \(row.noticeName)"` Notice under the exact same name and key.
- **Test transport:** `swift/LoopflowTests/WorkFixtureTransport.swift` (`completeWork`) returns `TaskCompletionReceipt(pending: "Completes when \(wait)", children: [])`, matching real Machines. Drop unused `node` binding (`guard works[work] != nil`).
- **Absent & error states:**
  - `pending == nil`: Task completed; `waiting(naming:)` returns `nil`, Desktop marks ended / offers Undo or Reopen, Mobile keeps `"Completed \(row.noticeName)"`.
  - Refused completion (`conflict`, GitHub unreachable, PR closed, open children): unchanged error path; no `TaskCompleted` returned and nothing queued.
  - Decode failure on Mobile: existing `catch` posts `"Couldn't read the completion result"`.
  - Mixed client/server versions (no protocol bump): new app + old Machine briefly shows `<name>: <label>: <sentence>` in a 6 s Notice; old app + new Machine shows `<sentence>` without a name. No decode failure or state divergence.

## Boundaries & security

- **Latency & scale:** Zero extra RPCs, queries, or allocations on the hot path; string composition moves from Rust (`task_complete`) to the rendering boundary (CLI stdout or Swift Notice).
- **Long-title wrapping:** Probed `swift/Loopflow/Services/Notice.swift` and `NoticePresentation.swift`. `NoticePill` renders `Text(notice.text).lineLimit(3)` inside `NoticeLayout` (bounded to window width minus `2 * Spacing.xl` on Desktop, screen width minus `2 * Spacing.md` on iPhone). Typical titles + wait sentence fit in 1–2 lines without truncation; verify an 80+ character title in screenshots before deciding if caller-side title truncation is ever needed.
- **Security and privacy:** No changes to auth, secrets, credentials, sandboxes, telemetry, outbound data, or untrusted input handling. `lf security-review` is not required.

## What goes

**Deleted / replaced in this change:**
- `TaskCompletion::Waiting.reply` field and Rust-side `format!("{label}: {wait}")` in `rust/loopflow-execution/src/ops/task.rs`.
- `node.displayName` prefixing in `swift/LoopflowTests/WorkFixtureTransport.swift:440` (keep publishing vs open wording split and `conflict` refusal).
- Stale `"INF-123: Completes when PR #912 merges"` in `tests/fixtures/dto/work_completed.json` and `swift/LoopflowTests/DTOFixtureTests.swift`.
- Stale `<label>: <sentence>` wire wording in `docs/server.md:768`, `docs/surfaces.md:1419,1466`, `docs/work.md:1811-1813`, and `release/unreleased/protocol-72-pending-completion.md`.

**Explicit exclusions (out of scope):**
- Unifying Desktop (`displayName`) and Mobile (`noticeName`) Work naming across other Notices.
- Replacing `TaskCompleted.pending: Option<String>` with a `QueuedCompletion` struct (wire break).
- `AbandonOutcome.label` (decoded and unused in Swift; separate concern).
- Desktop multi-select waiting-leaf batch behavior (first in sidebar order wins; unchanged).

## Passes

### Pass 1 — Rust wire contract, CLI output, and pinned schema/DTO

1. Update `TaskCompletion::Waiting` to `{ task, label, wait }` in `rust/loopflow-execution/src/ops/task.rs`.
2. Update `rust/loopflow/src/lf/commands/mutation.rs` to print `"{label}: {wait}"`.
3. Update `TaskCompleted.pending` doc comment ("The wait sentence for a queued request, the same string as `WorkExecution.completion.sentence`; null once completed") and `task_completed` mapping in `rust/loopflow/src/lf/commands/waves.rs`.
4. Update `tests/fixtures/dto/work_completed.json` (`"pending": "Completes when PR #912 merges"`), regenerate `tests/fixtures/dto/server_schema.json` via `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
5. Update Rust tests:
   - `rust/loopflow-execution/src/ops/task/tests.rs` (`queued_completion_follows_publication_without_a_retry`: assert `label` and bare `wait`).
   - `rust/loopflow/tests/work/pr_tests.rs` (`task_complete_queues_an_open_leaf_and_reports_it_on_show`: stdout keeps `INF-123: ...`; JSON `pending` is asserted equal to `execution.completion.sentence` read back from `lf work show INF-123 --json`).
   - Keep `rust/loopflow/tests/work/task_graph_launch_tests.rs:225` unchanged (CLI stdout regression check).
6. Run focused Rust tests + `uv run python scripts/check_repo_rules.py` to confirm schema sync and no protocol-bump violation.

### Pass 2 — Swift composer, Desktop & Mobile call sites, tests, docs, and screenshots

1. Add `TaskCompletionReceipt.waiting(naming:)` as an extension in `swift/Loopflow/Models/WorkScopes.swift`, beside `WorkEnding.question(issue:openChildren:)` (ending wording that takes a Work name). `Models/Contract/WorkContract.swift` stays a pure wire mirror.
2. Update `swift/LoopflowMac/Work/WorkWindow.swift:193` to use `receipt.waiting(naming: work.displayName)`.
3. Update `swift/LoopflowiOS/WorkListView.swift:238` to use `.waiting(naming: row.noticeName)`.
4. Update `swift/LoopflowTests/WorkFixtureTransport.swift:440` to emit bare `"Completes when \(wait)"`.
5. Update and add Swift tests:
   - `swift/LoopflowTests/DTOFixtureTests.swift`: assert bare `receipt.pending` and `receipt.waiting(naming:)`.
   - `swift/LoopflowTests/WorkDesktopNavigationTests.swift`: keep `fixture-6` test (now proving `WorkWindow` composes `displayName`); add test covering an unnamed, unticketed leaf (`shortName: nil, tracker: nil`) showing `<title>: Completes when PR #1979 merges` and an unnamed ticketed leaf showing `<title>: ...` (not tracker ID).
   - `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift:533`: `"Resume after sleep: Completes when PR #1979 merges"` remains exact (now composed by `WorkWindow` for unnamed ticketed Work `LOO-12`).
   - `swift/LoopflowTests/WorkPortfolioTests.swift:32`: update synthetic Notice example to `"Docs: Completes when PR #1979 merges"`.
   - `swift/LoopflowiOSTests/WorkFeedTests.swift`: send bare sentence in `server.queueCompletion(...)` at L1488 and L1715 (`LOO-2` test expects `"LOO-2: Completes when PR #912 merges"`); add a test for an unnamed, unticketed leaf (`shortName: nil, identifier: nil`) proving Mobile replaces `"Completed <title>"` with `"<title>: Completes when PR #912 merges"`, never a short ID, plus a long-title capture check.
6. Verify docs already updated ahead of implementation (`docs/server.md`, `docs/surfaces.md`, `docs/work.md`, `release/unreleased/protocol-72-pending-completion.md`) still match the implemented behavior.
7. Run Swift tests (Desktop + iOS), `DesignDisciplineTests|DesignRatchetTests`, and render & inspect screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Docs

Updated ahead of implementation:

- `docs/server.md` — `work.complete` `TaskCompleted.pending` wire contract (bare wait sentence matching `WorkExecution.completion.sentence`, per-surface label prefixing).
- `docs/surfaces.md` — Desktop Notice example and naming rule (short name or title) and Mobile Notice examples and naming rule (short name, tracker identifier, or title).
- `docs/work.md` — `lf work complete` plain stdout (`<label>: <sentence>`) vs `--json` `pending` (bare wait sentence matching `execution.completion.sentence`).
- `release/unreleased/protocol-72-pending-completion.md` — `pending` wire value and Desktop/Mobile Notice formatting.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. The existing Desktop bottom `NoticeView` and Mobile edge `NoticeView` carry one changed text string (`<name>: <sentence>`).
- **Hierarchy.** Unchanged; monotonic `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` untouched. In the Notice, the Work's surface name leads and the wait sentence follows the colon, matching the row the eye just acted on.
- **Surfaces and themes.** Reuses `Notice`, `NoticeCenter`, `NoticeView`, and `NoticePill` as they are (`.surfaceElement` fill, `palette.border` hairline, `Typography.text`). No new primitive, color, or semantic tint; the waiting Notice stays neutral across all 24 bundled themes.
- **Visual verification.** Render and inspect Desktop's `workNoticeLeafWaiting` screenshot via `uv run python scripts/loopflow-dev.py screenshots` and iOS's `notice-leaf-waiting-*` captures in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`. Inspect one long-title waiting Notice on iPhone (375 pt) to verify `NoticePill`'s `lineLimit(3)` wraps cleanly without clipping the wait sentence.

## Deferred findings

From the plan-stage concept review (`.lf/scratch/concept-review.html`); none block this change.

1. **`pending` is a string slice of `QueuedCompletion`.** The receipt could carry `completion: QueuedCompletion | null` and retire the noun. Separate outcome; costs a breaking protocol revision for no visible change. Fold into the next bump made for another reason.
2. **Receipt meaning changes at revision 83 with no bump (challenged constraint, kept).** Phone and Machine update at different times: new app + old Machine shows `<name>: <label>: <sentence>`, old app + new Machine shows a nameless sentence, 6 s each, no state divergence.
3. **`AbandonOutcome.label`** carries the CLI label on the wire, Swift never reads it, and `WorkFixtureTransport.abandonWork` substitutes `node.displayName`. Separate small outcome: delete the Swift field and fixture value; wire removal needs a bump.
4. **Desktop multi-select batch Notice.** In `WorkWindow.write` one `waiting` Notice overrides the rest: other queued leaves and a completed parent's `Completed … Reopen` Notice go unshown. Separate outcome (count form or one Notice per outcome).
5. **Note:** Mobile posts `Completed <name>` before the receipt says the leaf only queued; briefly untrue on a slow Machine.
6. **Note:** `TaskCompletion::Waiting` and `Done` both carry `task` and `label`; a struct with an outcome enum would say it once.
