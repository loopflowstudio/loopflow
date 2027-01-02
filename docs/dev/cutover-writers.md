# Excluding `0.16.1+a9c2ac935` writers during Step 6

Temporary input for C.2.1 of the Step 6 runbook. Delete this file and its [cutover index](reference-cutover.md) link when LOO-1279 completes.

**Stop every old launcher and writer before the switch.** Keep automatic relaunches frozen through coordinated verification (a7874d) and explicit resume approval. Keep scheduled updates disabled until both [rollback bundles are retired](cutover-rollback.md#verification-and-retire).

On each Machine, use an independent Bash shell outside Loopflow Desktop and managed Sessions. Keep arguments, crontabs and diagnostic output private. A failed check, unknown PID or unexpected restart blocks the switch.

The [released build](https://github.com/loopflowstudio/loopflow/blob/a9c2ac935/rust/loopflow-storage/src/migration_runner.rs) ignores the [reader guard](../../rust/loopflow-storage/src/MIGRATIONS.md). Even when the server rejects protocol 26, `lf session ls` can read SQLite directly and `lf work create` can insert a `task.create` receipt after the [one-time rewrite](../../rust/loopflow-storage/src/migrations/work_create_receipt_kind.sql) to `work.create`. A compatible Doctor report or refused RPC cannot rule out those writes.

## 1. Freeze launches and identify the target

Pause incoming work, remote clients, logins, scripts, timers and automatic relaunches. Let active Runs and agents finish or pause them while their owner still runs. Record the target home, CLI source revision, migration count and last migration from the approved build record before switching.

Read the **candidate protocol revision** from `"x-revision"` in `"$CANDIDATE" server describe --json` on the staged CLI (36 for #2193). Hash the staged server (`Loopflow.app/Contents/MacOS/lf` on macOS, the standalone CLI on Linux) and record its SHA-256 after comparing it with the approved artifact digest. Never take expected values from the live server.

```bash
store_home=${LF_HOME:-"$HOME/.lf"}
domain="gui/$(id -u)"
type -a lf
lf server status
lf doctor --json
```

Match Doctor's `store.database_path` to `$store_home/loopflow.db`. Record the socket from `lf server status` even if the server is down. Check other homes, explicit `LF_BIN` overrides, shell aliases, bundled helpers and pinned artifact paths that could access this store. Repeat for aliases or shared files. A custom home normally runs a detached server. Never launch the old binary against the migrated store to test exclusion.

## 2. Pause schedules and stop automatic restarts

Record the loaded jobs, refresh frequency and disabled jobs first. Let any in-flight install settle before unloading its job. Keep unattended jobs off. A stream install can recreate schedules, so do not use one during the hold. Both refresh and cleanup can run at load on macOS. The old cleanup invokes `lf task retire` every minute. The new one invokes `lf machine cleanup`.

**macOS** — Inspect `launchctl list` and `launchctl print-disabled "$domain"`. For each loaded refresh or cleanup job, set `label` to its exact name and run the following pair. Check custom jobs too, including any surviving `com.loopflow.rental-renewal` job.

```bash
label=com.loopflow.refresh  # repeat for com.loopflow.cleanup
launchctl print "$domain/$label"
launchctl bootout "$domain/$label"
```

**Linux** — Inspect user timers and cron. Stop any matching timer by exact name with `systemctl --user stop "$timer"` and check for an already running service. For an existing crontab make a private backup, then use the editor to comment out only the relevant jobs. Preserve unrelated lines. If `crontab -l` reports no crontab, skip editing. Resolve any other read error before proceeding.

```bash
systemctl --user list-timers --all
umask 077
backup=$(mktemp -d) && crontab -l > "$backup/before" && crontab -e
crontab -l
```

Identify `# loopflow install schedule`, `# loopflow cleanup schedule`, any retired `# loopflow rental renewal`, and untagged scripts that invoke an old entry. Save the original timing fields. Never pipe a failed listing into `crontab -`.

**Supervised server** — Quit Loopflow Desktop fully on all clients to prevent reconnects and allow replacement of `Loopflow.app/Contents/MacOS/lf`. Inspect the supervisor's PID and stop the job itself before signaling any surviving PID.

- On macOS use the same `launchctl print` and `bootout` pair for each loaded target, including `com.loopflow.server`, legacy `com.loopflow.machine` and their legacy variants `com.loopflow.server.<16-hex>` and `com.loopflow.machine.<16-hex>`. The bundled service has `KeepAlive` enabled.
- On Linux list the units below. For each exact target name set `unit`, inspect its PID, stop it and confirm `inactive` with `MainPID=0`. The suffix is the first 16 hex digits of SHA-256 of the canonical home path. If there is no user manager, check for detached servers anyway.

```bash
systemctl --user list-units --all 'com.loopflow.server.*.service' 'com.loopflow.machine.*.service'
systemctl --user show "$unit" -p MainPID -p ActiveState
systemctl --user stop "$unit"
systemctl --user show "$unit" -p MainPID -p ActiveState
```

## 3. Drain remaining processes by PID

Run the inventory below. Inspect the full process tree, including executables named `lf-<digest>`, wrappers, detached children and renamed copies. A writer can close SQLite between commands. A snapshot of open files alone misses it.

| Process to account for | How to drain it |
|---|---|
| Hand-started or detached `lf server run`, surviving supervisor child | Match the socket peer or the PID holding the adjacent `machine.owner-lock`, including after socket removal. Stop the verified server PID. A lock file left on disk is normal. |
| Run owners and step workers | The [released launcher](https://github.com/loopflowstudio/loopflow/blob/a9c2ac935/rust/loopflow/src/lf/commands/graph.rs) uses `lf task run`, `lf … graph run` and children such as `lf -b … skill <name>`. Include operation steps, Flow commands, `lf run`, `lf __step` and any pre-upgrade `lf __run` processes. Drain each Run, then check the parent and every worker PID separately. |
| Managed Sessions and terminal holders | Find any surviving `lf session serve` owner from earlier builds, including under holders. Quit its agent and wait for the owner to exit. In a9c2ac935 the [holder](https://github.com/loopflowstudio/loopflow/blob/a9c2ac935/rust/loopflow-execution/src/terminal_holder.rs) (`lf holder run`, state in `$store_home/holders/<short>`) opens no store. Its PTYs and children survive server replacement. Both builds speak holder revision 5. Drain children, then wait for the idle holder to exit after 60 seconds or stop its verified PID. |
| Interactive or headless CLI, rentals, Desktop helpers and harness exits | Wait for launchers as well as provider children. `harness/agent_process.rs` and `session_record.rs` can write on exit. Hooks in `context_block.rs` and `harness/context.rs` capture a path from `resolve_lf_binary()`. A stable entry follows selection, but a pinned path can still start the old build. Retire old hook sources before resuming. |
| In-flight cron, refresh, cleanup, external `sqlite3`, backup tools or scripts | Stop the trigger first. Let a running install or transaction settle. Identify each remaining writer by PID, including anything holding only `history.db`. That sibling has its own schema and sits outside the main migration backup. |

```bash
cutover_inventory() (
  shopt -s nullglob
  ps -axww -o uid,pid,ppid,lstart,comm || exit 1
  test -r "$store_home/loopflow.db" || exit 1
  for file in "$store_home"/{loopflow,history}.db{,-wal,-shm,-journal} \
              /tmp/lf-"$(id -u)"-*/machine.owner-lock; do
    test -e "$file" || continue
    printf '\nChecking %s\n' "$file"
    if output=$(lsof -nP "$file" 2>&1); then
      printf '%s\n' "$output"
    elif [[ $? != 1 || -n $output ]]; then
      printf 'Scan failed for %s\n%s\n' "$file" "$output" >&2
      exit 1
    fi
  done
)
cutover_inventory
```

On macOS `/tmp` resolves to `/private/tmp`. Check the directories for all relevant accounts. Confirm that any absent sibling really is absent. For each existing file, empty output with `lsof` status 1 and no diagnostic means no visible holder. Resolve permission errors, warnings or incomplete visibility before relying on the result.

For each candidate set `pid` to a single numeric PID greater than 1. Inspect the owner, start time, parent, arguments and running executable locally. Confirm it belongs to this cutover. On macOS set `artifact` to the executable path from `lsof` and match its device and inode to the artifact before hashing it. A path can already point to a replacement.

```bash
ps -ww -p "$pid" -o uid,pid,ppid,lstart,command
lsof -nP -a -p "$pid" -d txt     # macOS
stat -f '%d %i %N' "$artifact"  # macOS
shasum -a 256 "$artifact"       # macOS
readlink "/proc/$pid/exe"       # Linux
sha256sum "/proc/$pid/exe"      # Linux
```

Allow normal exit and recording first. For a verified leftover, recheck identity immediately before each signal. Stop if the PID changed hands. Never signal by name, pattern or process group.

```bash
kill -TERM "$pid"
ps -ww -p "$pid" -o uid,pid,ppid,lstart,command
```

Wait for exit. Only for a stuck process with no work left to flush, recheck its start time and executable, then use `kill -KILL "$pid"` and repeat the PID check. Rescan for orphaned children.

## 4. Verify immediately before the switch

1. Recheck schedules and supervisors. On macOS `launchctl print "$domain/$label"` must report service not found for each unloaded label. On Linux verify `crontab -l`, timers and unit states again.
2. Run `lf doctor --json` from the still-selected entry. Check `store.database_path`, `store.migration_error` (null) and the `store`, `lf-binaries` and `strays` checks (`ok`). Investigate warnings. Doctor groups recorded processes relative to the selected build, which is **still old**.
3. After Doctor exits, run `cutover_inventory` again. Require zero old processes, zero target server owners and zero open descriptors on both databases and their sidecars. Keep the launch freeze in place. If a writer returns, find its launcher and repeat the drain before handing back to C.2.1.

## 5. Verify the promoted build under the hold

Immediately after the switch, verify that schedules and supervisors remain frozen and rerun `cutover_inventory`. Stop on any unexpected launch. During the later [requested restart](cutover-verification.md#repeat-across-a-restart), verify the replacement instance even if the supervisor starts it.

The candidate must include verification hold support (#2192). Once C.2.2 starts the candidate server, use the promoted entry in a fresh Bash shell with the same target home and `jq`. Restore `store_home`, `domain` and the inventory function.

Set `expected_socket`, `expected_revision` (protocol), `expected_sha256`, `expected_source` (CLI source revision) and `expected_head` (last migration) from the independent records in step 1. Check the ledger count and last row in C.2.2 against the same record. The candidate including #2191 has 166 rows ending in `fresh_reopened_checkpoint_generation`.

```bash
type -a lf
set -o pipefail
candidate_instance() {
  lf server status | jq -er --arg socket "$expected_socket" \
    --argjson revision "$expected_revision" --arg digest "$expected_sha256" '
    select(.ready == true and has("error") and .error == null and
           .socket == $socket and .revision == $revision and .executable_sha256 == $digest)
    | .instance | select(type == "string" and length > 0)'
}
cutover_doctor() {
  lf machine doctor --json | jq -e --arg phase "$1" \
    --arg db "$store_home/loopflow.db" --arg source "$expected_source" --arg head "$expected_head" '
    def status($name): [.checks[] | select(.name == $name) | .status];
    select(status("store") == ["ok"] and
           (.store | .database_path == $db and .build_source_revision == $source and
            has("migration_error") and .migration_error == null and
            $head != "" and .latest_known_migration == $head and .latest_applied_migration == $head))
    | select(if $phase == "held" then status("verification-hold") == ["warn"]
             else $phase == "resumed" and status("verification-hold") == [] and
                  status("lf-binaries") == ["ok"] and status("strays") == ["ok"] end)'
}
held_instance=$(candidate_instance) &&
  cutover_doctor held &&
  cutover_inventory
```

Require the chain to exit zero. While held, Doctor returns after the store check and the `verification-hold` warning. **Verify zero old processes and file holders manually.** Match every remaining target PID, including the lock owner and every SQLite holder, to a verified new executable. If an old writer touched the migrated store, keep work paused and escalate for a data check. Stopping it cannot undo a write.

## 6. Restore only after coordinated approval

**Keep both Machines frozen if either result fails or is unavailable.** Wait for a7874d to pass on both Machines and for explicit resume approval. Follow C.2.2 to resume the Hub first, then the spoke. Immediately after each approved resume, in the same shell as step 5, require a new server instance with the same candidate digest and protocol, no hold, and `ok` for `store`, `lf-binaries` and `strays` before moving on.

```bash
resumed_instance=$(candidate_instance) &&
  test -n "$held_instance" && test "$resumed_instance" != "$held_instance" &&
  cutover_doctor resumed &&
  cutover_inventory
```

Stop on any failure, unknown PID or old writer. Restore supervisors, automatic relaunches and schedules at their prior cadence only when both Machines pass and the [rollback checklist](cutover-rollback.md#verification-and-retire) permits restoration. On macOS re-enable a previously enabled refresh label as directed there before restoring its schedule.

- For the standard refresh and cleanup pair, run `lf install schedule "$frequency"` with the saved `weekly`, `daily`, `hourly` or `5min` value. For custom or partially disabled schedules, restore only the previously active jobs with the promoted entry.
- On macOS check each loaded label and its arguments with `launchctl print "$domain/$label"`. On Linux compare `crontab -l` with the private backup, remove obsolete commented entries with `crontab -e` and preserve concurrent edits. Restart any previously active custom timer with `systemctl --user start "$timer"` after verifying its service command.

Verify cleanup now runs `lf machine cleanup`. Repeat the server, Doctor and PID checks on both Machines after jobs have started. Stop further launches if any old writer reappears.
