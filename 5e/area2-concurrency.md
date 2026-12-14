# Step 5E · Area 2 — Concurrency, single-writer & crash recovery

Read-only audit at HEAD `4b3d2384a5`. Nothing was built, run, or queried; every
claim below comes from reading source and migrations. Paths are relative to the
repository root. "Storage" = `rust/loopflow-storage/src`, "execution" =
`rust/loopflow-execution/src`, "cli" = `rust/loopflow/src`.

Seven findings (one conditional P1, four P2, two P3), then what was traced and
found sound, then what was not established.

## Findings

### [P1 if the query below returns rows, else P2] A Session that lost a duplicate provider-thread claim can never take another input

- Claim: `pre_5c_run_session_history_hygiene` awards each provider thread that
  two Sessions recorded to one of them (live first, then latest opened). The
  loser keeps `agent_sessions.provider_thread` pointing at a thread it no longer
  owns. Appending any input to the loser runs an `UPDATE` whose SET list names
  `provider` and `provider_thread`, so `session_thread_claim_update` fires and
  aborts with `provider thread belongs to another Session`. Resuming that
  Session, steering it awake, or chatting to it from Mobile fails with a raw
  SQLite error, permanently.
- Evidence:
  - Storage `migrations/single_writer_run_session_steer_move.sql:434-438`:
    `BEFORE UPDATE OF provider_thread,provider ON agent_sessions WHEN NEW.provider_thread IS NOT NULL AND EXISTS(SELECT 1 FROM session_threads WHERE provider=COALESCE(NEW.provider,'') AND provider_thread=NEW.provider_thread AND session_id<>NEW.id) … RAISE(ABORT,…)`.
  - Storage `migrations/pre_5c_run_session_history_hygiene.sql:123-136`: the
    dedupe rewrites only `session_threads`; no statement clears the loser's
    `agent_sessions.provider_thread`.
  - Storage `sqlite/sessions.rs:2686-2692` (`replace_input_in`, reached from
    `replace_session_input_prepared` at `:2092-2114` and `:843`):
    `UPDATE agent_sessions SET current_capture=?2,…,provider=?5,…,provider_thread=CASE WHEN provider IS ?5 THEN provider_thread END WHERE id=?1`.
    Same provider ⇒ `NEW.provider_thread` is the unowned thread ⇒ abort.
  - No non-test Rust matches the trigger's message (`grep "belongs to another Session"`
    finds only the unrelated *capture* check at `sessions.rs:2546`), so it
    surfaces as `StoreError::Sqlite`.
- Status: VERIFIED-BY-READING for the mechanism. Untraced: how many such
  Sessions the two live stores hold, and whether any is still open.
- Smallest check (SQL on a migrated store copy; any row with `completed_at IS NULL` makes this P1):
  ```sql
  SELECT s.id, s.completed_at IS NULL AS open, t.session_id AS owner
  FROM agent_sessions s
  JOIN session_threads t ON t.provider=COALESCE(s.provider,'')
                        AND t.provider_thread=s.provider_thread
  WHERE t.session_id<>s.id;
  ```
  Then a storage test: two Sessions sharing a thread through the migration,
  `replace_session_input_prepared` on the loser, expect success.
- Same trigger, second door (INFERRED, hook error handling untraced): a provider
  that switches conversation inside a running Session to a thread another
  Session registered (Claude `/resume`) makes `with_provider_context`'s
  `UPDATE agent_sessions SET provider_thread=?2` abort
  (`sqlite/steers.rs:118-122`). The Session keeps its old selection, so every
  later boundary returns `InvalidAuthority("Context callback names native conversation …")`
  (`steers.rs:124-128`): no steer delivery and no turn recording for the rest of
  that conversation.

### [P2] Reopening Work resets the restored checkpoint to generation 1, so `lf run RUN@1` answers a different checkpoint

- Claim: generations count up per Run (`park_in`), and `RUN_ID@N` is the fenced
  address lf prints. The reopen trigger restores a checkpoint closed by Work
  completion with a hard-coded generation `1`. Run parks at A (gen 1, answered),
  later parks at B (gen 2); Work is completed and reopened; B comes back as
  gen 1. A stale `lf run RUN@1` meant for A now resolves to restored B and
  answers it `continue`, advancing past a review nobody gave. It should have
  read `AlreadyAnswered`.
- Evidence:
  - Storage `migrations/pre_5c_run_session_history_hygiene.sql:95-100`:
    `INSERT INTO run_steps(run_id,started_at,stop_kind,stop_generation,stop_payload) SELECT r.run_id,unixepoch(),s.stop_kind,1,s.stop_payload …`.
  - Storage `sqlite/runs.rs:20-24` (`park_in`): `COALESCE((SELECT MAX(s.stop_generation) …),0)+1`.
  - Storage `sqlite/runs.rs:42-46` (`run_checkpoint_step_in`):
    `WHERE run_id=?1 AND stop_kind='checkpoint' AND stop_generation=?2 ORDER BY ended_at IS NULL DESC, seq DESC LIMIT 1` — the open restored row beats the answered original.
  - Cli `lf/commands/run_target.rs:157` prints `lf run {run_id}@{generation}`;
    `:197-203` and `:215-222` resolve run+generation through `run_checkpoint_step`.
  - The pinning test `finished_work_hides_its_run_and_checkpoint_until_reopened`
    (`sqlite/runs.rs:926`, body near `:1043-1071`) addresses by step ID on a Run
    with one checkpoint, so it cannot see this.
- Status: VERIFIED-BY-READING. Step-ID addressing (`run_step_id` + generation) is
  not affected: the restored row has a fresh ID.
- Smallest check: extend `checkpoint_generations_count_up_within_one_run`
  (`sqlite/runs.rs:1116`): park, answer, park again, complete, reopen, then
  assert `run_checkpoint_step(run, 1)` returns the *first* step's ID and the
  restored stop carries generation 3. Fix is `MAX(stop_generation)+1` in the trigger.

### [P2] A move arrival is several commits with the receipt last; a retried delivery replaces a Run that may already be running

- Claim: the target applies a move as separate transactions (pause, auto, open,
  steers, Run, ownership marker, checkout, transcript) and records the arrival
  receipt only after all of them. If a late step fails (checkout, transcript
  import), the target already owns the Work and holds a primary Run, with no
  receipt. If the Work is then run on the target and the source repeats the
  delivery, `receive` sees no receipt and applies everything again:
  `place_moved_task_graph` marks the live primary Run replaced under its carrier
  and installs the packet's stale position, and pause/auto are overwritten.
  The old carrier keeps running steps in the checkout while a new primary can
  be started beside it.
- Evidence:
  - Execution `ops/work_move/packet.rs:740-753`: `if let Some(receipt) = store.sqlite.move_arrival(&move_id)? { return … }` … `let session = receive_move(store, moved).await?;` … `// A failed transcript import must leave the checked move available for retry.` `let receipt = store.sqlite.record_arrival_here(…)?;`
  - Execution `ops/work_move/packet.rs:871-895` (`take_in_task`): five separate
    store calls, then `ingest_ownership_marker`, then checkout.
  - Storage `sqlite/task_work.rs:856-858`: `super::runs::admit_in(&tx, task, &record.graph, &record.step, true)?;` and `sqlite/runs.rs:87-94`: with `replace`, `UPDATE runs SET replaced_at=?2 WHERE task_id=?1 AND is_primary=1 AND replaced_at IS NULL` — no check that the Run has a live carrier.
- Status: VERIFIED-BY-READING for the code path. The Run does not start by
  itself in the gap (the placed Run has no `run_pid`, so `died_run` ignores it,
  `ops/task/run_recovery.rs:121-124`); it takes a person's `lf run` on the
  target between the failed arrival and the retry. Not traced: whether the
  source always retries a delivery whose reply was an error.
- Smallest check: execution test — `receive` a move whose history import fails,
  start the Run on the target, `receive` the same packet again, assert the Run
  row is untouched (`replaced_at IS NULL`, same `run_id`).

### [P2] A standalone Flow starts in a Workspace whose primary Run is live; the opposite check sits outside the admission transaction

- Claim: `lf flow run <name>` / `flow.run` inside a Work's checkout registers a
  non-primary Run attributed to that Work without asking whether the primary
  Run is running. Two Graphs then drive agents in one checkout. The primary side
  does refuse when a standalone Graph is live, but it reads that before the
  admission transaction and does not read it again inside, so the two can also
  cross.
- Evidence:
  - Cli `lf/commands/graph.rs:53-54`: `// A named Graph runs here with the checkout's context; only \`task run\` advances the Task's Graph and requires admission to start Task work.`
  - Storage `sqlite/graph_inventory.rs:626-634`: the insert's only guard is
    `WHERE ?12 IS NULL OR EXISTS(SELECT 1 FROM primary_runs WHERE task_id=?4 AND lf_process_id=?12)`; `?12` is the carrier, NULL for a standalone Graph.
  - Storage `sqlite/task_work.rs:131-150` (`starting_task_in`): a Graph started in
    a checkout takes that checkout's Work.
  - Execution `ops/task.rs:1163-1169`: the primary's refusal
    (`open_graph_execution`) runs in `select_task_run_at`; nothing equivalent is in
    `admit_workspace_and_run` (`sqlite/run_admission.rs:186-345`).
  - Cli `lf/commands/graph.rs:836-861`: the checkout flock (`lock_task_checkouts`)
    is held across `record_graph` and released, so it serializes registration
    but no reader checks under it.
  - The unique indexes cover primaries only
    (`single_writer_run_session_steer_move.sql:73-79`, all `WHERE … is_primary=1`).
- Status: VERIFIED-BY-READING. Open question, not a defect by itself: concurrent
  *Sessions* in one checkout are intended; whether a second *Graph* is intended
  is contradicted by the comment at `sqlite/task_work.rs:500-503` ("still keeps a
  second run from starting beside it").
- Smallest check: CLI fixture test — admit a primary Run parked mid-step, run
  `lf flow run <any>` in its checkout, assert a refusal naming the Run.

### [P2] No cross-Machine reservation: two Machines both admit a primary Run until their ownership logs meet

- Claim: every uniqueness guarantee on `runs` is per store. Across Machines the
  only fence is the ownership log, which each Machine reads from its own copy.
  A Machine that has not yet received the other's claim (sync lag, or the laptop
  was asleep or offline) reads the Work as unowned, claims it and admits a Run.
  Both Runs execute, each in its own checkout on the same branch name, until
  the earlier claim arrives and interrupts the later one.
- Evidence:
  - Storage `sqlite/run_admission.rs:234-250`: `ownership.matches_task_in` then
    `claim_in` / `place_task_in`, all against the local store.
  - Storage `sqlite/task_ownership.rs:461-493` (`route_in`, `require_writer_in`):
    refusal ("ownership is written on Machine …") depends on `reading.owner`
    from the local log.
  - Storage `sqlite/task_ownership.rs:160-174` (`standing`): a claim loses when
    its writer had not seen the standing one; `:849-857` and `:870-876`: the
    loser gets a steer and a `TaskEventKind::Interrupt` when the entry is ingested.
  - Order is `wall_clock_ms()` (`:721-737`), so with skewed clocks the Machine
    that really started second can win and interrupt the first.
- Status: INFERRED as a live risk — the mechanism is read end to end in storage,
  but not: how fast an ownership entry reaches the other Machine (Hub and
  tracker paths), whether `run.admit` from a client is always routed to the
  owning Machine first (`Runs::OnWork` suggests yes for served writes), and what
  the two pushes to one branch do.
- Smallest check: `step4_single_writer_e2e.rs::multi_machine_reads_and_forwarded_replies`
  style test with two homes: admit on A, admit on B before exchanging plan
  carriers, exchange, assert exactly one Run stays live and the other's carrier
  exits. For cutover: confirm both Machines are connected and synced before
  enabling external effects.

### [P2] A steer cannot be retracted where it will be read once its Work has moved

- Claim: steer IDs are minted per Machine; the cross-Machine name is the
  `origin_id` derived from `source`. `steer.retract` takes a `steer_id` and
  routes to the Machine running the Work. After a move, the unread steer
  travelled in the packet and was saved on the target under a new ID, so the
  routed retract answers "not saved on this Machine"; pinned to the source it
  reports `Retracted` while the target's copy is still delivered.
- Evidence:
  - Storage `sqlite/steers.rs:493-497` (`save_in`): `INSERT INTO steers(id,…) VALUES(?1,…)` with `uuid::Uuid::new_v4()`; dedupe is `ON CONFLICT(source,revision)`.
  - Storage `sqlite/steers.rs:834-842` (`pending_task_steers`) feeds the packet;
    `:868-880` (`place_moved_task_steers`) re-saves on the target.
  - Storage `sqlite/steers.rs:884-908` (`retract_steer`): by `id` only.
  - Cli `lf/commands/write.rs:484-490`: `retract_steer(steer_id)?.ok_or_else(… "steer {steer_id} was not saved on this Machine")`; routing `server/catalog.rs:284` `write("steer.retract").runs(OnMachineOrWork)`.
- Status: INFERRED. Untraced: whether Desktop/Mobile re-read the steer list from
  the target after a move (they would then hold the target's ID and retract
  correctly), and whether the same split exists for Work steers saved "Here" and
  also at the owner (`SteerReached::{Owner,Shared,Here}`).
- Smallest check: two-home test — steer Work on A, move to B, `steer.retract`
  with A's ID routed by Work; expect the B copy retracted (look up by origin).

### [P3] A served write's remembered answer is saved after the write, not with it

- Claim: the idempotency record is written by a second transaction once the
  operation returns. A server death, or a failed `record_command_answer`
  (it only warns), between the two makes a retry with the same key run the
  operation again. `run.answer` and `run.admit` are safe (CAS and creation
  receipt). A write with no identity of its own repeats: `steer.send` to a
  Session, Wave or repository mints a fresh `source` per call, so the reader
  gets the steer twice.
- Evidence: Cli `server/answers.rs:125` `let result = run();` … `:147-159`
  record afterwards, `tracing::warn!(… "answer was not remembered; a repeat runs again")`.
  Storage `sqlite/steers.rs:947-964` (`save_scope_steer`) passes
  `&uuid::Uuid::new_v4().to_string()` as the source. Also `answers.rs:67-76`:
  a repeat waits on a `Condvar` with no deadline, so a hung first write parks
  every repeat of that key.
- Status: VERIFIED-BY-READING. Narrow window; listed so the review does not
  claim exactly-once for served writes in general.
- Smallest check: unit test in `server/answers.rs` — make `record_command_answer`
  fail once, repeat the key, count runs.

### [P3] Steer delivery is at-least-once on a 15-second wall-clock claim

- Claim: a claim that is not stamped within 15 s lapses and the steer is handed
  out again. A wake that typed the steer into a terminal and then died, or a
  laptop that slept between claim and stamp, delivers it twice. A lapsed claim
  also blocks retraction for good (`Claimed`) although nothing was read yet —
  truthful only because the steer is delivered later.
- Evidence: Storage `sqlite/steers.rs:595` `const CLAIM_SECS: i64 = 15;`, `:599-606`
  (`unread`: `d.delivered_at IS NOT NULL OR d.claimed_at>unixepoch()-15`), `:888-899`
  (retraction refused on any `steer_delivered` row).
- Status: VERIFIED-BY-READING; stated as intended in `migrations/steer_delivered.sql:1-6`.
- Smallest check: none needed; record the guarantee as at-least-once.

## Verified sound

Each line: the invariant, where it is enforced, the test that pins it.

1. **One primary Run per Work, one live primary per Workspace (per store).**
   `runs_standing_work`, `runs_live_primary_workspace`, `runs_live_primary_unplaced`
   — `migrations/single_writer_run_session_steer_move.sql:73-79`. `admit_in`
   inserts only `WHERE NOT EXISTS(SELECT 1 FROM primary_runs WHERE task_id=?1)`
   (`sqlite/runs.rs:95-101`). Test: `run_admission.rs::run_admission_commits_once_and_recovers_an_unrealized_workspace` (`:428`).
2. **Admission is one `BEGIN IMMEDIATE`: Workspace reservation, Run, receipt.**
   `sqlite/run_admission.rs:201-344`; the fresh-run check is repeated inside the
   transaction (`:207`, `require_new_run_in`), and the continue path compares the
   whole saved row (`:214-219`). Same test asserts exactly one `BEGIN IMMEDIATE`
   and one `COMMIT`, and that a failure after the reservation leaves no
   Workspace, Run or receipt.
3. **Lost-reply recovery of `run.admit`.** Replay by `creation_id` returns the
   original IDs, even after replacement (`run_admission.rs:197-205`, `replay_in`);
   different content under one ID is refused (`sqlite/creation.rs:224-246`).
   A request flock (`creation::lock`) serializes repeats in
   `ops/run/admission.rs:79`. Reattachment after a dead first carrier is a CAS
   on the old carrier and refuses once a Graph registered for it
   (`run_admission.rs:359-383`).
4. **Two carriers cannot both take one Run.** `start_run_in` updates only where
   `step`, `lf_process_id`, parked checkpoint ID and `graph` all still match
   (`sqlite/task_work.rs:262-292`); a Graph registers only while its carrier
   holds the Run (`graph_inventory.rs:632-634`, error "The Work's Run now has
   another carrier"); the child also checks its parent is the carrier
   (`lf/commands/graph.rs:85-89`). Restart after a carrier death is a CAS on
   `(carrier, restarts)` before spawning (`task_work.rs:1058-1075`,
   `ops/task/run_recovery.rs:183-189`), and a live attempt blocks it (`:139-141`).
5. **A checkpoint is answered once; answer and advance commit together.**
   `answer_in` runs under `BEGIN IMMEDIATE`: re-reads the stop, requires the Run
   unchanged and uncarried, advances the cursor, then stamps the answer
   `WHERE id=?1 AND stop_generation=?5 AND answered_at IS NULL AND ended_at IS NOT NULL`
   and requires one row (`sqlite/runs.rs:724-803`). Nothing commits unless
   `Accepted` (`:120-124`). The loser reads the winning answer. There is no
   crash point between "answer recorded" and "step advanced". Tests:
   `step4_single_writer_e2e.rs::two_replies_to_one_checkpoint_advance_the_run_once` (`:91`),
   `runs.rs::migrated_checkpoint_replies_advance_once_and_keep_quota_recovery` (`:1427`).
6. **A missing generation is still fenced.** `ops/run/checkpoint.rs:83-86` pins
   the generation just read before preparing the cursor; a stale generation or a
   closed stop is `Stale` (`runs.rs:707-716`). Step IDs are unique per stop.
7. **Answer after completion / after reopen (#2147), by step ID.** Completion
   closes the stop and replaces the Run; a late reply is `Stale`; reopen mints a
   new step ID (`pre_5c_run_session_history_hygiene.sql:65-100`). Tests:
   `runs.rs::finished_work_hides_its_run_and_checkpoint_until_reopened` (`:926`),
   `::reopening_work_does_not_restore_a_checkpoint_skipped_before_completion` (`:1077`),
   `::finished_work_refuses_late_carrier_arrival_and_distinguishes_supersession` (`:1217`).
   (Run+generation addressing is the P2 above.)
8. **The carrier of an accepted answer is the process that committed it.** A
   served `run.answer` runs in a detached CLI that does the CAS and then carries
   the Graph (`lf/commands/graph.rs:506-573`), so a crash after commit leaves a
   Run with a recorded, dead carrier — exactly what run recovery restarts.
9. **Pause and launch exclude each other.** Both take the `admit-<task>` flock
   (`ops/task/pause.rs:17-27`, `:107-116`); the pause row and its stopping
   identities commit together (`sqlite/task_pause.rs:147-180`). An explicit
   answer or `lf run` after a pause releases the hold in the answering
   transaction by design (`runs.rs:745-747`).
10. **Landing: one active receipt per PR, generation-fenced supervisor.**
    `idx_pr_landings_active` (`migrations/workspace_delivery.sql:219-220`);
    join / supersede / insert in one immediate transaction
    (`sqlite/pr_landings.rs:192-303`); claim and every update are
    `WHERE generation=? … AND superseded_at IS NULL AND {LANDING_WORKSPACE_LIVE}`
    (`:369-387`, `:402-421`), so a supervisor that slept past its heartbeat or
    whose Workspace ended or changed owner writes nothing. Test:
    `pr_landings.rs::landing_claims_join_and_fence_stale_generations` (`:467`).
11. **Land and sync exclude each other** on one flock:
    `lock_task_pr_mutation` in `ops/land.rs:55,171` and `ops/sync.rs:386,497`.
12. **An owned Workspace ends only through its retirement receipt**
    (`retire_owned_workspace`, `workspace_delivery.sql:193-199`), and retirement
    checks live execution first (`ops/task/retirement.rs:257-263`).
13. **Move settlement is fenced by move ID.** Only a receipt naming the sent
    move settles it; a repeated arrival returns the first receipt; an older
    receipt cannot release a reclaimed Work (`sqlite/work_moves.rs:146-166`,
    `:253-330`). Tests: `work_moves.rs::only_the_receipt_naming_the_sent_move_settles_it` (`:438`),
    `::a_repeated_arrival_returns_the_first_receipt` (`:461`).
14. **Retraction and claim cannot both win.** Both are immediate transactions;
    triggers `steer_retracted_before_claim` and `steer_claim_after_retraction`
    back them (`single_writer_run_session_steer_move.sql:836-843`); retracted
    steers leave every reader's set (`sqlite/steers.rs:558`) and the move packet
    (`:838`). Test: `steers_tests.rs::a_steer_retracts_only_before_any_session_claims_it` (`:247`).
15. **Copied Session inputs have their own key space.** Export prefixes
    `input:` (`sqlite/machine_records.rs:216-228`), the migration re-keys copies
    already held (`single_writer_run_session_steer_move.sql:827-829`), and import
    upserts on `(origin_machine_id,kind,key)` (`machine_records.rs:333-338`).
    The "can appear twice" release note covers only a mixed-version pair;
    upgrading both Machines together avoids it. Inputs are immutable and
    undeletable by trigger (`:811-820`).
16. **Transaction discipline.** Every write connection sets
    `TransactionBehavior::Immediate` as its default, `foreign_keys=ON`, and a
    15 s busy timeout (`sqlite.rs:95`, `:131-143`), so `conn.transaction()` call
    sites are immediate too; pooled connections were configured when first
    opened (`:789-803`). Multi-statement reads use savepoints (e.g.
    `run_admission.rs:140`, `runs.rs:147`, `work_moves.rs:207`). History writes go
    to `history.db` after the state commit and fail as recording gaps
    (`sqlite.rs:309-339`).
17. **Long deadlines use `SystemTime`**: recovery watcher, maintenance (hourly
    and daily), tickets, continuity TTL (`server/recovery.rs:12`,
    `server/maintenance.rs:10-51`, `server/ticket.rs:9`, `server/continuity.rs:4`).
    `Instant` appears only on deadlines of seconds (pause drain 2 s, checkout
    lock 2 s, peer reads).

## Gaps

- **Nothing was executed.** No test, build or query ran; "pinned by test X" means
  the test exists and reads as covering the claim, not that it passes at HEAD.
- **Prevalence on the real stores** for the P1: needs the query above against
  the rehearsal copies (another auditor owns those).
- **Session recovery** (`sqlite/session_recovery.rs`, `server/recovery.rs` beyond
  its first 80 lines, `server/wake.rs`): the "store counts each start, so one
  death never starts two providers" claim was not traced; only the Run-carrier
  twin was. Two servers on one home were not examined.
- **Cross-harness move / `session.switch`** (`ops/session/switch.rs`,
  `provider_conversation::select`): not read. The thread-ownership trigger
  (first finding) is the obvious place a switch back to an earlier provider
  thread could abort; unverified.
- **Retirement vs reopen**: retirement holds `workspace-locks/<task>.lock` while
  admission holds `admit-<task>`; whether reopen takes the retirement lock, and
  what a reopen finds if the worktree was already removed, was not traced.
- **`workspace.commit` / `workspace.sync` / `workspace.file_save` while a Run
  writes**: guards in `ops/workspace.rs` were not read beyond the function list.
- **Ownership propagation timing** (Hub carriers, tracker comments) and the
  interrupt consumer end to end — only the storage half of the cross-Machine
  finding is read.
- **Steer wake path** (`server/wake.rs`, 2,546 lines) and `after_turn` delivery:
  storage claims were read; the server's claim → type → stamp sequence was not.
- **`creation_dispatches`**: schema and accessors read; the gateway's forward /
  recover sequence (`lf/commands/write.rs:960-1010`) only skimmed.
- **`SQLITE_BUSY` past 15 s**: no retry layer was found above the busy timeout;
  callers surface the error. Whether any served write maps it to
  `outcome_unknown` (and so is not remembered) was not checked per operation.
