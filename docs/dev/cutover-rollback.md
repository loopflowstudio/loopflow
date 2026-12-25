# Cutover rollback point

Follow the [pre-cutover checklist](#pre-cutover-checklist) on both macOS
Machines before switching either build. Stop both, then take a private
rollback bundle on each. Keep both bundles until you
[verify the cutover and retire them](#verification-and-retire).

**[Roll back both Machines](#rollback-procedure) or neither.** A peer can skip
changes below its saved sequence in `plan_carriers.seen_seq`. Post-snapshot
Work and Sessions remain in the displaced databases. Restoring cannot undo
actions already sent to trackers, GitHub or a Hub.

## Why the automatic clone is insufficient

`lf install` can delete `loopflow.db.backup-*` at settlement when no older
build is running. Hourly maintenance prunes even the last clone seven days
after the latest migration. The clone omits the installation and `history.db`,
which the server can upgrade separately.

**Never copy a database over a migrated store in place.** A leftover WAL can
replay newer rows even when `integrity_check` passes, or break the schema.

## Pre-cutover checklist

Use a terminal outside Loopflow on each Machine. Keep the same revision of
`scripts/cutover_rollback.py` throughout. It needs Python 3.9+ with the standard
library and macOS `cp`, `launchctl` and `lsof`.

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
   Check that `lf` uses the [captured entry](#what-a-bundle-captures) and
   doctor reports the expected database. Save the ready server's
   `executable_sha256` for comparison after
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
   Keep both stopped until the switch. The two database backups run in
   sequence, so a writer between them can break the pair.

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

Keep refresh disabled and unloaded until both bundles are retired. Use
[the staged candidate under a hold](cutover-verification.md#2-install-under-a-hold).
During verification, `lf machine doctor` should report `store` as `ok` and
`verification-hold` as `warn`. Check processes manually while held. A ready
server can still be held.

A stream update with `lf install` attempts to load refresh **after** switching
builds and **before** scheduling cleanup. If launchd rejects the disabled job, expect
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

   Restore checks SQLite integrity and foreign keys on the bundle, then
   checks the hashes of staged and installed copies. It parks the displaced
   stores with their `-wal`, `-shm` and `-journal` files alongside the displaced
   installation and plists. Only after these replacements verify does it
   park the current hold and reinstate the snapshot's hold, if any.
   Restore never runs `lf` or starts a server.

   Record the path after `Displaced current state to`. The swaps are separate.
   If interrupted, keep both Machines stopped, keep every displaced directory,
   fix the cause and rerun the same restore.

   Wait for `Restored and verified 9 members, zero store sidecars` on both
   Machines. Reopening the stores can create fresh sidecars. If either
   snapshot already had a hold, keep both Machines stopped for verification.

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
- [ ] After resume, `lf machine doctor --json` shows matching migrations, no
      `verification-hold` row, no store or lock errors, and `ok` for `store`,
      `lf-binaries` and `strays`.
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

## What a bundle captures

Each private bundle lives in
`<HOME>/.lf-machine/cutover-rollback/<YYYYMMDDTHHMMSSZ>-<label>/`, outside
automated cleanup. The directory has mode `0700`. The databases and
`manifest.json` have mode `0600`. A full restore moves aside anything added
where the manifest recorded `present: false`. Restore job loading and refresh
settings separately.

| Root | Required | Optional |
| --- | --- | --- |
| `--lf-home` (default `${LF_HOME:-$HOME/.lf}`) | `loopflow.db`, `bin/` | `history.db`, `verification-hold` |
| `--home` (default `$HOME`) | `.lf-machine/install/`, `.local/bin/lf` (file or symlink) | `Library/LaunchAgents/com.loopflow.refresh.plist`, `Library/LaunchAgents/com.loopflow.cleanup.plist` |
| `--app` | | Desktop bundle (default `/Applications/Loopflow.app` for the account home) |

**Use the original roots for a real rollback.** Both `snapshot` and `restore`
accept these flags. Explicit `--home` ignores inherited `LF_HOME` and uses
`<home>/.lf` unless you pass `--lf-home`. Outside the account home, specify
`--app` to include an app. Relocation retargets the entry but preserves
absolute store and artifact paths in `active.json`.

Snapshot checks the selected store, artifacts and published fallback in
`active.json`. SQLite's backup API includes committed WAL frames. The script
seals each copy in DELETE journal mode and records hashes and schema details.

Snapshot and restore check `machine.lock`,
`loopflow.db.migration.lock`, the server socket and open database or sidecar
handles. For the account home they also reject any loaded `com.loopflow.*`
GUI job, even if idle.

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
