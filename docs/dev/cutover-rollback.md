# Cutover rollback point

Take an independent, WAL-safe rollback bundle on each macOS Machine before a
schema-advancing cutover, keep it until verification passes, and restore or
retire it explicitly with `scripts/cutover_rollback.py`. It uses Python 3.9+
with the standard library and the macOS `cp`, `launchctl` and `lsof` commands.

Use a terminal outside Loopflow on each Machine. Keep the same revision of
the script available throughout the cutover. Complete the
[pre-cutover checklist](#pre-cutover-checklist) on both Machines, then either
[roll back](#rollback-procedure) or [verify and retire](#verification-and-retire).

## Why the automatic clone is insufficient

On a quiet Machine, `lf install` can delete `loopflow.db.backup-*` as soon as
the switch settles and the process inventory shows no older build running.
Hourly maintenance prunes even the last clone once the latest migration is
seven days old. The clone covers only `loopflow.db`. The server can upgrade
`history.db` separately, and the switch can replace the binaries and receipts.

There is no automatic data restore. **Never copy a database over a migrated
store in place.** SQLite can replay newer rows from a leftover WAL even when
`integrity_check` passes. Other stale frames can make the schema unreadable.

## What a bundle captures

Bundles live under `<HOME>/.lf-machine/cutover-rollback/<YYYYMMDDTHHMMSSZ>-<label>/`
outside the directories scanned by migration, install and disk cleanup jobs.
The bundle directory has mode `0700`. Database copies and `manifest.json`
have mode `0600`.

The manifest uses paths relative to `--home`, `--lf-home`, and `--app`.
Defaults are `$HOME`, `${LF_HOME:-$HOME/.lf}`, and `/Applications/Loopflow.app`.
Explicit `--home` ignores inherited `LF_HOME` and uses `<home>/.lf` unless
you also pass `--lf-home`. Outside the account home, pass `--app` explicitly
to include an app.

**Use the original paths for a real rollback.** Restoring to a disposable
home retargets the shell entry, but preserves `active.json` byte for byte,
including its absolute store and artifact paths. Keep the whole bundle private.

| Member | Root-relative path | Kind | Role |
| --- | --- | --- | --- |
| State store | `lf_home:loopflow.db` | `sqlite` | Required core store |
| History store | `lf_home:history.db` | `sqlite` | Conversation and turn store, recorded `present: false` when absent |
| Staged CLI artifacts | `lf_home:bin/` | `tree` | Versioned `lf-<64hex>` binaries referenced by `active.json` |
| Install selection | `home:.lf-machine/install/` | `tree` | `active.json`, `gates/`, `artifacts/`, and `receipts/` |
| Installed app | `app:` | `tree` | `/Applications/Loopflow.app` on a Desktop Machine, recorded `present: false` when absent |
| Entry | `home:.local/bin/lf` | `symlink` or `file` | Shell entry point |
| Refresh job | `home:Library/LaunchAgents/com.loopflow.refresh.plist` | `file` | Update command and cadence, if installed |
| Cleanup job | `home:Library/LaunchAgents/com.loopflow.cleanup.plist` | `file` | Cleanup command for this build, if installed |
| Verification hold | `lf_home:verification-hold` | `file` | Keeps the Machine held for verification, recorded `present: false` when absent |

For the account home, snapshot and restore refuse to run while any
`com.loopflow.*` job is loaded in the GUI domain, even if idle. A disposable
`--home` skips this probe. The script always checks for held `machine.lock`
and `loopflow.db.migration.lock`, an accepting server socket and open database
or sidecar handles. Keep both Machines quiet between checks.

Snapshot checks the selected store and artifact paths in `active.json`,
including the published fallback. SQLite's online backup API includes
committed WAL frames. The script seals each backup in DELETE journal mode,
checks integrity and foreign keys, and records hashes and schema information
in the manifest. The two backups are sequential, so a writer between them
could break the pair.

**Roll back both Machines or neither.** A peer can skip changes with a
sequence below the value it has already recorded in `plan_carriers.seen_seq`.
Restoring a local snapshot cannot undo actions already sent to trackers,
GitHub or a Hub. Work and Sessions created after the snapshot stay in the
displaced databases and will be absent from the restored ones.

## Machine shapes covered

Both macOS Machines need the CLI entry, staged binaries and install selection.
On the Desktop Machine the entry can link into `/Applications/Loopflow.app`.
The always-on secondary Machine can omit the app. A full restore also restores
absence, so an app, history store or job plist added since the snapshot will
be moved aside. The bundle records the files only. You restore loaded jobs
and refresh settings separately.

## Pre-cutover checklist

Complete these steps on **both** Machines before switching either build.

1. Record the pre-cutover version, install paths and whether scheduled
   updates are enabled. Check the selected store and available disk space.

   ```bash
   command -v lf
   lf --version
   lf machine doctor --json
   lf server status
   store="${LF_HOME:-$HOME/.lf}"
   df -h "$HOME" "$store"
   domain="gui/$(id -u)"
   launchctl print-disabled "$domain" | grep -F '"com.loopflow.refresh"'
   launchctl print "$domain" | awk '$3 ~ /^com[.]loopflow[.]/ {print $3}'
   ```

   Save the list of loaded jobs, including whether cleanup was loaded.
   Check that `lf` uses the captured entry and the doctor reports the expected
   database. Save the ready server's `executable_sha256` for comparison after
   rollback. Reserve room for both stores and the install trees in the bundle
   and a second copy staged at the original paths during restore. Allow for
   displaced data if paths span volumes. APFS clones may share blocks.
   Large stores can take minutes to verify.

2. Disable scheduled updates until retirement so an unattended install
   cannot restart the cutover. The stop procedure unloads the refresh job.

   ```bash
   launchctl disable "$domain/com.loopflow.refresh"
   ```

3. [Stop both Machines](#stop-both-machines) before taking either snapshot.

4. Snapshot on each Machine. Save the exact absolute path printed after
   `Created` as `bundle` in that Machine's terminal and in a private record
   for later use. Substitute the actual timestamp below.

   ```bash
   python3 scripts/cutover_rollback.py snapshot --label pre-cutover
   bundle="$HOME/.lf-machine/cutover-rollback/20261214T180000Z-pre-cutover"
   python3 scripts/cutover_rollback.py verify "$bundle"
   ```

   Require `Recorded 9 members` from snapshot and `OK: 9 members verified`
   from verify on both Machines. An absent member still has a manifest
   record. Check that the recorded presence of the app, history, both plists
   and the verification hold matches each Machine. If a loaded cleanup job
   has no saved plist or any check fails, stop before switching.

## Stop both Machines

Quit Loopflow Desktop, finish or stop active Sessions and Runs, then unload
every `com.loopflow.*` job, including custom labels. Cleanup runs `lf` at
load and every 60 seconds, so checking for a running process can miss it.
Repeat before restore. Avoid logging out or rebooting during the stop.

```bash
domain="gui/$(id -u)"
store="${LF_HOME:-$HOME/.lf}"
launchctl print-disabled "$domain" | grep -F '"com.loopflow.refresh"'
loopflow_jobs() {
  launchctl print "$domain" | awk '$3 ~ /^com[.]loopflow[.]/ {print $3}'
}
loopflow_jobs | while IFS= read -r job
do
  launchctl bootout "$domain/$job" || break
done
loopflow_jobs
ps -axo pid,etime,comm | grep -E '[ /]lfd?(-[[:xdigit:]]+)?$'
lsof -nP +d "$store"
```

Require `"com.loopflow.refresh" => disabled` and no output from the final
`loopflow_jobs`. A disabled job can still be loaded. Resolve any launchctl
or permission errors before proceeding.

Inspect remaining processes locally, including versioned CLI binaries,
`lf server run`, `lf holder run` and `lf session serve`. Identify each
owner before stopping it by PID with
`kill -TERM <pid>`. Never use `pkill` or `killall`. Repeat the process and
handle checks until all Loopflow processes have exited and neither store nor
its sidecars have open handles. Do not delete locks or sidecars yourself.

## During the switch

Keep refresh disabled and unloaded until both bundles are retired.
`lf install` attempts to load refresh **after** switching builds and
**before** scheduling cleanup. If launchd rejects the disabled job, expect
`could not load the com.loopflow.refresh schedule` and a possible nonzero
exit. The switch has already happened at that point. Cleanup may still have
the old definition. Leave it unloaded.

Ignore the suggestion to rerun `lf install schedule` until retirement.
Loading refresh immediately runs `lf install`. After each switch, check
`lf --version`, `lf server status` and `lf machine doctor --json`. Repeat
the refresh and loaded-job checks above. If refresh is enabled or loaded,
disable it and boot it out, then check for an unintended install before
continuing. Investigate any other failure separately.

## Rollback procedure

**Do not run `lf server resume` before rolling back.** It clears the hold and
starts recovery and external work immediately. Stop the held server directly.

1. [Stop both Machines](#stop-both-machines) again. Use the original roots
   and each Machine's own saved `bundle` path. Verify both bundles before
   changing either Machine.

   ```bash
   python3 scripts/cutover_rollback.py verify "$bundle"
   ```

2. For a rollback, run the full restore on both Machines. To retry migration
   with the new build still held, use [`--stores-only`](#retry-a-held-migration)
   instead and skip the remaining rollback steps.

   ```bash
   python3 scripts/cutover_rollback.py restore "$bundle"
   ```

   The script verifies the bundle and stages the replacements. It moves the
   current databases with all `-wal`, `-shm` and `-journal` files, install
   trees, entry and both plists into a sibling
   `.displaced-<timestamp>-<suffix>` directory. It restores the hold last.
   If the snapshot had no hold, this moves `<LF_HOME>/verification-hold`
   from the failed promotion into that directory. If the snapshot had a
   hold, the script puts the original file back. Restore never runs `lf`
   or starts a server.

   Record the path printed after `Displaced current state to`. Each replacement
   is atomic individually. If interrupted, keep both Machines stopped, keep
   every displaced directory, fix the cause and rerun the same restore.

   Wait for `Restored and verified 9 members, zero store sidecars` on both
   Machines. The script checks member hashes, database integrity and foreign
   keys before returning. Opening the stores again can create fresh sidecars.
   If either snapshot already had a hold, stop here and keep both Machines
   stopped for verification.

3. Confirm the saved build and matching known and applied migrations on each
   Machine before restarting services.

   ```bash
   lf --version
   lf machine doctor --json
   ```

4. Restart the pre-cutover server on each Machine with `lf install server`.
   Relaunch Loopflow Desktop where installed. If macOS reports disabled
   background access, re-enable Loopflow in System Settings → Login Items
   and rerun `lf install server`. Check health from an existing repository.

   ```bash
   lf server status
   lf machine doctor --json
   lf work ls --json
   lf session ls --json
   ```

   Require `"ready":true` and the saved `executable_sha256` in the status JSON.
   Check expected Work and Sessions on both Machines. Server startup can
   write recovery records.

5. Only where cleanup was previously loaded, start it from the restored
   plist. The old build uses `lf task retire` and the new one uses
   `lf machine cleanup`.

   ```bash
   launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/com.loopflow.cleanup.plist"
   launchctl print "gui/$(id -u)/com.loopflow.cleanup" >/dev/null
   ```

   Leave refresh disabled and unloaded. Keep the bundles and displaced
   state through any retry. Resume other previously loaded jobs such as
   disk cleanup from their own definitions when safe.

### Retry a held migration

After [rollback step 1](#rollback-procedure), confirm that
`<LF_HOME>/verification-hold` exists on both Machines. Run this on each
Machine to restore the old stores under the new binaries.

```bash
python3 scripts/cutover_rollback.py restore "$bundle" --stores-only
```

This restores only the database pair and leaves the installation and hold
untouched. It cannot create a missing hold. Keep both servers stopped until
you retry the held migration.

## Verification and retire

Only retire after the target cutover passes on **both** Machines.

- [ ] `lf --version` and `lf server status` confirm the expected build and a ready server.
- [ ] `lf machine doctor --json` passes with matching migrations and no store or lock errors.
- [ ] Existing Work and Sessions read cleanly, and Runs behave normally.
- [ ] Peer exchange is healthy and no rollback or displaced data is still needed.

Retirement is the explicit verification decision. It deletes that bundle and
all its marked displaced directories, including any post-snapshot rows there.
Run it separately on each Machine.

```bash
python3 scripts/cutover_rollback.py retire "$bundle"
```

Once both bundles are retired, restore the prior refresh settings. For a
previously enabled schedule, the following command installs both jobs for
the selected build and can trigger an immediate update.

```bash
launchctl enable "gui/$(id -u)/com.loopflow.refresh" && lf install schedule
```

Resume any other jobs you stopped, such as disk cleanup. Check the loaded
jobs against your saved list and confirm cleanup uses the selected build.

## Rehearsal scope and unrehearsed steps

The paired rehearsal used six members per bundle. We restored two disposable
macOS store pairs over copies that had already run a newer server. Both
migrated pairs had nonempty WAL and SHM files.
Replacing only the main files on throwaway copies broke the state database
and failed the history checks. The scripted restores moved the migrated
files and sidecars aside intact.

| Check | Desktop copy | Secondary copy |
| --- | --- | --- |
| History before cutover → after newer server → restored | v7 → v7 → v7 | v6 → v7 → v6 |
| Schema and every table's rows before old server startup | Matched snapshot | Matched snapshot |
| Old server ready with restored executable hash, clean SIGTERM by PID | Passed | Passed |
| Integrity, foreign keys, migration ledger and history version after shutdown | Passed | Passed |

The installed trees and entries were fixtures. We ran the restored
`0.16.1` binary directly inside a Seatbelt sandbox. `lf machine doctor --json`
confirmed the expected store and migrations. The Work and Session list
commands returned empty lists in the disposable checkout. We checked data
by hashing each table before startup. Recovery wrote state rows on startup,
so the running server is too late for an exact row comparison.

Only focused tests covered the two LaunchAgent plists and the verification
hold. The sandbox had no launchd. Focused tests also covered loaded jobs
with a stubbed `launchctl`, uncheckpointed WAL writes, absent history,
rollback journals, busy stores, damaged bundles, repeat restores and retirement.

**Unrehearsed** steps include live app replacement, macOS service registration,
Desktop relaunch, launchd changes (including bootstrap while disabled)
and peer exchange. Neither Machine was tested against a peer left on the
newer build.

## Command reference

```bash
python3 scripts/cutover_rollback.py snapshot --label <label> [--home <dir>] [--lf-home <dir>] [--app <path>]
python3 scripts/cutover_rollback.py verify <bundle-dir>
python3 scripts/cutover_rollback.py restore <bundle-dir> [--stores-only] [--home <dir>] [--lf-home <dir>] [--app <path>]
python3 scripts/cutover_rollback.py retire <bundle-dir>
```
