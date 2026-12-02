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

`lf steer LOO-1145 '…'` answers "will the run see it?" in all three everyday
states:

```
# step running
Saved a593787a-… · running implement step "LOO-1145 implement" will read it after a tool call or on its next turn · Task conversation "LOO-1145 memory store" will read it after a tool call or on its next turn
# Graph moving between steps
Saved a593787a-… · the code Graph's next step reads it when it starts · Task conversation "LOO-1145 memory store" will read it …
# waiting at an interactive step, or idle with a Graph row (stopped, never run)
Saved a593787a-… · the code Graph's next step reads it when LOO-1145 runs · …
# paused
Saved a593787a-… · the code Graph's next step reads it when LOO-1145 is unpaused and runs
# no Graph row, nothing open
Saved a593787a-… · nothing reads it until LOO-1145 runs          (unchanged)
# done / abandoned
Saved a593787a-… · LOO-1145 is finished                          (unchanged)
```

`--json` carries the same text in `delivery.sentence`; `delivery.sessions[]`
lists real Sessions only, step first, each with its labeled `sentence`. No wire
shape change.

## Design

**Source of truth.** `SteerRecipient` (`rust/loopflow-storage/src/steer.rs`)
carries what the store already knows about each reader's place in the Task:

- `graph_step: Option<String>` — the Session's skill (`s.skill`) when
  `SESSION_GRAPH` is not null (the expression `finished_batch()` already
  uses). The step's name is not stored (`graph_process_steps.node` is an index
  into the definition); the skill is what `lf task status` shows.
- `title: Option<String>` — `agent_sessions.title`, what Desktop and
  `lf task status` show. Added to `READER_COLUMNS`.
- `named` splits into `addressed: bool` (`p.session_id=?1`) and
  `task_conversation: bool` (primary of the steer's Task, the second half of
  `NAMES_SESSION`). `state()` uses `addressed || task_conversation` where it
  reads `named` today (one method on `SteerRecipient`); the label reads
  `task_conversation`. `session_steer_waiter` takes `MAX` of each the way it
  takes `MAX(named)` now. **Made for review:** the split. Passed over: a
  separate `task_conversation` column beside `named` (concept review finding
  2: two fields computed from one table that drift when `NAMES_SESSION`
  changes), and deriving the label from `named` alone (a direct steer to a
  plain chat is `named` and is not a Task conversation).

**Next step.** For a Task steer, `steer_recipients` (inside its savepoint)
also answers one question about the Task: its `task_graphs` row's `graph`
when the Task is not done and no worker
(`interactive=0`) has a `steer_delivered` row for this steer. That is exactly
when `scopes()` leaves the next worker its own copy
(`rust/loopflow-storage/src/sqlite/steers.rs:511-518`). Returned beside the
readers (`SteerRecipients { readers, next_step: Option<String> }` or
equivalent); one indexed read on `task_id`. Execution renders it first in the summary and adds no `SessionDelivery` for it
(no Session ID exists; Desktop would show a row it can't open). Execution
drops the clause while any live headless reader (Graph step or batch) exists
(pass 5); state picks the wording (pass 2).

**Ordering.** In `SteerDeliveryContext::read`
(`rust/loopflow-execution/src/engine/steer.rs:87-122`), stable sort: running
steps (step present, agent live), then the Task conversation, then the rest in
the SQL's ID order.

**Sentence.** `SessionDelivery.sentence` becomes `"{label} {state}"`, where
`{name}` is `"{title}"` when the Session has a title, else its ID:

| Reader | Label |
|---|---|
| Graph step, agent live, headless or not | `running {skill} step {name}` |
| live headless reader outside a Graph (batch) | `running {skill} batch {name}`; `running batch {name}` with no skill (pass 6) |
| Graph step, agent ended | `{skill} step {name}` |
| Task conversation | `Task conversation {name}` |
| anything else | `{name}` (today's text when untitled) |

The ID stays in `sessions[].session` for machines.

**Summary.** The next-step clause and labeled readers (step or Task
conversation) are always named. Unlabeled readers are named when the total is
≤2, else counted as `N other Sessions: …` (`N Sessions: …` when none are
labeled, today's text). Repository and Wave steers keep the counted form.

**Made for review:** label wording, titles in prose, the next-step clause and
the "always name labeled readers" rule — all text, reversible. Concept review
questions 1–3 recommended (a); this headless run took them. Passed over: a
structured `role` field on `SessionDelivery` (nothing reads it).

## Built

- Pass 1 (b10d5e15df): storage fields + next-step read, execution labels,
  order, summary, tests. `agent_sessions.title` is NOT NULL, so `title` is a
  `String`; the ID shows only for an empty title (fixtures' "Retained" titles
  now appear in `server::wake` assertions). A single other Session is named
  rather than counted as "1 other Sessions"; docs say so.
- Pass 2 (0ed2de1cc1): `SteerRecipients.task: Option<SteerTask { identifier,
  state, next_graph }>` read in the same savepoint (`growing_scans` empty);
  `read` owns every no-reader clause (Task by state; non-Task steers get
  "the next matching Session…"), so `SteerDelivery::saved` lost `otherwise`.
  `summary` stays `Option` on the wire; `None` (older server) prints
  "delivery status is unavailable". Macro renamed `task_conversation!`.
  `documented_commands::` not run here (CI).

## Acceptance check

Storage, beside
`a_task_steer_receipt_reads_its_primary_and_worker_without_scanning_history`
(`rust/loopflow-storage/src/sqlite/steers_tests.rs`):
- the worker carries a Graph step (`graph_process_steps` row reached via its
  `current_capture`) and a title. `steer_recipients` returns
  `graph_step = true`, `skill = Some("implement")` and the title for it, and
  `task_conversation = true`, `addressed = false` for the primary;
- with a `task_graphs` row and no live worker, `next_step = Some("code")`;
  after a worker stamps `steer_delivered`, `None`;
- `growing_scans` stays empty.

Execution, in `engine/steer.rs`: `SteerDeliveryContext::Offline.read`
on a Task steer with a primary and a live step returns the step first and a
summary containing `running implement step "…"` and `Task conversation "…"`;
with two extra unlabeled Task chats it still names both and counts
`2 other Sessions`; with no live step and a current Graph the summary starts
`the code Graph's next step reads it when it starts`. Break the ordering, label or
clause in your head: each fails.

Run: `cargo test -p loopflow-storage --lib sqlite::steers::tests::` and
`cargo test -p loopflow-execution --lib engine::steer::tests::` (with
`LF_*` unset, `< /dev/null`; the module paths `steers_tests::` and
`transport::registry_tests::` match nothing).

## Affected surfaces

- `lf steer <Task>` / `lf steer <session>` / `--wave` / `--repo` text and
  `--json` (`rust/loopflow/src/lf/commands/session.rs`).
- Forwarded steers: `steer_task` prefixes the owner's name to the owner's
  sentence (`write.rs:1626`); unchanged.
- `lf session steers --json` `waiting` reads `Delivery::sentence` only;
  unchanged.
- Sentence assertions in `rust/loopflow/src/server/wake.rs` tests
  (`"wake-bare will read it…"`) and `registry_tests.rs`: untitled unlabeled
  Sessions keep today's text; titled or Task-primary ones change and are
  updated.
- DTO fixtures (`tests/fixtures/dto/task_steer_receipt.json`,
  `rust/loopflow-execution/tests/fixtures/dto/server/session_steered.json`):
  shape unchanged; update example text only if a test compares it.

## Absent and error states

- No readers and no current Graph: unchanged (`nothing reads it until LOO-…
  runs` / `is finished`).
- Reading fails: unchanged (`delivery status is unavailable`; the save stands).
- Owner on another Machine unreachable: unchanged `Queued … in Git for mini`.

## Exclusions

- Who receives a steer or when (including self-delivery; see Deferred
  findings).
- Desktop UI for receipts.

## Passes

1. Done (b10d5e15df): storage fields + next-step read, execution
   labels/order/summary, tests.
2. Done (0ed2de1cc1): state-aware clause with one owner, Graph wording,
   macro rename, docs.
3. Done (90fc1a5ce9): copy rule stated once (`shared_source!`,
   `read_by_kind!` in `steers.rs`, used by `scopes()` and `next_graph`);
   `unread` → `next_reader`. No assertion changed.
4. Done (21c68ff682): only a live worker step suppresses the next-step
   clause; test `an_interactive_running_step_still_names_the_graphs_next_step`.
5. Done (0ba95a4a28): any live headless member (Graph step or batch) suppresses the
   next-step clause; test `a_live_batch_outside_the_graph_takes_the_next_steps_copy`.
6. Done (3887606c3b): `Role::Running { skill, step, headless }` owns "the
   run"; `worker_running` reads the role. `SteerRecipient` has `skill` and
   `graph_step: bool`. A live batch on a repository or Wave steer is named
   first too (role is steer-wide). Tests
   `a_live_batch_outside_the_graph_takes_the_next_steps_copy`,
   `a_live_batch_beside_other_chats_is_named_not_counted`.

Concept review of pass 6 (e6dc06cc30): every Task state's receipt matches
`scopes()` delivery; "nothing in this area needs another code pass". Its one
in-scope finding, `docs/work.md` still saying "names the Graph's step" and
"step first", was fixed in realign ("the run (a Graph step or batch)",
"the run first"). That review closed the build findings. Live QA later
found a launch-window issue.

7. Done (7f9023f951). A starting worker appears once by title. A live
   interactive step appears before the forecast, and display text escapes
   embedded line breaks and terminal controls.

Concept review of pass 7 (b14e7d8fd9) traced one steer through every
moment of a run (between steps, starting, headless, interactive, batch, early
end, launcher death, waiting, done, direct); every receipt matches `scopes()`.
"No code finding needs another pass." Its one finding, `docs/sessions.md`
showing an ID for a direct steer and following up with an ID the text receipt
no longer prints, was fixed in realign: the example shows the quoted title and
the prose says the ID is in `delivery.sessions[].session` and `lf session
list`. **Made for review** (question 28): titles only in the text receipt.
Passed over: a short ID after each title (one copy-paste to `lf session
steers`, a third longer sentence on every steer).

## Receipt follow-up verification

PR #2071's first QA matched the running-worker and stopped-Graph receipts
against the real PostToolUse hook deliveries. The follow-up private Machine
held Claude at `--version` while the worker's Session was present. Its receipt
listed the worker and Task conversation in order with their actual IDs.
A live interactive Graph in the checkout kept that ordering and included the
forecast after the interactive step. A renamed Session with ESC, C1 CSI,
quotes and U+2028 appeared on one line in both output formats. See
`.lf/qa/steers.md` and `scratch/security-review.md`.

All 25 focused Rust tests passed across execution, storage, and query plans.
On a synthetic in-memory store with 10,000 Tasks, 20,000 Sessions, 300,000
Session events and 500 candidate agents, the candidate query used indexed
step and capture lookups before and after `ANALYZE`. The median was 0.43 ms
after `ANALYZE`. The documented-command suite and full CI remain for delivery.

## Deferred findings

- **`SteerReaders.summary` stays `Option`** (concept review finding 2). A
  branch CLI against an older installed server prints "delivery status is
  unavailable" for a reader-less Task steer; a required `String` would make
  that a decode error. Kept `Option` on purpose (`engine/steer.rs:73`
  comment). Would take: making it required once released servers all fill
  it. Not worth a Task on its own.
- **Recipient scan per candidate** (review finding 5): pre-existing, per
  steer not per turn; measure before filing.

- **The sender reads its own Task steer** (concept review findings 4 and,
  again in the pass-1 review, question 3,
  recommended "File Task"). LOO-1145's conversation `8900d84a…` stamped
  delivery of its own steer 1 s after saving. Would take: carrying the sending
  Session on the `steers` row (it has `author` only) and excluding it in
  `scopes()` for every harness, with a test per `HarnessKind`. Filed as
  LOO-1210 under the runtime steer-delivery work (LOO-1156). The receipt
  follows the shared recipient rule when that work changes it.

- **`lf session steers` says "the next time it runs" for a starting
  worker** while the receipt says "when it starts" (review finding 2).
  `starting_step` is filled only by `steer_recipients`. Both are true; making
  them one means reading the step's launcher per recipient in
  `session_steer_waiter` too. Not worth a Task for a seconds-long window.

## Operational note

The installed `lf` on this Machine (`ba86d2e29`) lacks #2064; `lf install`
after this lands gives operators the full receipt.

## Docs (written ahead of the build)

- `docs/work.md` — "Steer work in flight": running-step and next-step
  examples, the always-name rule, `delivery.sessions` order. Next-step examples
  for moving and stopped/waiting Tasks.
- `docs/sessions.md` — "Steer and wake idle conversations": Task-steer
  examples now show `Task conversation "…"`; reader labels and counting rule.
