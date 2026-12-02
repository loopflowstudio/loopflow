# LOO-1183: Task steer receipt names every Session it reached

## What happened on LOO-1145

The store (`~/.lf/loopflow.db`, 2026-12-01 20:24 PST) shows steer `a593787a…`
on Task `task_3431f914…` with two unended recipients when it was saved: the
Task conversation `8900d84a…` (interactive, the sender) and the running Graph
step `session_d8167553…` (headless, created 6 min earlier, ended 25 min later).
Both match the steer's `applicable` scope today. Both later stamped
`steer_delivered` (+1s and +5s).

The installed `lf` was `0.16.0+ba86d2e29`, one commit *before* #2064
(582f3586f9). That build's receipt came from
`engine/session.rs` (`"{reader} reads it at its next boundary"`), which named
one reader. #2064 replaced it with `SteerDeliveryContext::read`
(`rust/loopflow-execution/src/engine/steer.rs`) over
`SqliteStore::steer_recipients` (`rust/loopflow-storage/src/sqlite/steers.rs`),
which already lists every unended Task member. So on main the step *is* in the
receipt. What main still gets wrong for this operator:

- Readers are ordered by Session ID (`ORDER BY 1`), so the Graph step is not
  first.
- Each reader is a bare ID: `8900d84a… will read it after a tool call or on
  its next turn · session_d816… will read it after a tool call…`. Nothing says
  which is the running step and which is the Task conversation, so "did the run
  get it?" still needs `lf task status`.
- Three or more readers collapse to counts (`3 Sessions: 2 …, 1 …`), which
  hides the step entirely on a busy Task.

## Outcome

`lf steer LOO-1145 '…'` prints, with the step running:

```
Saved a593787a-… · running implement step (session_d816…) will read it after a tool call or on its next turn · Task conversation (8900d84a…) will read it after a tool call or on its next turn
```

`--json` carries the same text in `delivery.sentence` and per reader in
`delivery.sessions[].sentence`, step first. No wire shape change.

## Design

**Source of truth.** `SteerRecipient` (`rust/loopflow-storage/src/steer.rs`)
gains what the store already knows about each reader's place in the Task:

- `graph_step: Option<String>` — the Session's skill (`s.skill`) when a Graph
  step captured its current input (`SESSION_GRAPH` is not null). The step's
  name is not stored: `graph_process_steps.node` is an index into the Graph
  definition (LOO-1145's step reads `node=5`, `skill=implement`), and resolving
  the definition in a receipt is not worth it; the skill is what
  `lf task status` shows after the `·` anyway.
- `task_conversation: bool` — the Session is the steer's Task's primary
  (`task_primary_sessions`).

Both `steer_recipients` and `session_steer_waiter` select them through
`read_recipient` (the waiter fills them the same way; `page` ignores them).

**Ordering.** `steer_recipients` orders running steps (step present, agent
live) first, then the Task conversation, then the rest by ID. Done in Rust in
`SteerDeliveryContext::read` with a stable sort, so the SQL stays as planned.

**Sentence.** `SessionDelivery.sentence` becomes
`"{label} {state}"`, where label is:

| Reader | Label |
|---|---|
| Graph step | `running {skill} step ({id})`; `{skill} step ({id})` when its agent ended |
| Task conversation | `Task conversation ({id})` |
| anything else | `{id}` (unchanged) |

**Summary.** Readers with a label (step or Task conversation) are always named.
The unlabeled rest are named when the total is ≤2, else counted as
`N other Sessions: …` (or `N Sessions: …` when none are labeled, today's text).
A Task has one primary and normally one running step, so the named part stays
short; repository and Wave steers keep the counted form.

**Made for review:** the label wording and the "always name labeled readers"
rule. Passed over: adding a structured `role` field to `SessionDelivery`
(nothing reads it yet; the sentence is the one written-once string the CLI and
Desktop print); excluding the sending Session from its own receipt (see
`questions.md`).

## Acceptance check

Storage test next to
`a_task_steer_receipt_reads_its_primary_and_worker_without_scanning_history`
(`rust/loopflow-storage/src/sqlite/steers_tests.rs`): the worker carries a Graph
step (`graph_process_steps` row reached via its `current_capture`), and
`steer_recipients` returns `graph_step = Some("implement")` for it and
`task_conversation = true` for the primary.

Execution test beside `registry_tests.rs:1080`:
`SteerDeliveryContext::Offline.read` on a Task steer with a primary and a live
step returns the step first and a summary containing `running implement step
(worker)` and `Task conversation (primary)`; with two extra unlabeled
Task chats it still names both labeled readers and counts `2 other Sessions`.
Break the ordering or the label in your head: both fail.

Run: `cargo test -p loopflow-storage --lib steers_tests::` and
`cargo test -p loopflow-execution --lib transport::registry_tests::` (with
`LF_*` unset, `< /dev/null`).

## Affected surfaces

- `lf steer <Task>` / `lf steer <session>` / `--wave` / `--repo` text and
  `--json` (`rust/loopflow/src/lf/commands/session.rs`).
- Forwarded steers: `steer_task` prefixes the owner's name to the owner's
  sentence (`write.rs:1626`); unchanged.
- `lf session steers --json` `waiting` reads `Delivery::sentence` only; its
  text does not change.
- Existing sentence assertions in `rust/loopflow/src/server/wake.rs` tests
  (`"wake-bare will read it…"`) and `registry_tests.rs` keep passing for
  unlabeled sessions; any that use a Task primary change to
  `Task conversation (…)` and are updated.
- DTO fixtures (`tests/fixtures/dto/task_steer_receipt.json`,
  `rust/loopflow-execution/tests/fixtures/dto/server/session_steered.json`):
  shape unchanged; update example text only if a test compares it.

## Absent and error states

- No readers: unchanged (`nothing reads it until LOO-… runs` / `is finished`).
- Reading fails: unchanged (`delivery status is unavailable`; the save stands).
- Owner on another Machine unreachable: unchanged `Queued … in Git for mini`.

## Operational boundary

Two more correlated subqueries per recipient row, keyed by `s.current_capture`
and `(task_id, session_id)`; recipients are a handful per steer. The existing
`growing_scans` assertion in the storage test must stay empty.

## Exclusions

- Self-delivery of a steer to the Session that sent it.
- Any change to who receives a steer or when.
- Desktop UI for receipts.

## Passes

One pass: storage fields + query, execution labels/order/summary, tests.

## Operational note

The installed `lf` on this Machine (`ba86d2e29`) lacks #2064; `lf install`
after this lands gives operators the full receipt.
