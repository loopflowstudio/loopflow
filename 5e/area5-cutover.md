# Area 5 — Cutover & rollback readiness (Step 5E, HEAD 4b3d2384a5)

Read-only audit of `subplan-cutover.md` against code. Old build = `a9c2ac935`
(`v0.16.1-56`, protocol 26, 158 migrations). HEAD = protocol 35, 165 migrations.
Paths are relative to the checkout unless absolute. "OLD:" means read with
`git show a9c2ac935:<path>`.

Answer in one paragraph: the plan's two load-bearing guarantees — "old binaries
cannot reopen/write after cutover (schema gate fails closed)" and "a rollback
point exists before external effects start" — are not provided by the code.
The released binary admits a store with a newer ledger tail by design, this
upgrade takes no server fence, `lf install` starts the new server (and its
effects) in the same command that migrates, and the only automatic backup is
deleted at settlement precisely when the Machine was quiesced as the plan asks.
All of it is survivable for *this* upgrade because the 7 pending migrations are
additive, but the exclusion and rollback have to be done by hand, outside `lf`.

## Findings

### [P1] The released binary has no fail-closed gate against a newer store; it opens and writes it
- Claim: after cutover any surviving `a9c2ac935` process (or a fresh launch of
  that binary) opens the migrated `loopflow.db`, passes validation, and writes.
  C.2.1's "protocol/schema gate fails closed" holds for the protocol only.
- Evidence:
  - OLD `rust/loopflow-storage/src/migration_runner.rs:1335-1345`
    `pending_migrations`: `if applied.starts_with(&known) { return Ok(&[]); }` —
    a ledger that extends the old catalog owes nothing. The "unknown to lf … a
    newer lf migrated this store; run `lf install`" error (`:1350`) fires only
    when the applied history is *not* a superset prefix.
  - OLD `:1452-1462` `validate_applied_schema`: `None => Ok(())` when
    `applied.len() > set.len()` — no schema comparison at all for a newer store.
  - OLD test `a_newer_tail_changes_nothing_this_build_validates` (`:3473`)
    pins this as intended, including `ALTER TABLE waves DROP COLUMN` and
    `DROP INDEX` by the newer build. HEAD keeps the identical test (`:3447`).
  - `reader_floor` is not a gate for this binary: HEAD `:1057-1061` "Builds
    released before the floor's deletion read `reader_floor` … This build reads
    it for nothing"; OLD has the same `carry_reader_floor` (`:1088`) and never
    reads the column.
  - `installation.rs` is byte-identical in both builds (`git diff` empty). The
    one check that refuses a superseded binary — `authorize_for_switch`
    `:1340-1344` "inactive retained install artifact {} cannot start as {:?}" —
    has no production caller except switch recovery (`install.rs:2505`, `:2875`).
    `authorize_server_start` (`installation.rs:1088-1108`) returns `Ok(())`
    unless a switch receipt *with a server fence* is present.
  - All 7 pending migrations are additive or shape-preserving
    (`creation_dispatches`, `work_attend_receipts`: new tables;
    `idle_stopped_at`: nullable column + index; `machine_session_candidates`:
    index; `workspace_shell_ownership`: rebuilds `desktop_shells` with the same
    columns, `task_id` now nullable; `work_create_receipt_kind`: one `UPDATE`;
    `retire_step6_remnants`: four `-- leaving:` comments, no DDL). Nothing the
    old binary writes is dropped, so no statement fails "at the statement that
    reads it" either.
- Per old-writer class (what stops it from writing the migrated store):
  | class | gate | note |
  |---|---|---|
  | old CLI → new server RPC | protocol: `service.rs:796` "Server speaks protocol revisions 35–35; the client speaks 26–26; update the client" | sound |
  | old CLI direct store writers (`lf __run`, `lf __step`, `lf session serve`, harness exit/native_session, session_record, rental recovery — OLD has direct `open_sqlite` in ~30 modules) | none | admitted by the ledger rule above |
  | old `lf server run` started by hand or left running | none after settlement | see next finding |
  | terminal holders (`~/.lf/holders/<short>`) | none needed for the store: `terminal_holder.rs` opens no store. Wire `REVISION` is 5 in both builds, so a new client attaches to an old holder | holder keeps running the old `lf session serve` child, which is a direct writer |
  | harness hooks | hook command embeds `resolve_lf_binary()` (`context_block.rs:282`), i.e. the app helper or the entry gate — a stable path that is the *new* lf after the switch | old Sessions' hooks run new code; not an old writer |
  | `history.db` writers | none: OLD `history.rs` upgrades only `if version < 6`; HEAD sets `user_version` 7 | old writer keeps appending with old statements |
  | Desktop bundled lf | replaced in the switch (`activate_switch_targets`); a still-running old app is quit by `quiesce_switch_app` | sound if the app target is part of the install |
  | Mobile | protocol 35 handshake | sound |
  | cron (`lf install schedule`) | runs the entry → new lf | not an old writer; but it can *start* an upgrade unattended |
  | raw sqlite / scripts | none | — |
- Known wrong result from an admitted old writer: it records creation receipts
  with `kind='task.create'` after `work_create_receipt_kind.sql` ran its one
  `UPDATE`; HEAD looks receipts up as `WORK_CREATE_KIND = "work.create"`
  (`sqlite/creation.rs:9`), so a retried create no longer finds its receipt.
- Status: VERIFIED-BY-READING for the ledger rule, schema rule, and absence of
  callers. INFERRED that no *other* startup check in the old binary refuses
  (I searched `validate_sqlite_schema`/`pending_shared_migration`/`authorize*`
  callers; I did not read every old `main` path).
- Smallest check: on a migrated *copy* in a private `LF_HOME`, run the retained
  old binary: `LF_HOME=<copy> ~/.lf/bin/lf-<old digest> work ls` — expect it to
  succeed. Unit-level: OLD `cargo test -p loopflow-storage --lib a_newer_tail_changes_nothing_this_build_validates`.
- Consequence for the plan: exclusion must be procedural — stop every old
  process by PID and verify with `lf monitor ps` (BINARIES shows `superseded`)
  before and after. If a real gate is wanted it has to ship in a release
  *before* the one it protects; nothing at HEAD can add it to `a9c2ac935`.

### [P1] This upgrade is unfenced: the old server keeps writing through the migration, and the new server starts inside `lf install`
- Claim: `lf install` does not stop the running old server before migrating,
  and starts the new server (with all effects) before anyone can verify the
  migrated store. C.2.2's "run migration with external effects disabled; run
  anti-join & integrity verification" has no code path.
- Evidence:
  - `install.rs:2389-2393` `plan_switch_fence` returns `None` unless
    `pending_planning_epoch` is `Some`. `installation.rs:383-396` returns
    `Some` only when the store's epoch `<` the catalog's.
    `migration_runner.rs:65-69` boundaries are `unify_work_tree`(2),
    `personal_root_key_settings_usage_rollups`(3), `usage_routing`(4); all three
    exist in OLD's migrations directory, so the live stores are already at 4.
  - Unfenced path: `install.rs:3109-3112` `advance_switch_store` →
    `run_switch_candidate` → `open_for_promotion`. No `stop_server`.
  - `install.rs:3240-3244`: an unfenced promote then calls
    `refresh_after_promotion` → `lf install server` → `installation/server.rs:21-39`
    `ensure()`: a server answering with another sha is replaced
    (`register(&home, &executable, before.listening)`).
  - No disable switch exists: grep for `external.effects|effects_disabled|LF_OFFLINE|LF_NO_|LF_DISABLE|quiesce`
    under `rust/loopflow/src/server`, `machine/`, `lf/mod.rs` returns nothing.
  - What starts at server boot, in order (`server/service.rs:374-414`):
    1. `maintenance::start()` — `maintenance.rs:25-40`: `retention_due = now`,
       so store retention (`store::retention::prune`) and file retention run
       immediately, then hourly.
    2. `ops::tracker_events::watch_owned_work(None)` — `tracker_events.rs:257-262`:
       no initial sleep when `graph_task` is `None`; Linear reads/sends start.
    3. `recovery::start(terminals)` — `recovery.rs:59-68`: opens the store at
       once and runs `recovery.read_with` / `wake.read` / `idle.read` (relaunch
       of due conversations and Runs).
    4. `plan_sync::start` — Hub exchange worker plus `watch_trackers`.
    5. `remote::manage(mobile::configured(), …)`.
    All of these precede "Loopflow server ready" (`:442`).
- Status: VERIFIED-BY-READING (fence condition, unfenced path, boot order).
  INFERRED: which of `pr_landings` supervision and rentals are driven from
  `recovery.read_with` versus from separate `lf` processes — not traced.
- Smallest check: in a private `LF_HOME` holding a migrated copy, start the
  server with tracker/GitHub test URLs (`LF_TEST_MACHINE_LINEAR_URL`,
  `LF_TEST_MACHINE_GITHUB_URL`) pointed at a recorder and count requests in the
  first 60 s. For the fence: `installation.rs` test near `:1882` covers the
  fenced case only; a test that asserts `plan_switch_fence` is `None` for a
  store at epoch 4 would pin the unfenced behaviour.
- Workable procedure with today's code: stop the server and every old process
  by PID first; take the manual backup; migrate with the network path to
  trackers/GitHub/Hub unavailable or on a copy in a private `LF_HOME`; verify;
  only then let `lf install` run on the live home. `LF_INSTALL_CLI_ONLY` exists
  (`published.rs:248`) but I did not trace whether it skips server start.

### [P1] The rollback point is not durable: the pre-migration clone is deleted at settlement on a quiesced Machine, covers only `loopflow.db`, and has no restore command
- Claim: follow C.2.1 (stop all old writers), run `lf install`, and the only
  backup `lf` takes is gone before the command returns. If any old process
  survives it is kept for at most 7 days. `history.db` is never backed up.
- Evidence:
  - `migration_runner.rs:540-607` `backup_before_migration` snapshots `path`
    only (`loopflow.db`) to `loopflow.db.backup-<previous version>-<16 hex>`;
    `history.db` (`history.rs:17`) is not touched.
  - `install.rs:2699-2710` `settle_migration_backups`:
    `Ok(inventory) if inventory.superseded().next().is_some() => {}` /
    `Ok(_) => prune_migration_backups(store, 0)`. Called unconditionally from
    `finish_switch` (`:2657`). Test `a_settled_install_keeps_its_clone_while_an_older_build_runs`
    (`:3318`) asserts the deletion: "nothing restores a clone no older build needs".
  - `binaries.rs:107-123, 147-157`: `inventory()` counts only *recorded*
    unfinished lf Processes in the store; an unrecorded old process does not
    keep the clone.
  - `store/file_retention.rs:21, 231-248`: hourly maintenance drops the last
    clone once the newest migration is ≥ 7 days old.
  - No restore path: `install.rs:2339` `restore_switch` only clears the receipt,
    and `installation.rs:1198-1212` `clear_switch` refuses once the store
    advanced ("cannot be cleared without evidence its store did not advance").
    `docs/troubleshooting.md:313` documents pruning only. No doc or command
    names a restore.
  - Old binaries: the previous CLI stays on disk as `published_fallback`
    (`install.rs:2740-2747` keeps it from `prune_superseded_artifacts`), one
    generation deep; nothing selects it.
  - Sidecars: the clone is sealed single-file (`:581-584`,
    `PRAGMA journal_mode = DELETE`). A manual restore that copies it over
    `loopflow.db` and leaves the live `loopflow.db-wal`/`-shm` in place lets
    SQLite replay post-migration WAL frames onto the pre-migration file.
- Status: VERIFIED-BY-READING for scope, deletion, and absence of restore.
  INFERRED for the stale-WAL outcome (SQLite behaviour, no code here to trace).
- Smallest check: `cargo test -p loopflow --lib a_settled_install_keeps_its_clone_while_an_older_build_runs`
  already proves the deletion. For restore: on a rehearsal copy, migrate, write
  one row, restore the clone without removing `-wal`, run
  `PRAGMA integrity_check; SELECT count(*) FROM schema_migrations;`.
- What the plan needs instead: a manual, timestamped snapshot of *both* files
  per Machine (`copy.rs::snapshot` is library-only — there is no CLI for it;
  `sqlite3 <db> ".backup <dest>"` or `VACUUM INTO` with every writer stopped
  does the same), stored outside `~/.lf` name patterns `lf` prunes; a copy of
  the old CLI binary and app bundle; and a written restore that stops all
  processes, replaces both `.db` files, and deletes both stores' `-wal`/`-shm`.

### [P2] `history.db` sits outside the ledger, the migration lock, and the backup
- Claim: `history.db` moves from `user_version` 6 to 7 the first time any HEAD
  process opens a history writer, not during `lf install`; an old writer is not
  refused afterwards; restoring `loopflow.db` alone leaves history ahead of
  state.
- Evidence: `history.rs:20` `VERSION = 7` (OLD `:21` = 6); `:520-550` `upgrade`
  runs in `open_writer`, gated only by `version < VERSION`; the 6→7 delta is one
  index (`turns_usage`, `:120-121`). `usage_rollups.rs:262-310` ties rollups to
  `history_meta.generation`, so a replaced history file is detected for
  rollups; nothing reconciles `session_export_changes` or turns that reference
  Sessions absent from a restored `loopflow.db`.
- Status: VERIFIED-BY-READING for versioning and backup scope. INFERRED for the
  post-restore inconsistency (I did not trace the export-cursor readers).
- Smallest check: after a paired restore rehearsal,
  `SELECT count(*) FROM history.turns t WHERE NOT EXISTS (SELECT 1 FROM agent_sessions s WHERE s.id=t.session_id)`
  on a store-only restore versus a both-files restore.

### [P2] Release notes promise two spellings that do not parse at HEAD
- Claim: an operator answering Work parked at a breakpoint by the notes gets a
  clap error mid-cutover.
- Evidence: `release/unreleased/single-writer-runs.md:4-5` "Work parked at a
  breakpoint carries over and answers with `lf task reply` as before";
  `release/unreleased/flow-cli-cutover.md:22` lists `lf work reply` among
  "hidden spellings". `lf/mod.rs:2099-2100`: `#[command(skip)] Reply(CheckpointAnswerArgs)`
  ("`lf run` naming a stop, built after parsing"); the only `"reply"` string in
  `mod.rs` is the test at `:3195` asserting it is *not* a root subcommand; no
  `alias` names it. OLD already lacked it (answers went through
  `RunCommand::Answer`, OLD `mod.rs:2342`). `lf work run` does still parse
  (`TaskCommand::Run`, `:2130`).
- What does hold: parked stops are answered with `lf run <WORK|RUN> --decision … --generation …`
  (`mod.rs:1742-1790`); legacy Flow spellings stay readable
  (`graph/mod.rs:1046` `interactive`, `:1086` `STOP_KEYWORDS = ["checkpoint","breakpoint"]`).
- Status: VERIFIED-BY-READING (parser); not executed.
- Smallest check: `lf task reply --help` and `lf work reply --help` on the HEAD
  binary — expect "unrecognized subcommand".

### [P2] First server start overwrites the stored public Machine name from `~/.lf/config.yaml`; the "audited import" does not exist
- Claim: on a Machine whose public name lives only in SQLite, the first HEAD
  server boot sets `machines.public_name` to NULL before the operator re-declares it.
- Evidence: `service.rs:375-378` calls `store::copy_public_name()` at boot;
  `store/mod.rs:803-814` reads `machine.public` from `~/.lf/config.yaml` and
  calls `set_local_public_name(name)`; `sqlite/durable.rs:61-64`
  `UPDATE machines SET public_name=?1 WHERE is_local=1 AND public_name IS NOT ?1`
  with `name = None` when the key is absent. `copy_public_name` does not exist
  in OLD. `release/unreleased/cli-v2.md:87-91` admits it ("set it again … after
  upgrading"). The laptop's `~/.lf/config.yaml` contains no line matching
  `public` (count only; contents not read). No code implements C.1.2's
  "audited import (idempotent source manifest, per-key conflict report)":
  grep for `audited|conflict report|source manifest|import_config` in
  `rust/loopflow-execution/src/config` and `lf/commands/config*` is empty.
- Status: VERIFIED-BY-READING for the overwrite. Unknown whether either live
  store has a non-NULL `public_name` (stores not opened, by rule) and what
  peers do with a name that disappears.
- Smallest check: on each rehearsal copy,
  `SELECT id, public_name FROM machines WHERE is_local=1;` before first boot;
  if non-NULL, add `machine.public` to that Machine's `~/.lf/config.yaml`
  *before* cutover.

### [P3] The plan names things the code does not have; the reference docs under-report shims
- `connector_outbox` (C.1.2) is not a table: it appears only as a *target* in
  `docs/dev/schema-inventory.md:28-32`. Outstanding sends live in
  `task_creation_intents`, `task_changes`, `project_changes`,
  `task_state_deliveries`, `task_comment_deliveries`; anti-joins must use those.
- C.3.1 lists `waves.rs` for deletion; `lf/commands/waves.rs` is 4205 lines and
  live (`bin/lf.rs:914-1107` routes `lf work show`/detail/pane through it).
- C.3.2 "clean baseline schema": none exists; fresh installs still replay all
  165 migrations and `build.rs` derives `canonical_schema.json` from that chain
  (`migration_runner.rs:1449-1452`). Upgrade-proof tests survived the sweep
  (`migration_runner.rs` 9364 → 9378 lines; only the Dashboard JSON validation
  was removed).
- `docs/dev/reference.md:181-185` lists one active shim
  (`retired-app-replacement`). Unlisted and unmarked at HEAD:
  `LEGACY_FLOW_DIRECTORY` (`graph/mod.rs:432-433`, "Step 6 (LOO-1279) removes
  this together with the legacy YAML spellings"), the legacy YAML spellings,
  `carry_reader_floor` (Task f5981e), `alias = "task"` / `--wave` / `settings`.
  `check_architecture.py` passes because it verifies listed markers exist, not
  that unlisted compatibility code is absent. `reference-cutover.md` is a
  three-line pointer to Linear.
- `query_plans.rs:44-88` runs against one baked `sqlite_stat1` harvest ("a
  Machine with 17,536 …"), not the statistics of both migrated stores as C.1.2
  asks.
- Status: VERIFIED-BY-READING.

## Verified sound

- **A downgrade install is refused.** `migration_runner.rs:1342-1359`
  `pending_install_migrations`: "store has applied migrations unknown to this
  build (…). Candidate knows through …"; `install.rs:349-378` maps it to
  `Compatibility::Incompatible` → `Verdict::Reject`, "promotion refused; every
  target is unchanged" (`:2981-2986`). Same code in OLD. Pinned by the
  `pending_install_migrations`/`decide` tests in `install.rs`.
- **A newer binary never runs on an older store.** `sqlite.rs:357-372`
  `validate_shared_read_only` refuses when `pending_shared_migration` is `Some`;
  only `open_for_promotion` advances (`opening.rs:40-47`,
  `store/mod.rs:361-370`). Tests: `opening_frontier_tests.rs`.
- **The backup is consistent and atomic with the migration.**
  `backup_before_migration` runs inside `BEGIN EXCLUSIVE`
  (`migration_runner.rs:339-353, 369-400`), `copy.rs:14-31` pins a read
  snapshot then clones db and WAL, publish is rename + directory fsync
  (`:590-605`). Tests: `backup_snapshot_and_migration_share_one_exclusive_transaction`
  (`:8232`), `release_migration_publishes_a_complete_previous_generation_backup`
  (`:8157`), `copy.rs::snapshot_keeps_rows_committed_only_to_the_wal`.
- **Migration is all-or-nothing and self-checking.** One transaction applies
  SQL, then `validate_foreign_keys`, `validate_quick_check`,
  `validate_persisted_json`, schema equality (`:346-352`, `:822-823`); a second
  open is a no-op (`apply_sqlite_with_backup` `:514-515`).
- **Half-migrated Machines cannot exchange protocol data, and say why.**
  New server ← old client: `service.rs:796` "Server speaks protocol revisions
  35–35; the client speaks 26–26; update the client". Old server ← new client
  (OLD `service.rs:781`): "Server speaks protocol revisions 26–26; the client
  speaks 35–35; update the selected installation", with `"update":"server"`.
  New client side: `machine/client.rs:100-106` "Loopflow server speaks protocol
  revisions {min}–{rev}; this build speaks 35–35; update the selected
  installation". Hub sync greets with the same `hello` (`service.rs:3713`,
  `peers.rs:262`), so no plan page crosses. Tests: `service.rs` hello tests
  near `:4324-4391`.
- **The delete sweep removed nothing this upgrade needs.** The 7 pending
  migrations are plain SQL with no converter or observer hook
  (`convert_released_data` keys on `CREATE TABLE planning_peer_changes`,
  `migration_preflight` on `settings_authority` / `canonical_structured_ids` /
  `durable_input_spine` — all long applied; both functions remain,
  `:828`, `:889`).
- **`.lf/graphs` vs `.lf/flows` resolves identically in both builds.**
  `flow_directory` (`graph/mod.rs:436-444`) is the same in OLD (`:404-416`):
  `.lf/graphs` wins while it exists. `loopflow` already has only `.lf/flows`;
  `manabot` has both, so both builds read `.lf/graphs` there and ignore
  `.lf/flows` until the move. One Machine moving first cannot split
  definitions; a stale `.lf/flows` makes `git mv` fail, as
  `flow-cli-cutover.md` says.
- **Gate scripts run clean at HEAD** (read-only invocations):
  `check_migrations.py` → "no unmerged migration"; `check_repo_rules.py` →
  passed; `check_architecture.py` (without `--behavioral`) → "Zero unexplained
  owners, mirrors, shims, or stale vocabulary". `due_removals.py`: nothing is
  past due today (earliest 2026-12-18; LOO-1279 members 2027-01-13).

## Gaps

- I did not open the live stores or touch mini-heart, so every statement about
  live *data* (public name set, parked breakpoints, active `pr_landings`,
  unsent tracker edits) is unverified; the checks above name the queries.
- Not traced: what drives `pr_landings` merges and rental reconciliation at
  boot; whether `LF_INSTALL_CLI_ONLY` suppresses server start; the SSH route
  (`lf --machine`) when the two ends differ — it execs the remote `lf` with the
  local build's argument spellings, bypassing the protocol handshake.
- Not established: whether an old terminal holder's `lf session serve` child is
  always a recorded Process (it decides whether the clone survives settlement).
- mini-heart's platform path (launchd app registration vs detached) was read
  for macOS only; Linux `linux.rs` not read.
- `check_architecture.py --behavioral` and `query_plans` tests need cargo and
  were not run. Deferred to CI.
- Side effect to disclose: `uv run` created `.venv/` in this checkout
  (git-ignored). Nothing else was written besides this note.

## Open questions

1. Is procedural exclusion (stop by PID, verify with `lf monitor ps`) accepted
   for this cutover, or should a gating release go out first?
2. Should `lf install` keep the pre-migration clone until an explicit
   "cutover verified" step, and snapshot `history.db` with it?
3. Is the first-boot public-name overwrite intended for Machines that never
   declared `machine.public` in the file?
