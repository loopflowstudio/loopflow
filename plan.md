# Count failed queued completion as Waiting (51272a)

Indivisible change, one PR: the status flip in Rust is wrong on its own, because
Desktop counts Waiting from *items*, not from the status.

## Problem

`lf work complete` is queued; later the PR is closed without merging, or
settlement records an error. Nothing retries on its own: the row needs a person
to publish again, abandon, or re-run `lf work complete`. Today it says
**Completion failed** in warning ink but stays Idle, so it is missing from the
Waiting chip, the top-bar Waiting count, **Next Waiting**, `lf ready`, Mobile's
Waiting page, and notifications.

## Observations (HEAD b58d39b4b5)

- `project_execution` (`rust/loopflow-execution/src/ops/machine_state.rs:353`)
  feeds `work_status(waiting_for_person)` from a person checkpoint or a blocked
  landing only. The completion sentence already becomes the row sentence when
  the Run is absent or Ended (`:367`).
- Flipping the status alone does **not** reach Desktop's chip, top bar,
  **Next Waiting**, or notifications. `collectWaiting`
  (`swift/LoopflowMac/Work/WorkTreeProjection.swift:730`) builds `WaitingItem`s
  from stops and blocked landings; `activity(in:)` counts only Work with an item
  ("Delegated waits without a visible stop do not count toward the chip"), and
  `AttentionNotificationService.changes` notifies per new item.
- Status alone *does* reach: sidebar/outliner rollups (`WorkScopes.Rollup`
  counts by status), the status mark, Mobile's Waiting page (server filters
  `status: [waiting]`, row text is `work.sentence`), Mobile Work-list counts,
  and `lf ready --json`.
- `lf ready` text (`print_state`, `rust/loopflow/src/lf/commands/machine.rs:141`)
  prints only checkpoints and blocked landings; a Work waiting for another
  reason would be listed with no line under its Machine.
- `lf work ls` (`ops/work.rs:339`) ignores this Machine's status for Work with
  no workspace, Session, Run, or checkpoint; a request-only failed Work reads
  Unstarted.
- Mobile has no system notifications (`UNUserNotificationCenter` is Desktop
  only). "Notifications" in the brief means Desktop.

## Design

### Rule (Rust, one place)

A failed queued completion waits for a person when no Run is in the way:

```rust
let completion_failed = matches!(run_state, None | Some(RunState::Ended))
    && facts.completion.as_ref().is_some_and(|c| c.status == QueuedCompletionStatus::Failed);
work_status(facts.held,
    person_checkpoint.is_some() || blocked_landing.is_some() || completion_failed, …)
```

Same gate as the existing `progress` sentence — compute once, use for both, so
"Waiting" and "the sentence says why" cannot drift. Consequences, all intended:

- Held → Stopped, as for every other wait.
- Run Running/Waiting → Working: someone restarted the Run to republish;
  the label stays in warning ink but no count and no alert mid-repair.
- Run Failed/Interrupted → Stopped/Failed stands; that is the more specific
  thing to fix and already draws attention.
- Ended Run with a CI incident + failed completion → Waiting (person wait
  outranks `ci_failed`, same as a checkpoint does today).
- `failed` stays `false`; `status_word` is "Waiting". No wire shape change, no
  protocol bump: `status` and `completion` already travel.

"Ready to complete" and "Completes on merge" stay Idle.

### Clients list the reason (no second predicate)

Clients keep today's pattern: *if Rust says Waiting, list everything on the row
a person must clear*. The new reason is `status == .waiting &&
completion?.status == .failed`. It can only over-include when the Work is
already Waiting for a checkpoint or landing, where showing the failed
completion too is true.

- **Shared Swift** (`swift/Loopflow/Services/CheckpointReply.swift`, beside
  `waitingStops`): `WorkExecution.failedCompletion: QueuedCompletion?` carrying
  that guard, used by Desktop and Mobile.
- **Desktop** `WaitingItem` gains
  `.completion(work: WorkId, machine: String, sentence: String)` with
  `ID.completion(machine:work:)`. `collectWaiting` appends it after stops and
  landings. That alone makes the chip, top-bar count and popover, Repositories
  Waiting list, portfolio `.waiting` filter, **Next Waiting**, and the
  notification (title = Work title, body = completion sentence, once per new
  item, baseline after reconnect) work through existing code. Switch sites:
  `openWaiting` focus `.companion` (as landing); top-bar detail = machine name
  (as landing); Repositories row shows `MetaText(item.sentence)`, no Reply.
- **Mobile** `MobileReadyDetail`: one `Text(completion.sentence)` row beside the
  blocked-landing rows. List row already shows the sentence.
- **CLI** `print_state` (ready): print `  {label}{attended}: {completion.sentence}`
  when the completion is Failed. Update the `lf ready` doc comment:
  checkpoints, blocked landings, and failed completions.
- **`lf work ls`**: add `|| state.completion.is_some()` to the local-status
  filter so a request-only Work reads Waiting rather than Unstarted.

### Failure and recovery

The item clears by the same paths that clear the label: a replacement PR
publishes (hold → "Completes on merge", Idle), the retry settles, the Task is
reopened/abandoned/ended. Starting a Run drops it from Waiting while the Run
lives; if the Run ends and the PR is still closed it returns, and since the
item id was absent in between, Desktop notifies again — correct, it still
needs someone.

## Demo

Task LOO-12 with open PR #1979, Run ended. `lf work complete LOO-12` → row reads
**Completes on merge**, Idle. Close the PR on GitHub without merging. After
re-sync: Desktop Waiting chip and top-bar count go up by one, a notification
"LOO-12 … / PR #1979 was closed without merging; publish again or abandon the
Task" arrives, **Next Waiting** opens LOO-12, Mobile's Waiting page lists it,
and `lf ready` prints the sentence. `lf work reopen LOO-12` clears all of them.

## Verify (headless)

- `cargo test -p loopflow-execution --lib ops::machine_state::` —
  `queued_completion_replaces_run_end_until_reopened`: closed PR → `Waiting`,
  `status_word == Some("Waiting")`, `!failed`; add a Running-Run-with-closed-PR
  read → `Working`. `observed_execution_retains_a_request…`: stuck → `Waiting`.
  `work_status` table is unchanged (the new input folds into `person_wait`).
- `lf ready` text: extend the nearest `machine_commands`/`served_reads` test
  that already reads `status: [Waiting]` to expect the completion sentence.
- Swift: `WorkPortfolioTests.queuedCompletionSurvives…` — the "CLI" fixture row
  becomes `status: waiting`; expect `failed.activity.waiting == 1`, a
  `.completion` item in `projection.waiting`, and the parent rollup to count it.
  `WorkAttentionTests` — one notification when the item appears, none on the
  baseline report. `WorkDesktopNavigationTests.waitingShortcutVisits…` — the
  shortcut also visits the completion item.
- DTO fixtures in `tests/fixtures/dto/` that pair `"Completion failed"` with
  `"status": "idle"` and no live Run move to `"waiting"` / `"Waiting"`.

## Delete — do not maintain

- Assertions that pin failed completion to Idle: `machine_state.rs:1209`,
  `:1237`; `WorkPortfolioTests.swift:43` (`status == .idle`).
- Nothing else; no shim or flag. Must survive: warning ink on the label, the
  label on Working/Stopped rows, "Completes on merge" staying quiet.

## Slices (riskiest first)

1. Rust rule + tests; DTO fixtures.
2. Desktop `WaitingItem.completion` + shared `failedCompletion`; attention,
   portfolio, navigation tests.
3. `lf ready` text line, `lf work ls` filter.
4. Mobile detail row.
5. Screenshots; release note only if the fixture/wire review finds an upgrade
   step (none expected: old clients already decode `waiting`).

## Visual Intent

- **Chrome budget.** No new chrome. One more row in existing lists (top-bar
  Waiting popover, Repositories Waiting, Mobile Waiting detail). Nothing folded.
- **Hierarchy.** Unchanged: Work title over the sentence. The row's status mark
  becomes the existing Waiting mark; the **Completion failed** label keeps
  warning ink and is not duplicated by a second badge.
- **Surfaces and themes.** Reuse `CheckpointCard`, `MetaText`, `MetaLine`,
  `StatusDot(.filled(.warning))`, `FilterChip`. No new color; green untouched.
- **Visual verification.** Re-render `LoopflowMac.WorkWindowView · Completion
  failed` and `· Queued completion rows` via
  `uv run python scripts/loopflow-dev.py screenshots`, inspect in Loopflow Dark,
  Loopflow Light, Terracotta; Simulator capture of Mobile Waiting detail.

## Placement

Wave `flow`, this Task, `desktop` flow (already running on it). No follow-ups
required.
