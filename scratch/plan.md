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
when the Task is not done, no recipient is a live Graph step, and no worker
(`interactive=0`) has a `steer_delivered` row for this steer. That is exactly
when `scopes()` leaves the next worker its own copy
(`rust/loopflow-storage/src/sqlite/steers.rs:511-518`). Returned beside the
readers (`SteerRecipients { readers, next_step: Option<String> }` or
equivalent); one indexed read on `task_id`. Execution renders it first in the summary and adds no `SessionDelivery` for it
(no Session ID exists; Desktop would show a row it can't open). As built in
pass 1 it ignores Task state; pass 2 below corrects that.

**Ordering.** In `SteerDeliveryContext::read`
(`rust/loopflow-execution/src/engine/steer.rs:87-122`), stable sort: running
steps (step present, agent live), then the Task conversation, then the rest in
the SQL's ID order.

**Sentence.** `SessionDelivery.sentence` becomes `"{label} {state}"`, where
`{name}` is `"{title}"` when the Session has a title, else its ID:

| Reader | Label |
|---|---|
| Graph step, agent live | `running {skill} step {name}` |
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

## Pass 2 (next): one owner for "nobody is reading yet"

Concept review of pass 1 (`scratch/concept-review.html`, 785d655066) found the
built `next_step` read (`steers.rs:733-747`) names a next step for every open
Task whose `task_graphs.step!='end'`: idle after a stopped Graph, never-run
(`step='start'`) and paused Tasks all print `the next code step reads it when
it starts`, where main correctly said `nothing reads it until LOO-1145 runs`.
Cause: two owners. Storage+`steer.rs` render the clause without Task state;
`engine/task.rs:174-182` still reads `task_state` separately for `otherwise`,
now reached only when no Graph row exists.

Build:

1. Storage: the next-step read returns the Graph name *and* the Task's derived
   state (`task_state_sql`, same savepoint, same indexed row). Shape:
   `next_step: Option<NextStep { graph, state }>` or the Task state beside
   it — implement picks; non-wire.
2. `steer.rs` owns the whole clause, verb by state: moving → `when it starts`;
   active / idle → `when {LOO} runs`; paused → `when {LOO} is unpaused and
   runs`; no Graph row → `nothing reads it until {LOO} runs`; done/abandoned →
   `{LOO} is finished`. Needs the Task identifier; pass it in or read it.
3. `engine/task.rs` drops `otherwise` and its `task_state` read;
   `SteerDelivery::saved` keeps only the "delivery status is unavailable"
   fallback (check its other callers: `--wave` / `--repo` / session steers
   keep their own fallback text).
4. Wording: `the {graph} Graph's next step` replaces `the next {graph} step`
   (review finding 2: a Graph name sat where `running implement step` puts a
   skill).
5. Rename `conducts_task!` / `CONDUCTS_TASK` to `task_conversation!` /
   `TASK_CONVERSATION` (`steers.rs:552-560,713,757`; review finding 3).
6. Docs: `docs/work.md:75` example to the new wording, plus a `when LOO-12
   runs` example for a stopped/waiting Task; `docs/sessions.md` if it shows
   the clause.

Tests (extend the existing ones, one row per verb that changes): the
execution test that ends the worker and reads the clause gets a stopped-Graph
row (`lf_process_id` set, no `run_pid`) asserting `when T-1 runs`, and a
paused Task asserting `is unpaused and runs`; the moving case keeps
`when it starts`. Storage test asserts the state comes back beside the graph.
Break the state branch in your head: the stopped-Graph assertion fails.

**Made for review** (text, reversible; review questions 1–2 recommended (a),
taken headless): the state-dependent verb and `the code Graph's next step`.
Passed over: narrowing the storage query to `moving` and letting `task.rs`
keep `otherwise` (smaller diff, but two readers of Task state for one
sentence is how they drifted).

This pass should teach whether `task_state_sql` composes inside the
`steer_recipients` savepoint without a second Task scan (`growing_scans`
must stay empty).

## Acceptance check

Storage, beside
`a_task_steer_receipt_reads_its_primary_and_worker_without_scanning_history`
(`rust/loopflow-storage/src/sqlite/steers_tests.rs`):
- the worker carries a Graph step (`graph_process_steps` row reached via its
  `current_capture`) and a title; `steer_recipients` returns
  `graph_step = Some("implement")` and the title for it, and
  `task_conversation = true`, `addressed = false` for the primary;
- with a `task_graphs` row and no live worker, `next_step = Some("code")`;
  after a worker stamps `steer_delivered`, `None`;
- `growing_scans` stays empty.

Execution, beside `registry_tests.rs:1080`: `SteerDeliveryContext::Offline.read`
on a Task steer with a primary and a live step returns the step first and a
summary containing `running implement step "…"` and `Task conversation "…"`;
with two extra unlabeled Task chats it still names both and counts
`2 other Sessions`; with no live step and a current Graph the summary starts
`the next code step reads it when it starts`. Break the ordering, label or
clause in your head: each fails.

Run: `cargo test -p loopflow-storage --lib steers_tests::` and
`cargo test -p loopflow-execution --lib transport::registry_tests::` (with
`LF_*` unset, `< /dev/null`).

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

## Operational boundary

For a Task steer the candidate scan in `steer_recipients` visits every
unended agent Session on the Machine and runs the recipient query for each
(concept review finding 5) — not "a handful per steer". This change adds
column reads to that row query and one `task_graphs` lookup per steer; it
does not widen the scan. Not measured; dropped from scope as pre-existing.

## Exclusions

- Who receives a steer or when (including self-delivery; see Deferred
  findings).
- Desktop UI for receipts.

## Passes

1. Done (b10d5e15df): storage fields + next-step read, execution
   labels/order/summary, tests.
2. Next: one owner for the "nobody reading" clause, Graph wording, macro
   rename, docs (above).

## Deferred findings

- **The sender reads its own Task steer** (concept review findings 4 and,
  again in the pass-1 review, question 3,
  recommended "File Task"). LOO-1145's conversation `8900d84a…` stamped
  delivery of its own steer 1 s after saving. Would take: carrying the sending
  Session on the `steers` row (it has `author` only) and excluding it in
  `scopes()` for every harness. Proposed Task: "A Session's own Task steer is
  not delivered back to it". Not filed from this headless run.

## Operational note

The installed `lf` on this Machine (`ba86d2e29`) lacks #2064; `lf install`
after this lands gives operators the full receipt.

## Docs (written ahead of the build)

- `docs/work.md` — "Steer work in flight": running-step and next-step
  examples, the always-name rule, `delivery.sessions` order. Its next-step
  example (line 75) changes in pass 2.
- `docs/sessions.md` — "Steer and wake idle conversations": Task-steer
  examples now show `Task conversation "…"`; reader labels and counting rule.
