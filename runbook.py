from pathlib import Path
p = Path("docs/dev/cutover-verification.md")
s = p.read_text()
def replace_between(a,b,t):
    global s
    i=s.index(a)
    s=s[:i]+t+s[s.index(b,i):]
replace_between("Verify a migrated", "## How a verification hold works", """Use this procedure for C.2.2 on **both Machines**. Keep them held until
both pass. `lf server resume` starts recovery and external work immediately.

## Before switching either Machine

1. Follow the [writer inventory and exclusion procedure](cutover-writers.md)
   (C.2.1, Task `ed2bc9`). The released `0.16.1+a9c2ac935` can write a store
   ahead of its catalog and ignores the hold. Keep old writers, Loopflow
   Desktop, scheduled updates and cleanup stopped throughout verification.
2. Follow the [paired rollback checklist](cutover-rollback.md) (Task `7dddca`).
   Save both verified bundle paths. The automatic migration clone omits
   `history.db` and can disappear at settlement. On failure, keep both
   Machines stopped or held and use the paired restore procedure.
3. Use an independent Bash shell on each Machine with the default account
   home, `sqlite3`, `jq`, `shasum` and Python 3. Keep output private. Stop
   on a failed check, missing evidence or an unexpected writer.

""")
s=s.replace('Because the file lives inside `<LF_HOME>` rather than `/tmp`, it\nsurvives a reboot.', 'The hold survives a reboot.')
s=s.replace('The CLI also checks the hold before\ncommands can record a Process or fall back to a local write.', 'Use only the commands below. The hold does not block installers,\nolder binaries or direct SQLite writers.')
s=s.replace('Run these read-only checks on each Machine **before** installing.', 'Run these checks on each stopped Machine before promoting the candidate.')
s=s.replace('grep -n \'public\' "$HOME/.lf/config.yaml" || echo "not set in config.yaml"\n','')
replace_between("If SQLite has", "### Read day-of counts", """Inspect the `machine.public` key in the file locally. Preserve the intended
name there before resume. A held CLI refuses `lf config set`.

""")
s=s.replace('so you know what the first normal boot will settle:', '''then repeat on the held store. An unfinished Run, open Session or recorded
PID alone proves neither liveness nor eligibility for restart. Compare with
the process inventory. The populations overlap.''')
s=s.replace("SELECT 'live_primary_runs' AS metric, count(*) AS n\n  FROM runs WHERE is_primary = 1 AND replaced_at IS NULL AND ended_at IS NULL", """SELECT 'unfinished_primary_runs' AS metric, count(*) AS n
  FROM primary_runs WHERE ended_at IS NULL
UNION ALL
SELECT 'runs_with_recorded_pid', count(*) FROM runs WHERE run_pid IS NOT NULL""")
s=s.replace("SELECT 'waiting_checkpoints', count(*)", """SELECT 'open_run_attempts', count(*) FROM run_attempts WHERE ended_at IS NULL
UNION ALL
SELECT 'open_step_processes', count(*) FROM run_steps
  WHERE ended_at IS NULL AND lf_process_id IS NOT NULL
UNION ALL
SELECT 'waiting_checkpoints', count(*)""")
s=s.replace("  FROM run_steps s JOIN runs r USING (run_id)\n  WHERE s.stop_kind = 'checkpoint' AND s.ended_at IS NULL\n    AND r.is_primary = 1 AND r.replaced_at IS NULL", "  FROM run_steps s JOIN primary_runs r USING (run_id)\n  WHERE s.stop_kind = 'checkpoint' AND s.ended_at IS NULL")
s=s.replace('Online snapshots of the unquiesced Machines taken at 2026-12-14 11:40 (before\nquiescing) and replayed in a network- and signal-jailed server start observed:', '''At 11:40 the Machines were still active. These observations came from
copies booted **without a hold**, with network and signals restricted.
A dash means no measurement was recorded.''')
s=s.replace('Live primary Runs (snapshot)', 'Unfinished primary Runs (snapshot)').replace('Sessions ended in first 95 s of normal boot', 'Session agents ended in first 95 s (Sessions completed)')
replace_between("Expect lower live", "## 2. Install", "")
s=s.replace('Set `CANDIDATE` to the absolute path of the verified candidate CLI and\n`CLI_TARGET` to the existing installed CLI entry.', 'Set `CANDIDATE` to the absolute path of the verified standalone candidate CLI.')
s=s.replace('and stop on any error.', 'and keep it open through verification.')
s=s.replace(': "${CANDIDATE:?}" "${CLI_TARGET:?}"\ntest -z "${LF_HOME:-}"', '''set -o pipefail
: "${CANDIDATE:?}"
CLI_TARGET="$HOME/.local/bin/lf"
test -z "${LF_HOME:-}"
test -z "${LF_BIN:-}"
test "$(command -v lf)" = "$CLI_TARGET"''')
s=s.replace('lf machine doctor\n```\n\nExpect', '''lf machine doctor
```

Expect''')
replace_between('Keep the held server running', '### Store integrity', '''### Record the baseline and confirm the held server

Immediately after promotion, repeat the writer inventory and check the
schedule freeze. Keep the rollback bundle and both databases intact.
Record a baseline before requesting a start. Include nonempty WAL files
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

The promotion drains the old server. If the selected server is down, run
`lf install server` under the hold. Check the socket against the recorded
target and the digest and protocol against the **staged** candidate.

```bash
instance=$(lf server status | jq -er --arg sha "$digest" --argjson rev "$revision" '
  select(.ready and .error == null and .revision == $rev and .executable_sha256 == $sha)
  | .instance')
lf machine doctor --json | jq -e '
  any(.checks[]; .name == "verification-hold" and .status == "warn") and
  any(.checks[]; .name == "store" and .status == "ok") and
  (.store | .migration_error == null and .latest_known_migration != null and
    .latest_applied_migration == .latest_known_migration)'
```

Match Doctor's `store.database_path` and `store.build_source_revision` to the
approved home and revision. During the hold, use the manual inventory for
strays and old binaries. Doctor runs those checks only after resume.

''')
s=s.replace('Run read-only SQLite checks against `loopflow.db` and `history.db`:', '''Require `ok` from each integrity check, zero foreign key violations and zero
bad rows below. Match the ledger count and last entry to the reviewed build
(165 and `workspace_shell_ownership` in the rehearsal). Use Doctor's ledger
order, including the row ID tie-breaker. History must retain its day-of version.''')
s=s.replace('-- Ledger frontier (expect 165 / workspace_shell_ownership for this cutover).\n', '').replace('ORDER BY rowid DESC LIMIT 1','ORDER BY applied_at DESC, rowid DESC LIMIT 1')
s=s.replace('-- Work tree invariants: expect 0 orphans, 0 self-links, 0 Work with >1 standing primary Run.','''-- Walk back from each root and final successor. A cycle or missing target
-- leaves Work unreachable, including self-links.
WITH RECURSIVE
  rooted(id) AS (
    SELECT id FROM tasks WHERE parent_task_id IS NULL
    UNION ALL SELECT t.id FROM tasks t JOIN rooted r ON t.parent_task_id = r.id
  ),
  resolved(id) AS (
    SELECT id FROM tasks WHERE superseded_by_id IS NULL
    UNION ALL SELECT t.id FROM tasks t JOIN resolved r ON t.superseded_by_id = r.id
  )''')
replace_between("SELECT 'parent_orphans'", "SELECT 'duplicate_standing", """SELECT 'broken_parent_paths' AS check_name,
       (SELECT count(*) FROM tasks) - (SELECT count(*) FROM rooted) AS bad
UNION ALL
SELECT 'broken_successor_paths',
       (SELECT count(*) FROM tasks) - (SELECT count(*) FROM resolved)
UNION ALL
""")
s=s.replace('FROM (SELECT task_id FROM runs WHERE is_primary = 1 AND replaced_at IS NULL','FROM (SELECT task_id FROM primary_runs')
replace_between("Inspect pending outbound", "### Candidate protocol", """### Compare deliveries and receipts to the snapshot

Repeat the counts in step 1. `tracker_actions` is the active queue. The
five older delivery tables should have no pending rows after the prior
tracker migration. Investigate any nonzero result.

```bash
"""+s[s.index('sqlite3 -readonly',s.index('Inspect pending outbound')):s.index('Compare these counts')]+"""Set `bundle` to this Machine's verified pre-cutover rollback bundle. Compare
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
        expected = """+"'''"+"""request_id, CASE kind WHEN 'task.create' THEN 'work.create' ELSE kind END,
                      fingerprint,run,task_id,session_id,artifact_key,milestone,
                      result,launch,created_at,updated_at"""+"'''"+"""
    old = f"SELECT {expected} FROM old.{table}"
    new = f"SELECT {columns} FROM main.{table}"
    for left, right in ((old, new), (new, old)):
        if db.execute(f"{left} EXCEPT {right} LIMIT 1").fetchone() is not None:
            sys.exit(f"Unexpected change in {table}")
db.close()
print("Snapshot comparison passed")
COMPARE
```

""")
s=s.replace('sqlite3 -readonly "file:$HOME/.lf/loopflow.db?mode=ro"', 'sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/loopflow.db"').replace('sqlite3 -readonly "file:$HOME/.lf/history.db?mode=ro"', 'sqlite3 -init /dev/null -bail -readonly "$HOME/.lf/history.db"')
replace_between('Record `shasum', '## 4.', '''### Repeat across a restart

Use the [writer inventory](cutover-writers.md) to identify the held server.
Send `SIGTERM` to the verified PID, wait for its exit and confirm the old
socket is gone or a new held instance owns it. If the supervisor has not
restarted it, run `lf install server`. Save `previous=$instance`, repeat
the status and Doctor checks (without resetting `baseline`), and require
`test "$instance" != "$previous"`. Repeat the subscription probe and reads,
then stop that instance the same way.

```bash
after=$(store_hashes)
test "$baseline" = "$after"
```

Any discrepancy stops the cutover. Leave the hold in place.

''')
replace_between('On the first normal boot', '## 5.', '''The workers in [server startup](../../rust/loopflow/src/server/service.rs)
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

''')
s=s.replace("Resume only after **both** Machines have passed step 3 while held.", """Wait for approval after **both** Machines have passed step 3 while held.
Keep scheduled jobs frozen until the rollback checklist permits restoration.""")
s=s.replace("and `lf machine doctor` exits 0. While the spoke Machine is still held, the\n   Hub's dials to it receive `Unavailable` (\"held for store verification\").", """and `lf machine doctor` exits 0. Check `lf-binaries` and `strays` now.
   A still-held spoke refuses peer reads with `Unavailable`.""")
p.write_text(s)
