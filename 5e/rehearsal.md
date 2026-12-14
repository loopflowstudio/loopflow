# Step 5E rehearsal log (pass 1)

Private working directory: `~/.cache/loopflow-5e-rehearsal` (mode 700, outside Git). `pristine/{laptop,mini}` hold the snapshots; `w1` migrated copies; `w2` old-binary probe; `w3/fresh` a fresh HEAD store; `scripts/` the helpers; `out/` raw command output (contains real Work data — never copy into reports). Delete the whole directory after sign-off.

## How it was run

- **Snapshots** — SQLite online-backup API from a `mode=ro` connection (`scripts/snap.py`), the same API `copy::snapshot` falls back to. Laptop: `loopflow.db` 1.02 GB, `history.db` 259 MB. mini-heart: 96 MB and 15 MB, taken on mini-heart into a 0700 temp dir, copied over the tailnet, temp dir removed. Live stores were opened read-only; nothing on either Machine was upgraded or stopped. Not quiesced: the snapshots are transaction-consistent per file, but `loopflow.db` and `history.db` of one Machine were taken ~1 s apart and the two Machines ~10 s apart.
- **Jail** — every `lf` run used `scripts/run.sh`: `sandbox-exec` profile denying all IP networking and all writes under `/Users/jack` except the rehearsal dir, `env -i`, `HOME`/`LF_HOME` inside the copy (`LF_HOME` ≠ `$HOME/.lf`, so the store is "private" and self-migrates), `PATH=/usr/bin:/bin`. Verified the jail blocks `curl` and `ssh mini-heart`. Socket directories derive from `sha256(LF_HOME)` (`transport.rs:360`), so no jailed CLI could reach the live server.
- **Binaries** — HEAD `4b3d2384a` debug build (`scripts/lf-head`); installed release `0.16.1+a9c2ac935` (`scripts/lf-old`).
- Only CLI opens were exercised. **No `lf server` was started on a copy** (see Gaps).

## Verified

| Check | Laptop | mini-heart |
|---|---|---|
| Ledger before → after | 158 → 165 | 158 → 165 |
| Pending set | `idle_stopped_at`, `machine_session_candidates`, `creation_dispatches`, `work_attend_receipts`, `retire_step6_remnants`, `work_create_receipt_kind`, `workspace_shell_ownership` (same on both) | same |
| Migration wall time (debug build, incl. backup clone) | 8.8 s | 0.45 s |
| `PRAGMA integrity_check` (both DBs) | ok | ok |
| `PRAGMA foreign_key_check` (both DBs) | 0 rows | 0 rows |
| Tables whose content changed (per-table SHA-256 of every row, 133 tables) | `agent_sessions` (+`idle_stopped_at`, all NULL), `creation_receipts` (kind only), `schema_migrations`; +2 empty new tables | same |
| `creation_receipts` anti-join ignoring `kind` | 0 differing of 1,801; 1,558 `task.create` → `work.create` | 0 of 81 |
| `desktop_shells` rebuild | row hash identical | identical |
| Every other table | byte-identical rows | byte-identical |
| `history.db` | untouched by migration | untouched |
| Reopen twice (`lf work ls --json`) | zero row/schema change; output byte-identical | same |
| Schema vs fresh HEAD store (871 objects, normalized SQL text, columns, FKs) | identical | identical |
| Schema laptop vs mini (`loopflow.db`) | identical | — |
| Parent orphans / successor orphans / cycles / self-links | 0 / 0 / 0 / 0 (2,813 Work, 1 root, max depth 5) | 0 / 0 / 0 / 0 (2,405 Work, 1 root) |
| Work with >1 standing primary Run | 0 (1,043 standing) | 0 (64 standing) |
| Pre-migration backup | `loopflow.db.backup-pre_5c_run_session_history_hygiene-<hash>` beside the store | same |

Hot reads on the migrated laptop copy (debug build, cold process each): `work ls --json` 0.32 s, `machine state --json` 0.14 s, `work show` 0.07 s, `session ls --json` 0.14 s, `ready --json` 0.13 s, `config --json` 0.16 s. **`usage --json` 10.5 s and 64 MB of output** (a 40,238-element array).

State a live cutover would have to quiesce (snapshot time, 2026-12-14 11:40): laptop 33 live primary Runs, 4 waiting stops, 70 Runs naming a carrier process; mini-heart 6 live primary Runs, 4 waiting stops.

## Findings from the rehearsal

1. **[P1] The installed binary is not excluded from a migrated store.** `lf 0.16.1+a9c2ac935 machine doctor --json` on the migrated mini copy reports `store: ok — selected database is compatible with this build` (known `pre_5c_run_session_history_hygiene`, applied `workspace_shell_ownership`). `lf work create` with that binary then succeeded and wrote `tasks` (+2), `plan_changes`, `repository_plans`, `task_creation_intents`, and a `creation_receipts` row with kind `task.create` — the kind `work_create_receipt_kind.sql` rewrites once and HEAD no longer writes (`sqlite/creation.rs:9`). HEAD reopened that store without complaint. Cause: an ordinary open accepts any ledger that *extends* the build's catalog — `pending_migrations` returns `Ok(&[])` on `applied.starts_with(&known)` before it looks at unknown names (`migration_runner.rs:1316`), and `validate_applied_schema` skips schema validation entirely when the store is ahead (`:1432`, `None => Ok(())`). The same code is in `a9c2ac935`. `reader_floor` is not a lever: clearing it on the newest row of the copy changed nothing — the old binary still reported `compatible` and still created Work (`carry_reader_floor`'s comment says this build "reads it for nothing"). So no migration HEAD could add would make the released binary refuse the store. Cutover plan C.2.1 requires "old binaries cannot reopen/write after cutover (protocol/schema gate fails closed)"; for the store that is false and cannot be made true retroactively. Exclusion rests on process inventory and binary replacement alone, and the same hole waits for the first contract drop (LOO-1279's `dashboards`, `task_orders`, …): an old build will open the store and fail statement by statement instead of at the gate.
2. **[P2] `history.db` sits outside both the ledger and the backup.** It upgrades lazily on the first writer open (`history.rs:521`), no backup is taken, and the Machines already differ: laptop `user_version` 7 with `turns_usage`, mini-heart 6 without it. The laptop's live file is at 7 although its installed binary (`a9c2ac935`) knows 6 — version 7 arrived with #2152, so a newer build has already written the live laptop history. A rollback that restores only the `loopflow.db` backup leaves `history.db` ahead of it.
3. **[P2] `query_plans.rs` does not see most of what grows.** Its statistics are a hardcoded `MEASURED` block from November–December stores (17.5 k Sessions; the laptop now has 42.8 k) and its `GROWING` list has 25 tables. On the laptop these are larger than most listed tables and are not in it: `planning_peer_changes` / `git_tracker_changes` (46.7 k each), `steer_adapters` (45.6 k), `session_steers` (43.6 k), `steer_deliveries` (42.9 k), `graph_process_steps` (35.8 k), `planning_peer_observed` / `git_tracker_seen` (34.6 k), `plan_changes` (32.4 k; 31.5 k and the largest table on mini-heart), `provider_session_accounts` (24.3 k), `session_export_changes`, `plan_stamps`, `steer_batches`, plus `history.session_history` (138.7 k) and `history.turns` (67.0 k). A full scan of any of them passes the test. "Zero growing scans under harvested `sqlite_stat1`" is therefore unproved, not refuted.
4. **[P2] `lf usage --json` returns 64 MB in 10.5 s** on the laptop copy.
5. **[P3] `machine doctor` calls a store seven migrations behind "compatible"** with no mention of pending migrations (private-store case; shared-store wording not exercised).
6. **[P3] Store files are created 0644** in a 0755 home (`loopflow.db`, `history.db`, WAL); the live `~/.lf` is the same.
7. **Plan vocabulary drift:** `connector_outbox` (subplan-cutover C.1.2) is not a table at HEAD. The anti-join list in the plan needs restating in current table names before Step 6 uses it as a checklist.

## Gaps (not rehearsed)

- **Server start on a migrated copy** — startup maintenance, recovery, tracker/Hub/PR effects on first start, and "second open adds zero effects" through the server path. Needs a tighter jail first (deny signals to non-children and unix sockets under the real `~/.lf`), because the laptop copy records PIDs and holder sockets of Sessions live on this Machine.
- **Two-node Hub convergence** (C.1.3) and the third-exchange-idle check — needs a private hub endpoint; none identified yet.
- **Half-migrated peer** (C.1.4) — HEAD server vs old client error text, observed rather than read.
- **Restore rehearsal** — restoring `loopflow.db` + `history.db` together and reopening with the old binary.
- **`~/.lf/config.yaml` audited import** — not run; the copies had an empty `HOME`.
- **`query_plans` under harvested statistics** and the 22 exit-bar scenarios — not run (cargo left idle while five read-only audits used the checkout).
- **Quiesced, simultaneous snapshots** — these were online snapshots of running Machines.

## Added after the first write-up

- **Restore mechanics (mini-heart copy).** The automatic backup `loopflow.db.backup-pre_5c_run_session_history_hygiene-<hash>` is a single file in `DELETE` journal mode, passes `integrity_check`, and hashes row-for-row equal to the pristine pre-migration snapshot (133 tables). Copied into a fresh home with the unchanged `history.db`, the installed `a9c2ac935` binary reports ledger 158/158 `ok` and reads it. Not covered: a restore over a home that still has `-wal`/`-shm` sidecars from the migrated store, a restore after post-cutover writes to `history.db`, and the laptop copy.
