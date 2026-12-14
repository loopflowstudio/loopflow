# Cutover verification

Verify a migrated Loopflow store on a **held** Machine before recovery,
retention, tracker sends, Hub exchange, `history.db` upgrades, or peer SSH
start.

## Example: hold, verify, and resume

```bash
# 1. Quit Loopflow Desktop on macOS, then install under a hold.
#    (From 0.16.1+a9c2ac935, pass LF_INSTALL_HOLD=1; newer builds also accept --hold.)
LF_INSTALL_HOLD=1 lf install

# 2. Confirm the Machine is held and the local held server speaks protocol 35.
lf machine doctor
#   store              ok    selected database is compatible with this build
#   verification-hold  warn  Machine is held for store verification since 2026-12-14T20:00:00Z; run `lf server resume` to start effects

lf server status
#   {"ready":true,"protocol":35,"instance":"a1b2…", ...}

# 3. Run read-only store checks and protocol-35 reads (full checklist below).
lf machine state --json
#   Local Machine listed; registered remote peers report:
#   "unreachable" ("held for store verification") with zero SSH dials.

# 4. Writes and peer dials are refused until resume.
lf work create "smoke"
#   Error: This Machine is held for store verification. Run `lf server resume` to start it.

# 5. Once both Machines pass verification, end the hold and start normal service.
lf server resume
lf server status
#   {"ready":true,"protocol":35,"instance":"c3d4…", ...}
```

## Scope and sibling Tasks

This runbook covers holding a Machine across store migration, verifying the
migrated store with zero external or recovery effects (C.2.2), and knowing what
the first normal boot will change after `lf server resume`.

Two adjacent cutover guarantees live in sibling Tasks and must be completed
before running the install step below:

- **Old-writer exclusion and compatibility gate (Task `ed2bc9`):** the released
  `0.16.1+a9c2ac935` binary admits a store whose migration ledger extends its
  own catalog. Stop every superseded `lf` process before migrating and verify
  zero superseded binaries remain (`lf monitor ps`).
- **Durable paired rollback snapshot and restore (Task `7dddca`):** take a
  timestamped snapshot of both `~/.lf/loopflow.db` and `~/.lf/history.db`
  together (outside `~/.lf` automatic backup naming, which `lf install` prunes
  at settlement when no older build is recorded running). Restoring must
  replace both `.db` files and delete both `-wal` and `-shm` sidecars while all
  writers are stopped.

## How a verification hold works

A Machine home is held whenever `<LF_HOME>/verification-hold` exists beside
`loopflow.db`. Because the file lives inside `<LF_HOME>` rather than `/tmp`, it
survives a reboot.

While the hold file exists, every server starter — `launchd`/`systemd`,
`lf install server`, Loopflow Desktop, an agent launch, `lf ready --subscribe`,
or a peer's `lf server connect` — brings up a **held** server:

- **Enabled:** local Unix socket (`0o600`), protocol-35 `Status`/`Hello`, and
  read-only store queries (`open_read_only_validated`, `history.db` attached
  `mode=ro`).
- **Disabled:** recovery (`reap_agent_processes`, `restart_runs`,
  `restart_waiting_runs`, `recover_conversations`, rental recovery, wakes, idle
  shutdown), store/file retention and `PRAGMA optimize`, `machines.public_name`
  overwrite, Linear/Asana tracker polling and `tracker_actions` drain, Hub SSH
  sync and `usage_daily_rollups` / `history.db` 6→7 upgrade, held-terminal
  registry and `held.sock`, loopback browser pages, Tailscale remote listener,
  transcript watcher, login-shell environment snapshot, and peer SSH dialing.
- **Refused (`Unavailable`):** every write, `Subscribe`/`PeerSubscribe`,
  `PeerRead`, `PlanSync`, and reads that spawn external tools such as
  `Read::HarnessCatalog`. Every refusal names `lf server resume`.

`lf install --hold` (and `LF_INSTALL_HOLD=1`) writes the hold file before the
store advances, so a promotion that fails midway still leaves the Machine held.
`lf server hold` places the hold directly (replacing any running normal server
with a held one); `lf server resume` removes the hold file and brings up a
normal server.

## 1. Pre-cutover checks and day-of counts

Run these read-only checks on each Machine **before** installing.

### Preserve `machines.public_name`

The first normal boot of the new build copies `machine.public` from
`~/.lf/config.yaml` into `machines.public_name` — overwriting an existing SQLite
value with `NULL` if `machine.public` is absent from config. Check both before
cutover:

```bash
sqlite3 -readonly "file:$HOME/.lf/loopflow.db?mode=ro" \
  "SELECT id, public_name FROM machines WHERE is_local = 1;"
grep -n 'public' "$HOME/.lf/config.yaml" || echo "not set in config.yaml"
```

If SQLite has a non-NULL `public_name` that is missing from `~/.lf/config.yaml`,
add it under `machine:` (or run `lf config set machine.public <name> --global`)
before `lf server resume`.

### Read day-of counts

Record these counts on each Machine right after quiescing and before installing,
so you know what the first normal boot will settle:

```bash
sqlite3 -readonly "file:$HOME/.lf/loopflow.db?mode=ro" <<'SQL'
.headers on
.mode column
SELECT 'live_primary_runs' AS metric, count(*) AS n
  FROM runs WHERE is_primary = 1 AND replaced_at IS NULL AND ended_at IS NULL
UNION ALL
SELECT 'primary_runs_with_carrier_pid', count(*)
  FROM primary_runs WHERE lf_process_id IS NOT NULL AND run_pid IS NOT NULL
UNION ALL
SELECT 'waiting_checkpoints', count(*)
  FROM run_steps s JOIN runs r USING (run_id)
  WHERE s.stop_kind = 'checkpoint' AND s.ended_at IS NULL
    AND r.is_primary = 1 AND r.replaced_at IS NULL
UNION ALL
SELECT 'open_sessions', count(*)
  FROM agent_sessions WHERE completed_at IS NULL
UNION ALL
SELECT 'open_session_agents', count(*)
  FROM agent_sessions
  WHERE agent_process_id IS NOT NULL AND agent_pid IS NOT NULL AND agent_ended_at IS NULL
UNION ALL
SELECT 'open_held_terminals', count(*)
  FROM held_terminals WHERE ended_at IS NULL
UNION ALL
SELECT 'pending_tracker_actions', count(*)
  FROM tracker_actions WHERE phase IN ('queued', 'sent')
UNION ALL
SELECT 'plan_unsent', count(*)
  FROM plan_unsent;
SQL

sqlite3 -readonly "file:$HOME/.lf/history.db?mode=ro" "PRAGMA user_version;"
```

### Reference counts from the 2026-12-14 Step 5E rehearsal

Online snapshots of the unquiesced Machines taken at 2026-12-14 11:40 (before
quiescing) and replayed in a network- and signal-jailed server start observed:

| Metric | Laptop (rehearsal) | `mini-heart` (rehearsal) |
|---|---:|---:|
| Ledger before → after | 158 → 165 | 158 → 165 |
| Migration wall time (debug build, incl. backup clone) | 8.8 s | 0.45 s |
| `history.db` `PRAGMA user_version` before boot | 7 | 6 (upgraded to 7 on first normal boot) |
| Live primary Runs (snapshot) | 33 | 6 |
| Runs naming a carrier PID (snapshot) | 70 | — |
| Waiting checkpoints (snapshot) | 4 | 4 |
| Sessions ended in first 95 s of normal boot | 9 (8 completed) | 8 (2 completed) |
| Held terminals ended in first 95 s of normal boot | 49 | 6 |
| Runs marked died in first 95 s of normal boot | 2 (restart attempts fired) | 2 |
| Pending `tracker_actions` attempted in first 95 s | — | 722 |
| `usage_daily_rollups` / `plan_changes` added | +1,943 / +1,943 | +100 / +100 |
| `plan_unsent` before → after first 95 s | 1,687 → 4,148 | — |

Expect lower live Run, Session, and held-terminal counts on a properly quiesced
Machine on cutover day.

## 2. Install under a hold

Perform this sequence on **both Machines** so both are held before either is
resumed.

1. **Quit Loopflow Desktop** on macOS and keep it quit until step 5. (If Desktop
   is running during promotion, `resume_switch_app` reopens it after the switch
   against the held server.)
2. **Complete old-writer exclusion (`ed2bc9`) and paired backup (`7dddca`).**
3. **Install with a hold:**
   - Upgrading from the released `0.16.1+a9c2ac935` CLI (its `lf install` does
     not recognize `--hold`, but its `run_release_installer` passes
     `LF_INSTALL_HOLD=1` through to the new `install.sh`):
     ```bash
     LF_INSTALL_HOLD=1 lf install
     ```
   - Or invoke the release script directly:
     ```bash
     curl -fsSL https://loopflow.studio/install.sh | sh -s -- --version <tag> --hold
     ```
   - Or promote a staged candidate binary directly:
     ```bash
     <candidate-lf> install promote --hold --cli-target "$HOME/.local/bin/lf"
     ```
   - On a Machine that is already on the new binary and only needs a hold:
     ```bash
     lf server hold
     ```
4. **Confirm the hold is active:**
   ```bash
   ls -la "$HOME/.lf/verification-hold"
   lf machine doctor
   ```
   `lf machine doctor` must report `store: ok` and a `verification-hold` row
   showing when the hold started.

## 3. Held verification pass (C.2.2)

Keep the held server running throughout this pass. Do **not** run
`lf machine state` while the server is stopped: the no-server offline CLI path
can still dial peers over SSH, whereas the held server never dials peers.

### Confirm the held server is listening

```bash
lf server status
```

If `ready` is `false` because no server was running prior to the install, start
it the normal way:

```bash
lf install server
lf server status
```

It starts in held mode automatically because `<LF_HOME>/verification-hold` is
present.

### Store integrity, ledger frontier, and current-table checks

Run read-only SQLite checks against `loopflow.db` and `history.db`:

```bash
sqlite3 -readonly "file:$HOME/.lf/loopflow.db?mode=ro" <<'SQL'
PRAGMA integrity_check;
PRAGMA foreign_key_check;

-- Ledger frontier (expect 165 / workspace_shell_ownership for this cutover).
SELECT count(*) AS applied_count,
       (SELECT version FROM schema_migrations ORDER BY rowid DESC LIMIT 1) AS frontier
  FROM schema_migrations;

-- Work tree invariants: expect 0 orphans, 0 self-links, 0 Work with >1 standing primary Run.
SELECT 'parent_orphans' AS check_name, count(*) AS bad
  FROM tasks t WHERE t.parent_task_id IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM tasks p WHERE p.id = t.parent_task_id)
UNION ALL
SELECT 'self_parent', count(*)
  FROM tasks WHERE parent_task_id = id
UNION ALL
SELECT 'duplicate_standing_primary_runs', count(*)
  FROM (SELECT task_id FROM runs WHERE is_primary = 1 AND replaced_at IS NULL
        GROUP BY task_id HAVING count(*) > 1)
UNION ALL
-- work_create_receipt_kind migration rewrote task.create -> work.create (expect 0).
SELECT 'unmigrated_task_create_receipts', count(*)
  FROM creation_receipts WHERE kind = 'task.create';
SQL

sqlite3 -readonly "file:$HOME/.lf/history.db?mode=ro" <<'SQL'
PRAGMA integrity_check;
PRAGMA foreign_key_check;
PRAGMA user_version;
SQL
```

Inspect pending outbound tracker/delivery rows across HEAD's five current
tables (replacing the earlier draft name `connector_outbox`, which does not
exist in the schema):

```bash
sqlite3 -readonly "file:$HOME/.lf/loopflow.db?mode=ro" <<'SQL'
.headers on
.mode column
SELECT 'task_creation_intents' AS table_name, count(*) AS pending
  FROM task_creation_intents
  WHERE export_json IS NOT NULL AND export_observed_at IS NOT 9007199254740991
UNION ALL
SELECT 'task_changes', count(*)
  FROM task_changes WHERE acknowledged = 0 AND conflict_json IS NULL
UNION ALL
SELECT 'project_changes', count(*)
  FROM project_changes WHERE acknowledged = 0 AND conflict_json IS NULL
UNION ALL
SELECT 'task_state_deliveries', count(*)
  FROM task_state_deliveries WHERE settled = 0
UNION ALL
SELECT 'task_comment_deliveries', count(*)
  FROM task_comment_deliveries WHERE acknowledged = 0;
SQL
```

Compare these counts (and any anti-join against your pre-migration snapshot)
to verify no pending delivery rows were dropped or corrupted by the migration.

### Protocol-35 read checks

Run every read surface against the held server:

```bash
lf server status
lf machine doctor --json
lf work ls --json > /dev/null
lf machine state --json
lf ready --json > /dev/null
lf session ls --json > /dev/null
lf worktree ls --json > /dev/null
lf config show --json > /dev/null
```

Check `lf machine state --json`: every registered remote peer must be reported
unreachable with reason `"held for store verification"` and zero SSH processes
spawned.

### Confirm writes are refused and held restarts mutate nothing

Record checksums (or SQLite `PRAGMA data_version` / table row counts) before
and after stopping and starting the held server:

```bash
shasum -a 256 "$HOME/.lf/loopflow.db" "$HOME/.lf/history.db"
```

1. Attempt one write (for example, `lf work create "should-fail"`): expect an
   `Unavailable` error naming `lf server resume`.
2. Stop the held server by its PID (`SIGTERM`, never `pkill`), wait for it to
   exit, start it again with `lf install server`, repeat the read commands, and
   stop it once more.
3. Re-check `shasum -a 256 "$HOME/.lf/loopflow.db" "$HOME/.lf/history.db"` and
   `PRAGMA user_version` on `history.db`: both files and every table must be
   unchanged (if WAL files exist, confirm zero new WAL frames and unchanged
   table contents).

## 4. What the first normal boot does after `lf server resume`

> [!WARNING]
> **Rollback boundary:** DB-file rollback (restoring the paired pre-migration
> `loopflow.db` + `history.db` snapshot) is clean while the Machine stays held.
> Once `lf server resume` removes `<LF_HOME>/verification-hold` and starts a
> normal server, boot subsystems run immediately — before `Loopflow server ready`
> is logged — mutating both databases and sending outbound tracker/Hub requests
> that a local file restore cannot undo.

On the first normal boot (`server/service.rs`), the server runs these
subsystems in order:

1. **Maintenance & retention (`maintenance::start` → `retention::prune`, `file_retention::prune`, `PRAGMA optimize`):**
   - Runs immediately at boot (then hourly for retention, daily for statistics).
   - Ends every `run_attempts`, `run_steps`, `primary_runs` carrier (`run_pid = NULL`,
     `run_died_at = now`), and `agent_sessions` agent whose recorded OS process
     is gone.
   - Moves remaining legacy observations from `loopflow.db` to `history.db`,
     prunes unread history older than 90 days, and runs bounded `PRAGMA optimize`.
2. **Public Machine name (`store::copy_public_name`):**
   - Copies `machine.public` from `~/.lf/config.yaml` into `machines.public_name`
     for the local Machine. If `machine.public` is unset in config, this writes
     `NULL`.
3. **Tracker watcher (`ops::tracker_events::watch_owned_work(None)`):**
   - Starts with no initial delay. Polls Linear/Asana for locally owned Work,
     drains pending `tracker_actions`, and stamps
     `planning_scope_checks.attempted_at`.
4. **Held-terminal registry (`Registry::open`):**
   - Binds `held.sock`, adopts any live terminal holders, and settles ended or
     missing `held_terminals` rows in `loopflow.db`.
5. **Recovery (`recovery::start` → `ops::recovery::settle`, `recover_conversations`, `rental::recovery::check`):**
   - **Dead agents (`reap_agent_processes`):** settles dead `AgentProcess`
     records and stops orphaned headless providers whose launcher is dead.
   - **Dead Run carriers (`restart_runs`):** restarts every primary Run on this
     Machine whose carrier (`lf work run`) died, regardless of `auto` (passes
     checkpoints when `auto` is on, parks at the next checkpoint otherwise;
     first restart is immediate, subsequent restarts back off 1m → 30m).
   - **Usage-limit waits (`restart_waiting_runs`):** restarts Runs whose
     `agent_limit_recoveries.retry_at` has passed and that are claimed here.
   - **Waiting checkpoints (`run_steps` with `stop_kind='checkpoint' AND ended_at IS NULL`):**
     stay parked. Recovery does **not** answer them automatically. Answer parked
     stops with `lf run <WORK|RUN> --decision … --generation …` (not `lf task reply`).
   - **Task conversations (`recover_conversations`):** restarts down interactive
     Task conversations claimed by this Machine unless idle-stopped, quit by a
     person, or out of starts.
6. **Hub sync & usage rollups (`plan_sync::start`):**
   - Refreshes `usage_daily_rollups`, which opens `history.db` read-write and
     upgrades `history.db` from `user_version` 6 → 7 in place (adding the
     `turns_usage` index), writing new `usage_daily_rollups`, `plan_changes`,
     and `plan_unsent` rows.
   - Connects over SSH to the configured Hub to exchange plan pages (every 15 s)
     and starts `watch_trackers` for hub-bound repositories.
7. **Loopback & Tailscale remote (`Loopback::bind`, `remote::manage`):**
   - Binds the loopback TCP port for browser review pages and, if mobile is
     configured, starts the Tailscale HTTPS listener.

## 5. Go-live

Resume only after **both** Machines have passed step 3 while held.

1. **Resume the Hub Machine first:**
   ```bash
   lf server resume
   lf server status
   lf machine doctor
   ```
   Confirm `verification-hold` is gone, `instance` changed in `lf server status`,
   and `lf machine doctor` exits 0. While the spoke Machine is still held, the
   Hub's dials to it receive `Unavailable` ("held for store verification").
2. **Resume the spoke Machine:**
   ```bash
   lf server resume
   lf server status
   lf machine doctor
   ```
3. **Verify convergence between Machines:**
   ```bash
   lf machine state --json
   lf ready
   ```
   Confirm both Machines report reachable and Hub sync completes without
   protocol errors.
4. **Launch Loopflow Desktop** and verify the Work list, a live Session, and
   `lf server status --diagnostics --json`.
