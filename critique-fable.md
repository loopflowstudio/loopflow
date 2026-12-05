# Critique of `greenfield-design.md`

Grounded in `docs/dev/*.md`, `rust/loopflow-storage/SCHEMA.md`, `src/sqlite/steers.rs`,
`pr_landings.rs`, `tracker_actions.rs`, `task_ownership.rs`, `plan_carriers.rs`,
`query_plans.rs`, and `loopflow-model/src/plan.rs`. Severity: **[break]** loses or
corrupts something people rely on, **[gap]** undecided or missing, **[fat]** still
overcomplicated.

## Verdict

Keep: one `work` table, `work_links` as the identity seam, `work_runs` keyed by Work
(one live Graph becomes unspellable to violate), the `history.db` split.

Reject as written: `steer_cursor_seq`, the unified `processes` table, `connector_state`
as a JSON bag, replicated `meta_json`, the claim-based Machine fallback. Each one trades a
typed invariant the code enforces today for a smaller table count.

Not shown to be needed: `work_ancestors`.

The headline number is the weakest part. "121 → 15" counts about 45 tables that
`SCHEMA.md` already marks leaving on other Tasks, omits every table Hub sync needs, and
moves roughly ten state machines into three JSON columns. A state machine in
`payload_json` is still a table; it has only lost its indexes, its `leaving` guard, its
migration check, and its line in `SCHEMA.md`.

## 0. What the design never places

Every one of these is live state today and has no home in the 15 tables:

- **Hub carrier state**: `plan_outgoing` (frozen page, so a retry keeps the same sequence
  and records), `plan_received` (dedupe by sender and seq), `plan_unsent` (per-field
  pending set), `plan_changes`, `plan_carriers` (hub cursor, `not_taken`, failing-since).
- **Idempotent mutation**: `creation_receipts`, `command_answers` (request ID plus
  fingerprint). Without them a `work.create` retried after a server restart files twice.
- **Change notification**: `store_revisions`. `subscribe(domain, revision)` in §3 depends on it.
- **Moves and cleanup**: `task_moves` (checked, leaving, sent, arrived), `task_retirements`
  (checkout cleanup with phase, retry and failure count), `session_moves`.
- **Steer plumbing**: `steer_adapters` (the capability a hook authenticates with, bound to
  one agent generation), `steer_wake_reading`, `task_update_readings`.
- **Session observation**: `session_activity` (yielded, open tools, pending input). Steer
  wake reads it to decide a chat is idle.
- **Tracker inventory**: `tracker_items`, `tracker_projects`, `tracker_events`. Remote items
  that are not Work yet, and the per-item revision that orders deltas.
- **Machines**: `rentals`, `pool_machines`, `machine_records`, `provider_tokens`, `access_profiles`.
- **Desktop**: `dashboards`, `dashboard_arrangements`, `desktop_shells`.

A greenfield design may delete any of these, but it has to say which behavior dies with it.

## 1. `work`

- **[break] `id` is not immutable across Machines.** Two Machines each create `flow/auth`
  offline. The real rule (planning.md): the spoke adopts the hub's ID, ends its own Work
  with a successor, and moves children, memory, settings, pins and links in the import
  transaction. The design has `superseded_by_id` but no merge rule, and
  `UNIQUE(parent_id, lower(name)) WHERE ended_at IS NULL` makes the hub's row fail to
  import until the local one has ended. That ordering is the whole problem and it is unstated.
- **[break] Foreign keys against out-of-order delivery.** `parent_id`, `root_id` and
  `superseded_by_id` all reference `work(id)`. Pages are byte-budgeted, so a child can
  arrive a page before its parent, and `superseded_by_id` is a forward reference by
  construction. Deferred FKs only help inside one transaction. Today's carrier orders
  records "each behind the records it needs" and reports `not_taken`; the greenfield
  schema needs that or needs to drop the FKs on replicated tables.
- **[break] Cycles.** Reparent A under B on one Machine, B under A on another. The current
  CTE uses `UNION` precisely because "UNION terminates even in malformed cyclic ancestry"
  (`steers.rs`). A closure table has no such safety. The hub can refuse the second edit,
  but the spoke has already applied it locally and may have launched under it.
- **[fat] `status` and `ended_at` are one fact stored twice.** The enum says `open`; the
  indexes ask `ended_at IS NULL`. Nothing stops `status='open'` with `ended_at` set.
  Keep `ended_at` plus `end_kind`.
- **[gap] `done` flattens three facts.** Delivery.md: publishing, merging and completing are
  separate. Planning.md: tracker completion never terminates local execution. A replicated
  `status` that a tracker delta flips on Machine B while Machine A's Graph is mid-step
  needs a stated rule that `status` never drives `work_runs`. Tracker deletion
  (`planning_deleted_at`, confirmed only by an event or exact read) is a fourth ending
  with no enum value.
- **[gap] Tracker facts people filter on have no column.** State, assignee and due date are
  list filters and sort keys today. In `meta_json` they need `json_extract` in every list
  query. Linear's Project `description` and `content` are two fields (summary and full
  text); the design has one `description`.
- **[gap] `rank` as a fractional index is a second order authority.** The tracker owns order
  today (inventory scans "pick up manual reorders"), and the reorder group is the link's
  owning Work and tracker, not the sibling set. Two Machines inserting between the same
  neighbours also mint the same key, so order needs an `id` tie-break.
- **[gap] Repository identity is nowhere.** Root "is" the repository, but no column holds
  the canonical repo identity or the local path. `workspaces.path` for the root is a guess.
- **[gap] Planned branch and last published PR** are carried on Work by Hub protocol 2 so
  another Machine can check out the same branch. Here `branch` lives only in Machine-local
  `workspaces`; moving Work to another Machine loses it.
- **[fat] `lower(name)` expression indexes** are ASCII-only in SQLite and only match queries
  spelled identically. `name TEXT COLLATE NOCASE` says the same with less to get wrong.

## 2. `work_ancestors` (closure table)

- **[fat] No measurement asks for it.** `query_plans.rs` records 58 open names and 14
  retired; trees are three or four deep. A lineage CTE over the primary key is four index
  probes. The file exists to make "this is slow" a measured claim, and the design cites none.
- **[break] A closure table can be wrong; a CTE cannot.** A stale row is not a crash. It is
  a steer inherited from a former parent, a setting from the wrong subtree, a usage rollup
  that double-counts. Any `UPDATE work SET parent_id` in a migration, a hub import, or the
  adopt-and-merge transaction that skips maintenance corrupts it silently.
- **[break] Out-of-order import leaves it partial.** A child imported before its parent gets
  only its self row. Something must rebuild when the parent lands, inside the same write lock.
- **[gap] Listed under §A "replicated".** It must be derived locally and never exchanged, or
  there are two authorities for ancestry on every Machine.
- **[fat] Reparenting a subtree** deletes `|subtree| × |old ancestors|` rows and inserts
  `|subtree| × |new ancestors|`, in a store where hooks ask `has_undelivered_steers` on every
  tool boundary and the comment brags "it takes no write lock". Retire "lifts children", so
  every retire is a subtree reparent.
- **[fat] Planner skew.** `ancestor_id` has one row for a leaf and N for the root.
  `sqlite_stat1` averages them, which is the hazard `query_plans.rs` documents ("`ANALYZE`
  can steer the planner off an index"). The table also has to join `GROWING` and `MEASURED`.
- **[fat] Three encodings of one fact**: `parent_id`, `root_id`, closure rows. The root's N
  closure rows restate `root_id` exactly. Keep `parent_id` and `root_id`; add nothing until
  a traced hot read shows a scan.

## 3. `work_links`

- **[break] `meta_json` puts Machine-local observations on a replicated row.**
  - Every CI poll rewrites a synced row: hub traffic, a `store_revisions` bump, a Desktop re-read.
  - Two Machines poll GitHub at different times; row-level last-writer-wins lets the older
    observation overwrite the newer.
  - "Never transfer green check verdicts across commits" needs `(head sha, verdict)` to be
    one atomic observation. In a merged JSON blob the pair can tear.
  - machines.md: "peer observation grants no routing or execution authority". A replicated
    cache with no origin Machine and one `synced_at` turns a peer's reading into a local fact.
  - Split it: the link is identity and binding (replicated, nearly immutable); the
    observation is Machine-local, with `observed_at` and the revision it was read at.
- **[break] Relink across out-of-order delivery.** Planning.md: relinking records the old
  link's removal and creates a new one. If the create arrives first,
  `UNIQUE(root_id, domain, provider, external_id) WHERE unlinked_at IS NULL` rejects it and
  the record sits in `not_taken`.
- **[break] Old writers drop new JSON keys.** machines.md: `open_sqlite` tolerates additive
  supersets, and an already-running `lf` keeps writing across a switch. That works for
  columns. An old `lf` that reads, edits and rewrites `meta_json` erases keys a newer one
  added, and no migration check can see it.
- **[gap] Pre-creation state.** `external_id NOT NULL`, but an Asana create returns its GID
  later, and a lost reply must "record uncertainty rather than matching by title". Either
  the link exists with no external ID or the intent lives in the outbox; the design picks neither.
- **[gap] `external_scope_id` is dropped.** Team-delta sync and `planning_scope_checks` key on it.
- **[gap] Several PRs per Work.** `task_prs` has `sequence`, `parent_pr_id`, `historical` and
  `abandoned_at`. Which link is the current PR, and what a stack hangs off, has no column.
- **[fat] `domain`, `provider`, `kind`** is a triple where most combinations are nonsense
  (`github` + `thread`), `domain` is derivable from the other two, and `task` means an Asana
  task in a system whose own noun is Task.

## 4. `work_settings`, `work_memory`

- **[gap] No value column** is listed for settings, and no tombstone. Unset on one Machine
  against set on another has no representation, so deletes resurrect.
- **[gap] Four layers, no order**: `.lf/config.yaml`, `.lf/config.local.yaml`, `work_settings`,
  tree inheritance. Does a leaf's repo default beat an ancestor's stored setting? `config.set`
  and `work.update` are two doors to the same row.
- **[gap] Memory loses `source`**, which Hub protocol 2 carries, and whole-`body` last-writer-wins
  loses one Machine's edit where today's per-field unsent set would keep it pending.

## 5. `work_feed` and `steer_cursor_seq`

This is the part that fails hardest. The stated query is
`SELECT * FROM work_feed WHERE work_id = ? AND seq > sessions.steer_cursor_seq`.

- **[break] Direct Session steers cannot be stored.** `steers.session_id` exists today;
  Sessions may have no Work (`work_id` is nullable); `work_feed.work_id` is `NOT NULL`.
  A steer for one Session of a Work (say the review conversation) would also reach every
  other Session of that Work.
- **[break] Inheritance is gone.** `scopes()` delivers a Session its Task's steers, every
  ancestor's, the repository's, its own, and notices from the Tasks it conducts.
  `work_id = ?` delivers one of those five. Steering a named area stops reaching its Tasks.
- **[break] Every comment and report becomes a steer.** The query has no `kind` filter, so a
  teammate's tracker comment and every agent report are injected into every Session,
  including the one that wrote the report. Today an `update:<session>:…` never returns to
  its writer, and updates and notices reach interactive conversations only.
- **[break] A high-water mark cannot express a set with holes.** The applicable set is not a
  prefix of `seq`:
  - *Late membership.* A Session binds to Work after its cursor advanced past that Work's
    open steers (it read a repository steer first). They are skipped forever. The marker
    comment names this case: a prompt boundary "also catches Sessions newly associated with
    earlier steers". Reparenting does the same with ancestors' steers.
  - *Selective claims.* `claim_chat_steers` takes only the steers that name an idle chat and
    leaves the rest for its next boundary; `claim_session_steers` takes eight. Taking seq 50
    while 45 waits has no cursor value: 50 loses 45, 44 redelivers 50.
  - *Per-kind fan-out.* "A Task's next worker gets its own copy until a worker reads the
    steer", while a later Session of the same kind starts past what its kind already read.
    A new Session's initial cursor is either `max(seq)` (the queued steer no worker has read
    is lost) or 0 (the whole history replays). The rule needs to know who read what.
- **[break] No claim phase.** Today: claim, print, stamp `delivered_at`; an unstamped claim
  lapses after 15 s; "a second hook at the same moment finds them claimed". With a cursor:
  - advance before printing, crash, and a person's direction vanishes with no trace;
  - advance after printing, and two concurrent hooks both print;
  - `release_launch_steers` (put a skipped launch's claims back) has nothing to release.
  Adding `claim_seq` and `claimed_at` to `sessions` rebuilds `steer_delivered` as a range
  and still cannot represent the holes above.
- **[break] Idempotency and supersession are dropped.** `steers` is unique on
  `(source, revision)`, refuses a replay with different contents, and hides an older
  revision of the same source. `work_feed` has `external_id` alone, unindexed, with no
  provider and no revision. An edited tracker comment duplicates or is lost; a replayed
  ingest double-inserts.
- **[break] Steers are replicated.** Protocol 2 exchanges Work, WorkLink, WorkMemory and
  Comment. Putting steers in §A means a steer saved on the laptop is also delivered to
  whatever Session of that Work exists on a second Machine. A comment is a shared fact; a
  steer is an imperative for a running agent on one Machine. Derived `update:` and
  `notice:` steers would be minted and received on every Machine.
- **[break] `seq AUTOINCREMENT` is local arrival order in a replicated table.** That is the
  right property for delivery and the wrong one for a "unified ordered timeline": two
  Machines show different orders, and a Session moved between Machines carries a cursor
  that means nothing on the target.
- **[gap] Delivery evidence disappears.** `session_steers` shows each steer with when the
  Session read it; `steer_recipients` shows who read one steer. reference-runtime.md limits
  the claim to "local stdout emission". A cursor has neither the timestamp nor the reader.
- **[fat] The cursor lands on the hottest row.** Every read writes `sessions`, bumping its
  revision and waking Desktop subscriptions. `steer_delivered` is a narrow side table for
  that reason.

A cursor fits an append-only log with one consumer and total order. Steers have many
consumers, selective claims and late membership. The cheap negative check the cursor would
buy already exists as marker files (`steers/latest`, `steers/task/<id>`,
`steers/session/<id>`), which avoid even starting `lf`. Keep `steers` with receipts, keep
comments separate, and treat "one timeline" as a read-side union.

## 6. `work_claims`

- **[break] Concurrent claims are undecidable.** `task_ownership` carries `ordered_at` (the
  order every Machine reads) and `seen` (the entry the writer had seen, which makes a claim
  first-wins). The design keeps `at`, a wall clock from a laptop that sleeps. If the hub's
  sequence is the order, the row needs it, and an offline spoke's claim needs a rule.
- **[break] machines.md: another Machine's claim "never locally cancels this Machine's open
  claim".** A plain replicated log with last-entry-wins does exactly that.
- **[gap] `machine_id` references a table that is not replicated.** A peer's row can name a
  Machine this store has never seen; `machine_label` exists today for that.
- **[gap] `kind: move` is not a move.** The real move is a multi-step protocol
  (`task_moves.state`, payload, stopped Sessions) whose crash states need a home.
- **[fat] `person_key` on a personal plan.** If the plan syncs only across one person's
  Machines and teammates arrive through trackers, question whether an append-only
  ownership log survives at all, or whether "which of my Machines holds this" is one field
  the hub orders.

## 7. Machine-local tables

**`workspaces`**
- **[break] `work_id` PK plus `path UNIQUE`** forbids what delivery.md allows: "independent
  agents may coexist in a shared worktree". Child Work done in its parent's checkout and
  `lf wt` worktrees with no Work are both unrepresentable.
- **[gap] `stack_parent_work_id`** stacks on a Work; reality stacks on a PR (`parent_pr_id`),
  and a Work may have several.

**`work_runs`**
- **[gap] Graphs with no Work.** `graph_processes.task_id` is nullable; `lf -b research` in a
  plain checkout runs a Graph. A `work_id` primary key cannot hold it.
- **[gap] Lost fields that rules depend on.** `auto` as a boolean loses `set_by`, yet "never
  turn auto back on after someone turned it off" depends on who did. `paused_at` loses
  `stopping_sessions`, so a run during an asynchronous stop races it. `pending_complete`
  loses the error. `restarts` and `run_died_at` drive the automatic relaunch. A single
  `cursor` has no loop iteration count.
- **[gap] Run history.** "A stopped Graph is history: read its log" needs past runs and
  per-step exits; here they exist only as `processes.meta_json`.

**`sessions`**
- **[break] `work_id` write-once against ID adoption.** After the spoke adopts the hub's ID,
  the Session points at an ended, superseded Work. Either every hot read follows
  `superseded_by_id` or the column is not write-once.
- **[break] `status: idle` stores an observation as state.** Idle is `session_activity`
  keyed by agent generation. execution.md: "stored active labels never authorize killing a
  process". A stale `idle` wakes a busy chat or strands an idle one, and each turn writes
  the widest row.
- **[gap] No agent generation.** `SteerAdapter` binds a hook capability to one
  `agent_process_id` ("replacement creates another capability"). With one
  `provider_proc_id` and no adapter table, a replaced provider's lingering hook can report
  for its successor.
- **[gap] No admission state.** data.md: reservation is published before spawn, "unpublished
  reservation is not a launch", "absent receipt does not prove no provider started".
  `spawn_state`, `start_failure` and `current_capture` have no place.
- **[gap] One `provider_thread_id`.** `/new`, `/fork` and compaction select a new native
  conversation; the old threads live in `session_events`, which is gone.
- **[fat] `role: primary | review | adhoc`** is Graph vocabulary on a durable row and a second
  axis beside `interactive`. Primary also needs a partial unique index or it is a wish.

**`processes`**
- **[break] This table was built, measured and is being deleted.** `SCHEMA.md`: `processes`
  is "leaving → LOO-965, process_rows_on_owners". reference-models.md: "Owner rows hold their
  own pid, start, and exit fields directly". reference.md: an LfProcess is "an opaque id …
  that no table holds" and liveness is "one OS lookup against" the owner row. The measured
  store had about 170,000 process rows and 14 indexes on them. The greenfield design
  proposes the same table under the same name without saying why LOO-965's reasons lapsed.
  This is the clearest old assumption in the document.
- **[fat] `kind: command`** is a row and a write lock per CLI invocation; that is where the
  170,000 came from.
- **[fat] Ended rows are history by the design's own §C** yet stay in `loopflow.db`.
- **[gap] `WHERE ended_at IS NULL` grows with every crash.** Nothing stamps `ended_at` on
  power loss, and "failed OS sampling never proves absence" means the reaper often cannot.
- **[gap] CI repair processes** (`ci_incidents.repair_pid`, birth-validated) fit none of the
  four kinds.
- **[fat] A holder is in three places**: a `processes` row, `held_terminals`, and
  `sessions.held_terminal_id`.

## 8. `connector_state` versus typed state

One table, three unrelated state machines, one `payload_json`.

- **[break] Landing needs compare-and-set on a real column.** `pr_landings` fences with
  `UPDATE … WHERE id=? AND generation=?` and a supervisor heartbeat that goes stale after
  two minutes. Two supervisors can race. Over a JSON blob that is read-modify-write, which
  is a lost update, or `json_extract` in every `WHERE`. Adding a `generation` column
  re-creates the typed table.
- **[break] Landing is not connector-private.** `requested_head_sha` against
  `observed_head_sha` is how "never transfer green check verdicts across commits" holds.
  `blocked_reason` is read by `lf task status` and Desktop. If core reads landing state out
  of `payload_json`, "core never imports GitHub types" becomes stringly typed access to them.
- **[break] The outbox needs order and phase as columns.** `tracker_actions` drains in `seq`
  order, marks an action sent before the request leaves (the crash boundary), looks for a
  sent action's lost reply "before anything else on its owner", coalesces to the newest
  unsent value per subject, and judges conflicts against a stored base. `connector_state`
  has a text ID, no `seq`, and phase inside JSON, so "unconfirmed for this Work, in order"
  is a scan.
- **[break] Who contacts the tracker?** Planning.md: the hub does. `connector_state` is
  Machine-local and §2 has every `Connector` drain its own outbox. N Machines draining the
  same replicated edit post N comments and N state changes. The UUID stamp dedupes creation only.
- **[break] Webhook against poll.** `ci_incidents` is keyed by an identity that dedupes a
  provider completion seen by webhook and by poll, and records the landing generation that
  claimed it. Out-of-order tracker deltas are ordered by `tracker_events.revision_ns`. A
  blob has neither key.
- **[gap] Unlinked remote items.** `tracker_items` holds issues that are not Work, with
  `*_observed` flags separating "absent" from "not read". With only `work_links.meta_json`,
  either every remote issue becomes replicated Work on sight or the inventory has no home.
- **[fat] `tracker_actions` is already provider-neutral** ("in the store's words"). The honest
  shape is three small typed tables: an outbox, landings, cursors. Only `cursor` fits the bag.

Rule of thumb for the whole design: JSON is fine for a value nobody queries, fences or
merges. Everything named above is queried, fenced or merged.

## 9. Hub sync

The design's entire treatment is the phrase "replicated across your own Machines via Hub".

- **[gap] No merge rule.** Protocol 2 exchanges typed fields with a per-field unsent set, so a
  title edit on one Machine and a rank edit on another both survive. Row-level `updated_at`
  loses one of them and trusts wall clocks.
- **[gap] Retry and dedupe.** "A retry keeps the same sequence and records" needs a frozen
  outgoing page; "deduplicates replays in the transaction that saves the receipt" needs a
  receipt table. Neither is counted.
- **[break] Protocol versions must match exactly.** Adding feed, claims and settings records
  is protocol 3. `plan.apply` and `plan.changes` refuse a mismatch, so every Machine and
  rental upgrades together or sync stops. The November install-skew incident is this
  failure in another coat.
- **[gap] Hub offline.** Each Machine is its own hub by default. Divergence while apart then
  collides on the sibling-name index on reconnect; see §1.
- **[fat] "Never replicated" is a comment.** Replicated and local tables share one file and
  are told apart by a section heading. The exporter should be typed over an explicit record
  set (as `PlanRecordKind` is) so leaking `work_pins` or `workspaces` is unspellable.

## 10. Machine inheritance

- **[break] Routing by a peer's replicated claim.** "A child defaults to its parent's active
  `work_claims` Machine." Claims arrive asynchronously, so two Machines can disagree and both
  launch the child, or the laptop routes to a Machine that released an hour ago. machines.md
  forbids exactly this: peer observation grants no routing or execution authority, and reads
  have no implicit fan-out.
- **[break] Placement that tracks the parent moves existing Work.** machines.md: placement
  "selects future placement only, and never moves existing Tasks". A child paused on one
  Machine, with its workspace there, resolves to another after its parent moves. Resolve
  once at first run and record it as the child's own claim.
- **[gap] Unreachable target.** "An unavailable Machine is not stopped." Falling back to local
  when the target is down is how one Work gets two live Graphs.
- **[gap] A parent claimed by a teammate** defaults the child to a Machine that is not yours.
- **[fat] Five rules for one decision**: own `machine`, ancestor `machine`, `children_machine`,
  parent's claim, local. `children_machine` exists only because `machine` means both "where
  this Work's Session runs" and "default for the subtree". The existing invariant (a setting
  never moves an existing Session) already separates them; one inherited `machine` is
  enough. `capacity` appears as "(or `capacity`)" and is defined nowhere.

## 11. API surface

- **[break] "CLI = Server RPC = Desktop = Hub" is false for the hub.** The hub is a versioned
  record exchange with sender sequences, not the command surface. `sync.push` and `sync.pull`
  expose transport as verbs a person should never need.
- **[gap] No `session.steer`**, and no `close`, `attach`, `resume` or `move`. The surface
  cannot express the direct Session steer.
- **[gap] `work.end` and `work.deliver` flatten separate facts.** Retire lifts children,
  abandon keeps them, complete follows a verified merge; publish, merge and complete are
  three facts.
- **[gap] Missing families**: Graph and Skill, usage by Work subtree (settled as `--work`),
  landing status, tracker queue status with its uncertainty, connector sign-in.
- **[gap] No idempotency key** on mutations; see §0.
- **[fat] `work.pin`** is Machine-local sidebar state sitting among replicated verbs with
  nothing to say so.
- **[fat] `subscribe` on one `work` domain** wakes every subscriber for any change in the
  tree. CI churn in `meta_json` makes that constant.

## 12. The 5-stage migration

- **[break] "Contract `tasks` → `work`" in one stage** breaks the staged-destruction rule
  (expand, wait about 30 days for old `lf` to exit, contract). `tasks` is referenced by
  roughly 25 tables and by released readers; the Wave row still exists "for released readers
  and foreign keys". Honest staging is five waits, about five months of doubled shapes.
- **[break] Stage 3 strands live landings.** A supervisor from the old `lf` heartbeats
  `pr_landings` while the new one reads `connector_state`. Promotion "does not discover
  every external shell or provider process". Needs a drain rule or a dual read.
- **[break] Stage 4 cannot convert receipts to cursors.** The measured store holds 42,770
  `steer_delivered` rows. For a Session that read 1–40 and 45, the maximum drops 41–44 and
  the minimum redelivers 45. In-flight 15-second claims have no translation.
- **[break] Stage 4 creates `processes` while `processes` is leaving.** The name is inside
  LOO-965's leaving window, where the guard forbids any read or write.
- **[gap] Stage 0 adds `work_pins` to `GROWING`.** It holds dozens of rows. Each `GROWING`
  table also needs `sqlite_stat1` rows copied from a real store or the `unmeasured` test fails.
- **[gap] Stages 2–4 change nothing a person can see.** Stage 1 ships Desktop and placement on
  the old schema; the next three rewrite steer delivery, landing and process liveness
  underneath it. That is the highest-risk code for zero demo. If no stage after 1 names
  what someone runs and sees, the simpler plan is to stop after Stage 1 and let each later
  table earn its own Task.
- **[gap] Hub protocol bump is unscheduled.** `WorkValue` still carries `wave_name`,
  `project_*` and `task_*` fields; Stage 2 changes the record shape for every Machine at once.
- **[gap] IDs.** §1 says UUIDv7; existing `task_`, `repo_` and Wave IDs stay valid. The
  migration should say `id` is opaque text and stop promising a format.

## 13. Old assumptions still inside

| Assumption | Where it hides |
| --- | --- |
| A tracker comment is a steer | `work_feed` unifying both kinds |
| There is a process registry | `processes`, reversing LOO-965 |
| Ownership is a per-person log | `work_claims.person_key` on a personal plan |
| A plan belongs to one repository | `root_id`, which makes cross-repository Work unspellable |
| GitHub is a connector like Linear | landing in `connector_state`, though delivery.md makes Git and GitHub the authority core depends on |
| Idle is a status | `sessions.status` |
| One worktree per Task | `workspaces.path UNIQUE` |
| Fewer tables means simpler | three JSON columns holding about ten state machines |

The cross-repository row is a real tension, not a defect to fix here: named areas that
span repositories are wanted, and a per-repository root is what makes names and tracker
links unambiguous. Leave it open and say so in the design.

## 14. What I would do instead

1. `work(id, parent_id, root_id, name COLLATE NOCASE, title, description, rank, ended_at, end_kind, superseded_by_id, …)`. No closure table and no FKs on replicated references; the importer orders and reports `not_taken`.
2. `work_links` holds identity and binding only. Observations go in a Machine-local `link_observations(link_id, revision, observed_at, …typed…)`.
3. Keep `steers(seq, scope, source, revision, …)` and `steer_delivered`. Collapse the four scope columns into `work_id` or `session_id`; that is the real simplification the Work tree buys. Comments stay their own replicated record.
4. Keep pid, OS start and exit on owner rows. No `processes`.
5. Three typed connector tables: `outbox`, `landings`, `cursors`. Decide in writing that only the hub drains the outbox.
6. One inherited `machine` setting, resolved once at first run and recorded on the Work's own claim.
7. Write the sync tables into the schema and count them. Twenty-five honest tables beat fifteen with trapdoors.
