# Clean up QueuedCompletion wire sentences (e4fdfa)

Indivisible change, one PR, copy and CLI simplification only. No protocol bump,
no schema change, no Swift production code edits.

## Outcome & demo

Every surface shows a `QueuedCompletion` sentence beside the Work it belongs to:
under the Work title in Desktop (**Brief → Workflow**, **Waiting** popover
`CheckpointCard`, **Repositories → Waiting**, notifications), after `LABEL:` in
`lf ready`, under `completion:` in `lf work show`, and beneath the Work title in
Mobile (**Waiting** list and detail). So the wire-sentence rule is:

**A `QueuedCompletion` sentence names its Work only inside a command to run**
(except `CompletionHold::wait`, which doubles as the standalone `lf work complete`
reply and Desktop/Mobile Notice).

In `rust/loopflow-model/src/delivery.rs` (`QueuedCompletion::of`), update the two
non-PR branches:

| Recorded state | `status` | `word` | `sentence` |
|---|---|---|---|
| PR publishing or open | `waiting` | `"Completes on merge"` | unchanged: `<label> will complete when PR #<n> merges` (or `when its pull request opens and merges`) |
| PR closed without merging | `failed` | `"Completion failed"` | unchanged: `PR #<n> was closed without merging; publish again or abandon the Task` |
| No PR hold, recorded error | `failed` | `"Completion failed"` | `Could not complete: <error>. Retry: lf work complete <label>` |
| No PR hold, no error | `waiting` | **`"Completion queued"`** | `Completion is queued. Finish now: lf work complete <label>` |

`status` values do not change, so Waiting counts, warning ink, and filters stay
identical.

Why the no-hold, no-error row changes both `word` and `sentence`: this state only
exists while `work_local.completion_request IS NOT NULL` (recorded at Run end or
by `lf work complete` before settlement finishes, or lingering after an
interrupted settlement). `"Ready to complete; run lf work complete <label>"`
tells someone to ask for what is already queued and is misleading on a parent
with open children. `"Completion queued"` (17 chars, same length as
`"Ready to complete"`) and `"Completion is queued. Finish now: lf work complete <label>"`
state the recorded fact while keeping the command as an explicit push-through
offer.

### Headless acceptance demo

```text
$ lf ready
Laptop
  LOO-12: Could not complete: tracker offline. Retry: lf work complete LOO-12
  LOO-14: PR #1979 was closed without merging; publish again or abandon the Task
```

Automated check proving the end-to-end wire + CLI slice:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration task_list_cli::failed_queued_completion < /dev/null
```

Checks the full JSON sentence and the exact `lf ready` line against the stored Work label.

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `QueuedCompletion` (`status`, `word`, `sentence`) | `survives` | Wire DTO carrying the single Rust-authored completion status, short label, and sentence to CLI, Desktop, and Mobile. Shape unchanged. |
| `QueuedCompletionStatus` (`waiting`, `failed`) | `survives` | Distinguishes passive queued state (neutral, leaves Work status unchanged) from failed completion (warning ink, promotes idle/ended Work to Waiting). |
| `CompletionHold` (`Opening`, `Open`, `Closed`) | `survives` | Models live/closed PR holds that outrank stale settlement errors and produce standalone `lf work complete` wait/refusal copy. `wait(label)` serves both that reply and the wire sentence; see Deferred findings. |
| `CompletionReason::Queued` | `survives` | Forwards `QueuedCompletion.sentence` into `actions.reason`, `next_move.reason`, and `condition.reason` on `lf work show`/`ls`/`pane`. |
| `print_state` label `strip_prefix` branch (`machine.rs`) | `deleted` | Workaround that existed solely to strip the leading `{label} ` that `QueuedCompletion::of` baked into settlement errors. |
| `"Ready to complete"` word & `"<label> is ready to complete; run …"` sentence | `deleted` | Replaced in place by `"Completion queued"` and `"Completion is queued. Finish now: lf work complete <label>"`; no alias or client fallback. |
| `"<label> could not complete: …"` leading-label prefix | `deleted` | Replaced in place by `"Could not complete: <error>. Retry: lf work complete <label>"`. |

Migration-only pieces: none (no SQLite tables, columns, indexes, or wire fields
change).

## Source of truth & affected surfaces

- **Canonical source:** `work_local.completion_request` + `work_local.completion_error`
  joined with the Task's current `pull_requests` hold in
  `rust/loopflow-storage/src/sqlite/task_details.rs` (`task_deliveries_in`),
  constructed exclusively via `QueuedCompletion::of` in
  `rust/loopflow-model/src/delivery.rs`.
- **Absent & error states:**
  - No pending request or non-open Task → `completion: null`.
  - Current PR hold (`Opening` / `Open` / `Closed`) takes precedence over an
    older `completion_error`.
  - `completion.status == "failed"` with no active Run and no higher-priority
    hold promotes `WorkExecution.status` to `waiting` (`failed: false`) and
    sets `WorkExecution.sentence = completion.sentence`.
  - `completion.status == "waiting"` leaves `WorkExecution.status` unchanged;
    at Run end or with no Run (and no active PR repair) `WorkExecution.sentence`
    adopts `completion.sentence`.
- **Affected consumers (all render `word` / `sentence` verbatim):**
  - **CLI:** `lf ready` (`rust/loopflow/src/lf/commands/machine.rs` `print_state`),
    `lf machine state --json`, `lf work show` / `ls` / `pane` / `status`
    (`rust/loopflow/src/lf/commands/work.rs`, `waves.rs`, `bin/lf.rs`,
    `rust/loopflow-execution/src/ops/task_actions.rs`).
  - **Desktop (`swift/LoopflowMac/`):** Sidebar & All Work **State** column &
    Brief → **Children** (`QueuedCompletion.fact` / `OutlinerTablePalette.applyDetail`),
    **Brief → Workflow** (`WorkDetailView`), **Waiting** popover `CheckpointCard`
    (`WorkTopBarView`), **Repositories → Waiting** (`RepositoryWaiting`), tooltips
    (`completionHelp`), and notifications (`AttentionNotificationService`). Zero
    Swift production edits required.
  - **Mobile (`swift/LoopflowiOS/`):** **Waiting** list & detail
    (`MobileReadyView` via `WorkExecution.failedCompletion`). Zero Swift
    production edits required.
  - **Docs:** `docs/server.md`, `docs/surfaces.md`, `docs/work.md`.

## Boundaries & security

- **Wire contract:** Zero schema changes; `git diff -- tests/fixtures/dto/server_schema.json`
  must stay empty. Older clients display the new `word`/`sentence` verbatim
  with no compatibility shim.
- **Latency / scale / recovery:** Unchanged; same SQL queries, indexes, and
  JSON payload sizes (`"Completion queued"` is 17 chars, identical to
  `"Ready to complete"`).
- **Security & privacy:** `lf security-review` not needed — copy-only change
  with no auth, secrets, outbound data, credential forwarding, or untrusted
  input changes.

## What goes

**Deleted in this change:**
- `if let Some(detail) = completion.sentence.strip_prefix(&format!("{label} "))`
  branch and its comment in `rust/loopflow/src/lf/commands/machine.rs` (`print_state`).
- Every occurrence of `"Ready to complete"`, `"is ready to complete; run lf work complete"`,
  and `"<label> could not complete:"` across Rust source/tests, DTO fixtures,
  Swift test fixtures, and docs.

**Out of scope / kept as-is:**
- `CompletionHold::wait(label)` keeps its leading `<label>` because the same
  string is returned directly by `lf work complete` and displayed in
  Desktop/Mobile Notices (`TaskCompletion::Waiting`), where no enclosing title
  names the Work (see `.lf/scratch/questions.md` #2).
- `CompletionSettlement::WaitingForChildren` silently clearing a parent's
  pre-existing completion request at PR merge is behavior, not copy
  (`.lf/scratch/questions.md` #5).
- `release/unreleased/`: not needed (no upgrade step).

## Passes

Built in `3b6ff3daec` with docs in `a332cb8b6d`. Six Rust tests, four Desktop tests, the Mobile Waiting test on iOS 26.2, and the isolated parent demo passed. Both CLI and DTO tests use Cargo’s `integration` target.

Built concept review at `478843a547` (`.lf/scratch/concept-review.html`): no review targets; the code matches this plan, no old string remains outside `.lf/`, and the five focused Rust checks pass after the compress commit.

## Visual verification

Inspected 21 captures in `.lf/scratch/screenshots/` across Loopflow Dark, Loopflow Light and Terracotta. The narrow sidebar hides the label beside “Publish the migration guide” as documented, so the original fixture alone could not establish fit. The same row titled “Guide” shows **Completion queued** in full (`short-guide/`). State and Children show the full label in `queued/`. Mobile Waiting list and detail show the settlement error once with the label only in the retry command (`ios/`).

## Deferred findings

From the plan-stage and built concept reviews (`.lf/scratch/concept-review.html`). None
blocks this change; `ship-review` decides each.

- **PR-wait sentence still names the Work under its own title.** The rule's one
  exception is the commonest row: every landing Task shows
  `<label> will complete when PR #<n> merges` in **Brief → Workflow** and
  tooltips. `CompletionHold::wait` is one string doing two jobs (standalone
  `lf work complete` reply and Notice; row beside the Work). Alternative:
  `wait()` returns `Completes when PR #<n> merges` and the reply sites
  (`mutation.rs:174`, `waves.rs:1219`) add `{label}: `. Cost: about 27 pinned
  strings and a changed CLI reply. Recommended as its own Task
  (`questions.md` #2).
- **`"Completion queued"` names one state of `QueuedCompletion`.**
  **Completes on merge** is also queued. Note only; the word is true wherever
  it shows (`questions.md` #1).
- **Recorded errors are spliced in unedited.** An error ending in a period
  would print `..` before `Retry:`. No real case found; the errors this code
  writes have none. Note only.
- **When the queued state is real.** A request is never recorded with open
  children and is cleared when settlement meets them, so a parent shows
  **Completion queued** only if a child was added after the request
  (`questions.md` #5 covers the silent clear).
