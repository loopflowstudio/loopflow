# Step 5E — deep review before the Step 6 cutover (Task 591524)

Review of the merged rewrite through `4b3d2384a5` (protocol 35, Step 6 delete sweep included). Output: a review page, blocking child Tasks for P0/P1, then stop for sign-off. No cutover, deploy, merge, or change to live stores or installs. Desktop package failure `3e7d7a` is excluded.

## Where things are

- `.lf/scratch/5e/rehearsal.md` — what was run on the private copies and what it showed.
- `.lf/scratch/5e/area{1..5}-*.md` — five read-only code audits (findings, verified-sound lists, gaps). Produced by headless researchers; treat every claim as unverified until checked here.
- `.lf/scratch/5e/client-timings.md` — Step 5D timing evidence (original fb32aa targets, #2164 budgets, recovered wire-28 p95 rows, coverage gap at #2185). Supplied for area 4; keep wire-28 numbers separate from protocol 35.
- `.lf/scratch/5e/briefs/` — the audit briefs.
- Private rehearsal dir `~/.cache/loopflow-5e-rehearsal` (0700, outside Git): `pristine/`, `w1` migrated, `w2` old-binary probe, `w3/fresh`, `w4` restore, `scripts/run.sh` (jailed `lf`), `out/` (raw output with real Work data — never quote). Delete it, and its `/tmp/lf-501-<digest>` socket dirs, after sign-off.

## Pass 1 result

Rehearsed on both copies: 158 → 165 migrations, integrity/FK clean, only `agent_sessions` (+column), `creation_receipts.kind`, ledger changed; reopen twice is a no-op; schema equals a fresh HEAD store; no orphans/cycles; restore of the automatic backup works with the old binary.

### Ledger (severity as currently believed · evidence state)

P1 — candidates for blocking child Tasks
1. **No fail-closed store gate for the released binary.** Observed: `a9c2ac935` opened and wrote the migrated copy (`task.create` receipt). Three audits read the same cause. Cannot be fixed in HEAD for `a9c2ac935`; needs a procedural exclusion checklist in the cutover plan, and a real gate shipped for future contract drops. *Observed.*
2. **The upgrade is unfenced and effects start inside `lf install`.** No "external effects disabled" switch; `plan_switch_fence` is `None` at epoch 4; boot runs retention, tracker watch, recovery (restarts conversations and Runs), Hub sync before "ready". *Read by area 5; not yet observed.* A C.1-style rehearsal server on a copied real store would act on real checkouts — do not start one un-jailed.
3. **Rollback point is not durable.** Backup is `loopflow.db` only, pruned at settlement when no recorded old process remains, gone after 7 days, no restore command, stale-WAL hazard. *Read; backup scope observed; pruning not observed.*
4. **`lf` still writes the committed `.lf/config.yaml`** via served `config.edit` (shared_repo), `config.promote`, and Linear connect (which also commits). *Read here for `config.edit` and connect; no test run.*
5. **The "audited import of `~/.lf/config.yaml`" does not exist.** `work_settings` is empty on both copies. *Read + observed.* Plan step needs a tool or removal.
6. **Optimistic changes fenced on planning-only readings never release** when the answer names other domains (Desktop attend under concurrent Session writes; Mobile pause/run/interrupt). *Read by area 4; unverified.*
7. **Step 5D responsiveness is unproved for the shipped UI.** Native measurement deleted in #2177; harness still selects it; budget check skips metrics with no samples; original targets were missed at wire 28 for every drawn frame. *Deletion and script reference confirmed here; recovered p95 rows not yet traced to their Run record.*
8. **Thread-claim loser Session can never take input** (trigger abort). Laptop copy: 1 such Session, open and interactive, created >7 days ago; mini: 0. Already live (migration applied). *Mechanism read; not executed.* Severity P1 by the audit's rule, arguably P2 at this prevalence — decide after reproducing.

P2 (not blocking unless verification raises them)
- `RUN@generation` ambiguity after reopen: 20 Runs (laptop) / 2 (mini) hold duplicate `(run_id, stop_generation)` checkpoint rows, one open row on each Machine.
- Move arrival is multi-commit with the receipt last; retried delivery can replace a running primary Run.
- Standalone Flow can start beside a live primary Run in one checkout.
- No cross-Machine Run reservation until ownership logs meet (clock-ordered).
- Steer retract by ID misses the copy that moved with the Work.
- Forwarded unpinned `run.answer` is not owner-checked on arrival and its carrier can re-forward.
- Mobile admission = any untagged same-user tailnet node; no pairing.
- `steer.send` exactly-once rests on a 24 h answer record written in a second transaction.
- Mobile Undo can lose to the change it undoes; queued taps replay without a deadline.
- Whole Desktop projection republished and snapshot file rewritten on any Session activity.
- `query_plans.rs`: 25-table `GROWING`, baked statistics, blind to `history.*` — "zero growing scans" unproved. Laptop has 12+ unlisted tables above 10 k rows.
- `history.db` outside ledger, lock and backup (laptop v7, mini v6).
- `lf usage --json`: 64 MB / 10.5 s on the laptop copy.
- Release notes name `lf task reply` / `lf work reply`; HEAD answers "unknown command" (observed).
- `docs/dev/schema-inventory.md` 14 tables behind; plan names `connector_outbox`, which is not a table; `waves.rs` listed for deletion is live.
- Laptop copy holds 1,687 `plan_unsent` rows (mini 0) — unexplained; C.1.3 expects none stuck.

Closed by data on these two stores (keep as code notes, not cutover risks): host-local settings rows (0), in-flight moves (0 `leaving`/`sent`), Waves without Work (0), `closed_by_work_finish` on unfinished Work (0), local `public_name` set (0 → the first-boot overwrite changes nothing here).

## Next pass (2): verify, then fill the rehearsal gaps

1. **Reproduce or refute the P1s that are only read**, smallest check each, one cargo command at a time, `LF_*` unset:
   - #6: Rust test beside `server/answers.rs:194` (answer domains ⊄ planning-only `read_at`), plus read `WorkStore.swift:653` / `PendingChanges.swift:235`.
   - #8: storage test — two Sessions sharing a provider thread through the hygiene migration, input to the loser; or drive it on a `w*` copy.
   - #4: served `config.edit` with `shared_repo` in a jailed fresh home; assert file bytes.
   - #3: `cargo test -p loopflow --lib a_settled_install_keeps_its_clone_while_an_older_build_runs`; restore-with-stale-WAL on a copy.
   - Dup `(run, generation)`: inspect the rows; extend `checkpoint_generations_count_up_within_one_run` locally if cheap.
2. **Jailed server start on the mini copy, then laptop copy** — tighten `jail.sb` first: deny `signal` to non-descendants, deny unix-socket connects under `/Users/jack/.lf` and `/tmp/lf-501-*` other than the copy's own, deny `process-exec` under `/Users/jack`, `/opt/homebrew`, `/usr/local` except the rehearsal binaries. Record: table-hash diff after 90 s, what it tried to launch/contact (from its log), second start idempotence. Stop by PID.
3. **Half-migrated handshake observed**: old CLI → jailed HEAD server on the same copy; record both messages.
4. **Hub convergence (C.1.3)**: find whether two jailed homes can exchange plan pages over a local socket/peer route without SSH; if not, report as an unrehearsable gap with the reason. Explain the laptop's 1,687 `plan_unsent`.
5. **Query plans on real data**: `cargo test -p loopflow-storage --lib query_plans::` as is; then `ANALYZE` a copy and `EXPLAIN QUERY PLAN` the statements behind transcript paging and `lf usage` (trace with a local, uncommitted patch or `sqlite3_trace` via test), flag `SCAN` on any table above 1 k rows.
6. **Trace the recovered Step 5D rows** to Run `run_1a3763e07be1d58abd62e949faa12f50` step 90 before the page cites them.

## Pass 3: deliver

- File blocking child Tasks under 591524 for each surviving P0/P1 (`lf work create … --parent 591524`, no `--run`), one outcome each, with the reproduction. Exclude `3e7d7a`.
- Build the review page (`.lf/scratch/5e/review.html`, light/dark, answer first, verified vs gaps in separate columns, open questions) and present with `lf page open`.
- Remove the rehearsal directory only after sign-off; say so on the page.

## Open questions for sign-off (carry onto the page)

1. Is procedural old-writer exclusion (stop by PID, verify, replace binaries) acceptable for this cutover, or does a gating release go first?
2. Should `lf install` keep the pre-migration clone until an explicit "verified" step and include `history.db`?
3. Is Linear connect writing and committing `.lf/config.yaml` an accepted exception to read-only?
4. Does Step 6 still require the original 16 ms / 100 ms targets, or are the #2164 ceilings the bar — and must a native measurement exist again first?
5. Should Mobile admit every same-user tailnet node or only approved devices?
