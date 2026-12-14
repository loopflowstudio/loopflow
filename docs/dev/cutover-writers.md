# Excluding `0.16.1+a9c2ac935` Writers During Step 6 Cutover

Temporary Step 6 cutover runbook input (for integration into C.2.1): delete this file when `LOO-1279` completes.

## At a glance: verifying a clean cutover

Before switching the store and again immediately after promoting the new build, confirm that no `0.16.1+a9c2ac935` process holds `~/.lf/loopflow.db` or `~/.lf/history.db`, that `lf doctor` reports no superseded binaries, and that `lf server status` reports the promoted build on protocol revision `35`:

```bash
# 1. No external or superseded process holds either SQLite file
lsof ~/.lf/loopflow.db ~/.lf/history.db 2>/dev/null

# 2. Recorded processes and store compatibility are clean
lf doctor --json | python3 -c '
import json, sys
r = json.load(sys.stdin)
print("migration_error:", r["store"]["migration_error"])
for c in r["checks"]:
    if c["name"] in ("store", "lf-binaries", "strays"):
        print(c["status"], c["name"], "-", c["detail"])
'

# 3. Server runs the new build on protocol revision 35
lf server status
```

Expected post-cutover result (only the newly promoted server/CLI PIDs appear in `lsof`, `lf-binaries` reports zero superseded builds, and `revision` is `35`):

```text
migration_error: None
ok store - selected database is compatible with this build
ok lf-binaries - 1 live lf process(es) run lf-a1b2c3d (0.17.0)
ok strays - every process carrying a Loopflow identity belongs to a live Session or run

{"socket":"/private/tmp/lf-501-0123456789abcdef/machine.sock","ready":true,"listening":true,"instance":"...","revision":35,"executable_sha256":"<new-sha256>","clients":[],"error":null}
```

## Why `0.16.1+a9c2ac935` must be excluded by procedure

HEAD and later builds enforce `schema_migrations.reader_floor` at every store open and revalidation gate (see [`MIGRATIONS.md`](../../rust/loopflow-storage/src/MIGRATIONS.md)). Already-released `0.16.1+a9c2ac935` cannot retroactively gain that guard:

- **Socket RPC refuses, direct SQLite does not:** `0.16.1+a9c2ac935` speaks server protocol revision `26` (`MIN_REVISION = 26`) while HEAD speaks revision `35` (`MIN_REVISION = 35`). An `a9c2ac935` client fails on the server socket, but direct SQLite opens bypass the server.
- **Extended ledgers are admitted and `reader_floor` is ignored:** `a9c2ac935` allows `schema_migrations` to extend past its own catalog and does not inspect `reader_floor`.
- **Silent data divergence:** after a rewrite such as `work_create_receipt_kind.sql` (`UPDATE creation_receipts SET kind = 'work.create' WHERE kind = 'task.create'`), a surviving `a9c2ac935` writer keeps inserting `kind = 'task.create'` rows without error.

## Writer-class inventory (`0.16.1+a9c2ac935`)

Every process class that can write `~/.lf/loopflow.db` or `~/.lf/history.db` on `0.16.1+a9c2ac935`, and how it behaves across cutover:

| Writer class | How it appears | Opens SQLite directly? | Cutover handling |
|---|---|---|---|
| **Supervised Machine server** (`lf server run`) | macOS: `gui/$(id -u)/com.loopflow.server`, legacy `com.loopflow.machine`, or legacy custom-home `com.loopflow.server.<16-hex>` / `com.loopflow.machine.<16-hex>`. Linux: `~/.config/systemd/user/com.loopflow.server.<16-hex>.service` or `com.loopflow.machine.<16-hex>.service` (`<16-hex>` = first 16 hex chars of SHA-256 of `LF_HOME`). | Yes (`loopflow.db`, `history.db`) | Stop via OS supervisor before quiescing; do not let launchd/systemd respawn it on the old binary. |
| **Hand-started or detached `lf server run`** (including custom `LF_HOME`) | `lf server run` in `ps`; holds `/tmp/lf-$(id -u)-<16-hex>/machine.owner-lock` (macOS `/private/tmp/...`) and `machine.sock`. | Yes | Identify PID from `ps` and `lsof` on `machine.owner-lock`; stop by PID. |
| **Graph / Flow runners and step workers** | `a9c2ac935`: `lf ... graph run`, `lf flow run`, `lf ... skill run`, `lf -b ...` (HEAD adds `lf __run` and `lf __step`). | Yes | Pause or let active runs finish, then stop any remaining `a9c2ac935` runner/worker PIDs. |
| **Managed session owners & terminal holders** | Pre-holder builds: `lf session serve`. `a9c2ac935` and HEAD: `lf holder run` with state under `~/.lf/holders/<short>` (holder wire revision `5` in both builds). | `lf session serve`: **Yes**. `lf holder run`: **No** (opens no SQLite DB; runs providers directly and exits after 60 s idle). | Stop any surviving `lf session serve` PID (or quit its agent and run `lf resume`). Old `lf holder run` processes cannot touch SQLite; stop an old holder PID only if you also want to terminate its held PTYs rather than letting them drain. |
| **Direct CLI & harness exit paths** | Interactive/headless `lf` commands (`work create`, `rental`, `session_record`, `agent_process.rs` exit recording). | Yes while the `a9c2ac935` process is still alive | Already-running `a9c2ac935` CLI/launcher processes still write exit records in-process when their child finishes; stop or wait for them to exit before switching. Harness hooks (`context_block.rs`, `harness/context.rs`) resolve through `resolve_lf_binary()` (the entry binary) and automatically invoke the new `lf` once promoted. |
| **Scheduled jobs / cron** | macOS LaunchAgents: `~/Library/LaunchAgents/com.loopflow.refresh.plist` (`com.loopflow.refresh`) and `com.loopflow.cleanup.plist` (`com.loopflow.cleanup`, runs `lf task retire` every 60 s). Linux crontab lines marked `# loopflow install schedule` and `# loopflow cleanup schedule`. | Yes (`lf task retire` and `lf install` open the store) | Unload/disable before quiescing so unattended cleanup or refresh cannot fire during cutover; re-enable after switch. |
| **Desktop bundled `lf`** | `Loopflow.app` (`com.loopflow.mac`), bundled helper at `Loopflow.app/Contents/MacOS/lf`. | Yes (helper `lf` subprocesses) | Quit `Loopflow.app` before switching so promotion replaces the app bundle cleanly and no helper runs on the old build. |
| **`history.db` writers** | Same `a9c2ac935` processes above (`history.db` moved from `user_version` 6 to 7 with an additive index; sits outside `schema_migrations` and `loopflow.db.backup-*`, and degrades write failures to `RecordingGap`). | Yes (`history.db`) | Excluded by stopping every `a9c2ac935` process and verifying zero old FDs on `~/.lf/history.db`. |
| **Ad-hoc `sqlite3` / external scripts** | `sqlite3`, Python scripts, or backup tools holding `~/.lf/loopflow.db` or `~/.lf/history.db`. | Yes | Discover via `lsof ~/.lf/loopflow.db ~/.lf/history.db` and stop by PID before switch. |

## Ordered stop-by-PID procedure

Never use pattern-based `pkill` or `killall`. Enumerate exact PIDs, verify each command line and binary version, and signal each PID individually.

### 1. Pause scheduled jobs

**macOS:**

```bash
UID_NUM="$(id -u)"
for label in com.loopflow.refresh com.loopflow.cleanup; do
  launchctl disable "gui/${UID_NUM}/${label}" 2>/dev/null || true
  launchctl bootout "gui/${UID_NUM}/${label}" 2>/dev/null || true
done
```

**Linux:**

Back up the user crontab, then remove lines tagged `# loopflow install schedule` or `# loopflow cleanup schedule`:

```bash
crontab -l > /tmp/crontab.pre-cutover.bak
crontab -l | grep -vE '# loopflow (install|cleanup) schedule$' | crontab -
```

### 2. Stop the supervised Machine server

**macOS:**

```bash
UID_NUM="$(id -u)"
for label in com.loopflow.server com.loopflow.machine; do
  launchctl bootout "gui/${UID_NUM}/${label}" 2>/dev/null || true
done
# Also check for any legacy custom-home server labels:
launchctl print "gui/${UID_NUM}" 2>/dev/null | grep -E 'com\.loopflow\.(server|machine)\.[0-9a-f]{16}' || true
```

If any legacy custom-home label appears, run `launchctl bootout "gui/${UID_NUM}/<label>"` for that exact label.

**Linux:**

```bash
systemctl --user list-units --all --no-legend 'com.loopflow.server.*.service' 'com.loopflow.machine.*.service'
# Stop each listed unit by exact name:
systemctl --user stop <unit-name>
```

### 3. Quit Loopflow Desktop (macOS)

```bash
osascript -e 'tell application "Loopflow" to quit' 2>/dev/null || true
```

Confirm no `Loopflow.app` or `Loopflow.app/Contents/MacOS/lf` process remains in `ps`.

### 4. Enumerate every remaining `a9c2ac935` or store-holding PID

Inspect all three sources so neither recorded nor unrecorded processes are missed:

```bash
# Recorded lf processes and superseded binaries
lf doctor --json

# Every running lf binary and its version
ps -axo pid,ppid,etime,command | grep -E '[ /]lf( |$)' | grep -v grep

# Every open file descriptor on loopflow.db, history.db, and server owner locks
lsof ~/.lf/loopflow.db ~/.lf/history.db /tmp/lf-$(id -u)-*/machine.owner-lock /private/tmp/lf-$(id -u)-*/machine.owner-lock 2>/dev/null
```

For each PID found above, inspect its executable path and version before signaling it (on macOS `lsof -a -p <pid> -d txt | head`; on Linux `readlink -f /proc/<pid>/exe`, then `<exe> --version`). Exclude `lf holder run` if you intentionally leave held PTYs to drain (holders open no SQLite DB); include every `a9c2ac935` server, runner, worker, `lf session serve`, Desktop helper, direct CLI process, and any ad-hoc `sqlite3` / script holding either DB.

### 5. Stop enumerated PIDs individually

```bash
# Send SIGTERM to each verified PID
kill -TERM <pid>

# Wait a few seconds and confirm exit
ps -p <pid>
```

If a verified PID ignores `SIGTERM` after waiting (for example, a wedged process with no live work to flush), send `SIGKILL` to that exact PID only:

```bash
kill -KILL <pid>
ps -p <pid>
```

## Pre-switch verification

Run all three checks immediately before promoting the new build. Every check must be clean before proceeding:

```bash
# 1. Zero open descriptors on loopflow.db, history.db, or machine.owner-lock
lsof ~/.lf/loopflow.db ~/.lf/history.db /tmp/lf-$(id -u)-*/machine.owner-lock /private/tmp/lf-$(id -u)-*/machine.owner-lock 2>/dev/null

# 2. Zero non-holder a9c2ac935 lf processes in the process table
ps -axo pid,etime,command | grep -E '[ /]lf( |$)' | grep -v grep

# 3. Scheduled jobs are unloaded / removed
# macOS:
launchctl print "gui/$(id -u)/com.loopflow.refresh" 2>&1 | head -n 3
launchctl print "gui/$(id -u)/com.loopflow.cleanup" 2>&1 | head -n 3
# Linux:
crontab -l 2>/dev/null | grep -E '# loopflow (install|cleanup) schedule$' || echo "no loopflow cron entries"
```

Expected pre-switch result: `lsof` prints nothing; `ps` shows zero `a9c2ac935` store-opening `lf` processes (at most draining `lf holder run` processes with zero DB descriptors); launchd reports `Could not find service` (or crontab prints `no loopflow cron entries`).

## Post-switch verification and restoring schedules

After promoting the new build and starting the new server:

1. **Re-enable scheduled jobs:**
   - **macOS:**
     ```bash
     UID_NUM="$(id -u)"
     launchctl enable "gui/${UID_NUM}/com.loopflow.refresh"
     launchctl enable "gui/${UID_NUM}/com.loopflow.cleanup"
     lf install schedule
     ```
   - **Linux:** run `lf install schedule` (which installs both `# loopflow install schedule` and `# loopflow cleanup schedule` pointing at the newly promoted binary).
2. **Verify zero superseded writers and healthy new server:**
   ```bash
   # Server answers on protocol revision 35 with the new executable SHA-256
   lf server status

   # Store compatible, zero superseded binaries, zero strays
   lf doctor

   # Every remaining DB holder runs the new binary (check executable path per PID)
   lsof ~/.lf/loopflow.db ~/.lf/history.db 2>/dev/null
   ps -axo pid,etime,command | grep -E '[ /]lf( |$)' | grep -v grep
   ```
   Confirm `lf server status` reports `"ready": true`, `"revision": 35`, and the expected `"executable_sha256"`, `lf doctor` reports `ok` for `store`, `lf-binaries`, and `strays`, and every PID in `lsof` resolves to the newly promoted `lf` binary.
