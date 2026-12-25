# Cutover verification

Use this procedure for C.2.2 on **both Machines**. Keep them held until
both pass. `lf server resume` starts recovery and external work immediately.

## Before switching either Machine

Use the reviewed checkout for [Step 6](reference-cutover.md) on each
Machine. Stop on a failed check, an unexpected writer or missing evidence,
including either checklist or the rollback tool. Work in an independent
Bash shell with the default account home, `sqlite3`, `jq`, `shasum` and
Python 3. Keep output private.

1. Record the original installation, server digest, socket, loaded jobs
   and schedule settings **before** stopping anything. Use the
   [pre-cutover checklist](cutover-rollback.md#pre-cutover-checklist)
   and the [writer checklist](cutover-writers.md) (C.2.1).
2. Pause edits and [finish pending uploads](../work.md#before-upgrading-a-shared-plan)
   on the original builds before stopping either Machine. Verify every
   spoke and rental. The Hub cannot tell which senders missed a reply.
   If you cannot confirm the pairing or finish syncing, stop and preserve
   both stores. Never clear the queue or switch Hubs to pass the check.
3. Freeze launches, drain both Machines and complete the pre-switch writer
   checks. The released `0.16.1+a9c2ac935` can write a store ahead of its
   catalog and ignores the hold. Keep old writers, Loopflow Desktop,
   scheduled updates and cleanup stopped throughout verification.
4. With both Machines stopped, follow the rollback checklist to snapshot
   and verify both bundles using `scripts/cutover_rollback.py`. Save both
   paths. The automatic migration clone omits `history.db` and can disappear
   at settlement. On failure, keep both Machines stopped or held and use
   the [paired restore procedure](cutover-rollback.md#rollback-procedure).

## How a verification hold works

A Machine home is held whenever `<LF_HOME>/verification-hold` exists beside
`loopflow.db`. The hold survives a reboot.

Every candidate start honors the hold, including starts by `launchd`,
`systemd`, `lf install server`, Loopflow Desktop or a peer's `lf server connect`.
The server binds only the local Unix socket (mode `0600`). It opens the
store and existing history read-only. If history is absent or empty,
reads use an empty schema in memory. Both rehearsal Machines had history,
so unexpected missing or empty history stops this cutover even if reads pass.
The held server skips the workers in step 4 as well as terminal adoption,
login-shell capture, transcript watching and outbound SSH.

The server admits status, diagnostics and one-shot verification reads.
Writes, subscriptions, peer requests, plan sync and harness discovery
return `Unavailable` and name `lf server resume`. The hold does not block
installers, older binaries or direct SQLite writers.

On a build that supports it, `lf install --hold` places the hold before
advancing the store. A failure after that point leaves it in place.
`lf server hold` can hold an already installed build. It replaces a running
server and leaves a stopped one stopped. `lf server resume` removes the
hold and starts normal service in either case.

## 1. Pre-cutover checks and day-of counts

Run these checks on each stopped Machine before promoting the candidate.

### Preserve `machines.public_name`

The first normal boot copies `machine.public` from `~/.lf/config.yaml` into
`machines.public_name`. A missing key clears the SQLite value. Check both
before cutover. See [Personal settings cutover](cutover-settings.md) for
the other Step 6 checks. Run its `lf config get` and `lf config explain`
checks after resume. During the hold, use `lf config show` to inspect settings.

```bash
sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/loopflow.db" \
  "SELECT id, public_name FROM machines WHERE is_local = 1;"
```

Inspect the `machine.public` key in the file locally. Preserve the intended
name there before resume. A held CLI refuses `lf config set`.

### Read day-of counts

Record these counts on each Machine right after quiescing and before installing,
then repeat on the held store. An unfinished Run, open Session or recorded
PID alone proves neither liveness nor eligibility for restart. Compare with
the process inventory. The populations overlap.

```bash
sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/loopflow.db" <<'SQL'
.headers on
.mode column
SELECT 'unfinished_primary_runs' AS metric, count(*) AS n
  FROM primary_runs WHERE ended_at IS NULL
UNION ALL
SELECT 'runs_with_recorded_pid', count(*) FROM runs WHERE run_pid IS NOT NULL
UNION ALL
SELECT 'primary_runs_with_carrier_pid', count(*)
  FROM primary_runs WHERE lf_process_id IS NOT NULL AND run_pid IS NOT NULL
UNION ALL
SELECT 'open_run_attempts', count(*) FROM run_attempts WHERE ended_at IS NULL
UNION ALL
SELECT 'open_step_processes', count(*) FROM run_steps
  WHERE ended_at IS NULL AND lf_process_id IS NOT NULL
UNION ALL
SELECT 'waiting_checkpoints', count(*)
  FROM run_steps s JOIN primary_runs r USING (run_id)
  WHERE s.stop_kind = 'checkpoint' AND s.ended_at IS NULL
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

sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/history.db" "PRAGMA user_version;"
```

### Reference counts from the 2026-12-14 Step 5E rehearsal

At 11:40 the Machines were still active. These observations came from
copies booted **without a hold**, with network and signals restricted.
A dash means no measurement was recorded.

| Metric | Laptop (rehearsal) | `mini-heart` (rehearsal) |
|---|---:|---:|
| Ledger before → after | 158 → 165 | 158 → 165 |
| Migration wall time (debug build, incl. backup clone) | 8.8 s | 0.45 s |
| `history.db` `PRAGMA user_version` before boot | 7 | 6 (upgraded to 7 on first normal boot) |
| Unfinished primary Runs (snapshot) | 33 | 6 |
| Runs naming a carrier PID (snapshot) | 70 | — |
| Waiting checkpoints (snapshot) | 4 | 4 |
| Session agents ended in first 95 s (Sessions completed) | 9 (8 completed) | 8 (2 completed) |
| Held terminals ended in first 95 s of normal boot | 49 | 6 |
| Runs marked died in first 95 s of normal boot | 2 (restart attempts fired) | 2 |
| Pending `tracker_actions` attempted in first 95 s | — | 722 |
| `usage_daily_rollups` / `plan_changes` added | +1,943 / +1,943 | +100 / +100 |
| `plan_unsent` before → after first 95 s | 1,687 → 4,148 | — |

## 2. Install under a hold

Start from a settled installation. A held promotion refuses an unfinished
switch because recovery could run a different build. Keep the verified
candidate files available until both Machines pass verification.

**Do not run the old `lf install` for this cutover.** At `a9c2ac935`, stable
and preview choose a stream release and use the script embedded in the old
CLI. Dev selects a main build. Neither pins the reviewed candidate.
`LF_INSTALL_HOLD=1` alone cannot select a build or make an old candidate
honor the hold.

Set `CANDIDATE` to the absolute path of the verified standalone CLI. On macOS
set `CANDIDATE_APP` to the staged Loopflow.app from the same build and
`APP_TARGET` to the existing Loopflow.app destination. Check the staged
files against the approved artifact digests. Read the protocol revision
from the staged CLI and keep this shell open through verification. Use that
revision for both the status check and the subscription probe.

```bash
set -eu
set -o pipefail
: "${CANDIDATE:?}"
CLI_TARGET="$HOME/.local/bin/lf"
test -z "${LF_HOME:-}"
test -z "${LF_BIN:-}"
test "$(command -v lf)" = "$CLI_TARGET"
test -x "$CANDIDATE"
test -x "$CLI_TARGET"
revision=$("$CANDIDATE" server describe --json | jq -er '."x-revision"')
set -- install promote --hold --cli-target "$CLI_TARGET" --sync-skills
expected_server="$CANDIDATE"
if [ "$(uname -s)" = Darwin ]; then
  : "${CANDIDATE_APP:?}" "${APP_TARGET:?}"
  expected_server="$CANDIDATE_APP/Contents/MacOS/lf"
  set -- "$@" --app-source "$CANDIDATE_APP" --app-target "$APP_TARGET"
fi
digest=$(shasum -a 256 "$expected_server" | awk '{print $1}')
test -n "$digest"
"$CANDIDATE" "$@"
test -f "$HOME/.lf/verification-hold"
test "$(command -v lf)" = "$CLI_TARGET"
lf machine doctor
```

Expect `store` to report `ok` and `verification-hold` to report `warn` with
the start time. If promotion fails, keep older binaries stopped and follow
the [paired restore procedure](cutover-rollback.md#rollback-procedure).
Never resume a partially promoted installation.

## 3. Held verification pass (C.2.2)

### Record the baseline and confirm the held server

Immediately after promotion, repeat the writer inventory and confirm
schedules and supervisors are still frozen. Stop on any unexpected launch.
Record the baseline before starting the candidate. Include nonempty WAL files
because a committed change can leave the main file untouched. Shared
memory (`-shm`) is transient.

```bash
store_hashes() {
  for db in "$HOME/.lf/loopflow.db" "$HOME/.lf/history.db"; do
    shasum -a 256 "$db" || return 1
    if [ -s "$db-wal" ]; then
      shasum -a 256 "$db-wal" || return 1
    fi
  done
}
baseline=$(store_hashes)
lf server status
```

If the server is down, run `lf install server` under the hold. A held
server can report `ready`.
Complete the [held writer checks](cutover-writers.md#5-verify-the-promoted-build-under-the-hold)
on **both Machines**. In the writer checklist shell, match the socket,
staged digest and protocol with `candidate_instance`, check the database,
build, ledger and hold with `cutover_doctor held`, and account for every
process and open database handle with `cutover_inventory`. Keep that shell
and its `held_instance` for the restart and resume checks.

### Store integrity, ledger frontier, and current-table checks

Require `ok` from each integrity check, zero foreign key violations and zero
bad rows below. The reviewed candidate has **166 migrations** ending at
`fresh_reopened_checkpoint_generation`. The 165 entries in the rehearsal
table predate the checkpoint fix. Match the last entry to Doctor's known
and applied migrations, including the row ID tie-breaker. History must
retain its day-of version.

```bash
sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/loopflow.db" <<'SQL'
PRAGMA integrity_check;
PRAGMA foreign_key_check;

SELECT count(*) AS applied_count,
       (SELECT version FROM schema_migrations ORDER BY applied_at DESC, rowid DESC LIMIT 1) AS frontier
  FROM schema_migrations;

-- Walk back from each root and final successor. A cycle or missing target
-- leaves Work unreachable, including self-links.
WITH RECURSIVE
  rooted(id) AS (
    SELECT id FROM tasks WHERE parent_task_id IS NULL
    UNION ALL SELECT t.id FROM tasks t JOIN rooted r ON t.parent_task_id = r.id
  ),
  resolved(id) AS (
    SELECT id FROM tasks WHERE superseded_by_id IS NULL
    UNION ALL SELECT t.id FROM tasks t JOIN resolved r ON t.superseded_by_id = r.id
  )
SELECT 'broken_parent_paths' AS check_name,
       (SELECT count(*) FROM tasks) - (SELECT count(*) FROM rooted) AS bad
UNION ALL
SELECT 'broken_successor_paths',
       (SELECT count(*) FROM tasks) - (SELECT count(*) FROM resolved)
UNION ALL
SELECT 'duplicate_standing_primary_runs', count(*)
  FROM (SELECT task_id FROM primary_runs
        GROUP BY task_id HAVING count(*) > 1)
UNION ALL
-- work_create_receipt_kind migration rewrote task.create -> work.create (expect 0).
SELECT 'unmigrated_task_create_receipts', count(*)
  FROM creation_receipts WHERE kind = 'task.create';
SQL

sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/history.db" <<'SQL'
PRAGMA integrity_check;
PRAGMA foreign_key_check;
PRAGMA user_version;
SQL
```

### Compare deliveries and receipts to the snapshot

Repeat the counts in step 1. `tracker_actions` is the active queue. The
five older tables below record earlier deliveries. Compare any remaining
rows to the snapshot. For creation intents, only unbound tasks needed the
retirement timestamp.

```bash
sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/loopflow.db" <<'SQL'
.headers on
.mode column
SELECT 'task_creation_intents' AS table_name, count(*) AS pending
  FROM task_creation_intents i JOIN tasks t ON t.id = i.task_id
  WHERE t.external_issue_id IS NULL AND i.export_json IS NOT NULL
    AND i.export_observed_at IS NOT 9007199254740991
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

Set `bundle` to this Machine's verified pre-cutover rollback bundle. Compare
both directions so a dropped row cannot hide behind an insertion. This
checks the receipt rewrite, Work edges, rebuilt shell table and delivery
payloads without printing their contents.

```bash
python3 - "${bundle:?}/members/lf_home/loopflow.db" <<'COMPARE'
import sqlite3, sys
from pathlib import Path

current = Path.home() / ".lf/loopflow.db"
before = Path(sys.argv[1])
db = sqlite3.connect(current.as_uri() + "?mode=ro", uri=True)
db.execute("ATTACH DATABASE ? AS old", (before.as_uri() + "?mode=ro&immutable=1",))
db.execute("PRAGMA query_only=ON")
db.execute("BEGIN")
for table in ("tracker_actions", "task_creation_intents", "task_changes",
              "project_changes", "task_state_deliveries", "task_comment_deliveries",
              "desktop_shells", "tasks", "creation_receipts"):
    columns = "id,parent_task_id,superseded_by_id" if table == "tasks" else "*"
    expected = columns
    if table == "creation_receipts":
        expected = '''request_id, CASE kind WHEN 'task.create' THEN 'work.create' ELSE kind END,
                      fingerprint,run,task_id,session_id,artifact_key,milestone,
                      result,launch,created_at,updated_at'''
    old = f"SELECT {expected} FROM old.{table}"
    new = f"SELECT {columns} FROM main.{table}"
    for left, right in ((old, new), (new, old)):
        if db.execute(f"{left} EXCEPT {right} LIMIT 1").fetchone() is not None:
            sys.exit(f"Unexpected change in {table}")
db.close()
print("Snapshot comparison passed")
COMPARE
```

### Candidate protocol read checks

Run these commands from a Git checkout. Machine state and ready query the
server. Some commands, including doctor and Work lists, read the store directly.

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

Expect `lf machine state --json` to report each registered remote peer
unreachable with reason `"held for store verification"`. Check the process
inventory for unexpected SSH activity.

### Confirm the hold without writing

Ask for a subscription to a read. A held server refuses it with `unavailable`
and names `lf server resume`. The probe closes immediately on any other answer.
Stop verification if it fails.

```bash
python3 - "$revision" "$digest" <<'PYTHON'
import json, socket, subprocess, sys
revision, digest = int(sys.argv[1]), sys.argv[2]
status = json.loads(subprocess.check_output(["lf", "server", "status"]))
with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(5)
    sock.connect(status["socket"])
    lines = sock.makefile("rb")
    def ask(**frame):
        sock.sendall(json.dumps(frame).encode() + b"\n")
        return json.loads(lines.readline())
    welcome = ask(type="hello", revision=revision, min_revision=revision,
                  client=dict(kind="cli", platform=sys.platform, name="verify", version="1"))
    if (welcome.get("type"), welcome.get("revision"), welcome.get("executable_sha256")) != ("welcome", revision, digest):
        raise SystemExit("Unexpected server")
    reply = ask(type="subscribe", id="check", resume=None,
                operation=dict(kind="machines.state", status=None))
    if reply.get("code") != "unavailable" or "lf server resume" not in reply.get("message", ""):
        raise SystemExit("Verification hold not confirmed")
PYTHON
```

### Repeat across a restart

Identify the held server with `cutover_inventory`, send `SIGTERM` to the
verified PID and wait for its exit. During this requested restart the
supervisor may replace the server. If the socket disappears and the
server stays down, run `lf install server`.

In the writer checklist shell, require a new instance of the staged build
and check the inventory again for old writers.

```bash
previous=${held_instance:?}
held_instance=$(candidate_instance) &&
  test "$held_instance" != "$previous" &&
  cutover_doctor held &&
  cutover_inventory
```

Require the chain to exit zero. In the original verification shell, repeat
the subscription probe and read checks. Stop the verified instance and
compare hashes without resetting `baseline`.

```bash
after=$(store_hashes)
test "$baseline" = "$after"
```

Any discrepancy stops the cutover. Leave the hold in place.

## 4. What the first normal boot does after `lf server resume`

> [!WARNING]
> **The rollback window ends at the first resume.** While both Machines
> are held and other writers excluded, follow the paired rollback procedure
> to restore both. As soon as one resumes, workers can change both databases
> and send tracker or Hub requests before the server reports readiness.
> Restoring local files cannot undo remote effects.

The workers in [server startup](../../rust/loopflow/src/server/service.rs)
run concurrently. Compare their effects to the recorded counts.

- **Retention** checks recorded process identities. It ends dead Run attempts
  and step processes, clears dead primary carrier PIDs and records
  `run_died_at`. It ends dead Session agents and completes their unmoved
  headless Sessions. An interactive Session can stay open after its agent
  exits. Recovery also stops orphaned headless providers. The terminal
  registry adopts live holders and settles missing or ended terminals.
- **Run recovery** can restart a dead carrier even with auto off. The Run
  must have no execution still open, an eligible unfinished Task claimed
  here, a local checkout, and no outstanding limit wait. A cleanly stopped
  carrier clears its PID without recording a death. A parked checkpoint
  stays parked. Use the answer command from `lf ready`. Eligible limit
  waits restart once due. Death recovery can try immediately, then backs
  off from one minute to 30 minutes, up to five starts without progress.
- **Conversation recovery** can restart a down interactive primary Session
  for attended manual Work claimed and checked out here. Idle-stopped,
  deliberately quit and exhausted Sessions stay down.
- **Maintenance** moves legacy history, prunes old observations after 90
  days, prunes files and runs bounded `PRAGMA optimize`. The first writable
  history open can upgrade version 6 to 7 and add the `turns_usage` index.
  The server copies `machine.public` to the local Machine row.
- **External work** can start right away. Tracker polling and delivery can
  change `tracker_actions` and `planning_scope_checks.attempted_at`. Hub
  sync refreshes `usage_daily_rollups`, can add `plan_changes` and
  `plan_unsent`, and exchanges pages over SSH. Browser pages and configured
  mobile access can start listening.

## 5. Go-live

Wait for approval after **both** Machines have passed step 3 and the
writer checklist's held checks.
Keep scheduled jobs frozen until
[both bundles are retired](cutover-rollback.md#verification-and-retire).

**Resume the Hub first, then the spoke.** Run these checks on each Machine
before moving on. A still-held spoke refuses peer reads with `Unavailable`.

```bash
lf server resume
lf server status
lf machine doctor
```

Run the [post-resume writer checks](cutover-writers.md#6-restore-only-after-coordinated-approval).
Confirm the server instance changed and still reports the staged digest
and revision. Require Doctor to exit 0 with no `verification-hold` row and
`ok` for `store`, `lf-binaries` and `strays`. Warnings alone can leave the
exit code at 0.

Once both Machines have resumed, verify convergence.

```bash
lf machine state --json
lf ready
```

Confirm both Machines are reachable and Hub sync completes without protocol
errors. Launch Loopflow Desktop and verify the Work list, a live Session
and `lf server status --diagnostics --json`.
