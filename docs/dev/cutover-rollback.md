# Cutover rollback point

Take an independent, WAL-safe rollback bundle on each macOS Machine before a
schema-advancing cutover, keep it until verification passes, and restore or
retire it explicitly with `scripts/cutover_rollback.py`. It uses Python 3.9+
with the standard library and the macOS `cp` and `lsof` commands.

```bash
# 1. With both Machines quiet and scheduled updates off, snapshot and verify on each
python3 scripts/cutover_rollback.py snapshot --label pre-cutover
# Created ~/.lf-machine/cutover-rollback/20261214T180000Z-pre-cutover

python3 scripts/cutover_rollback.py verify \
  ~/.lf-machine/cutover-rollback/20261214T180000Z-pre-cutover
# OK: 6 members verified

# 2a. If cutover fails — stop both Machines again, then restore on both
python3 scripts/cutover_rollback.py restore \
  ~/.lf-machine/cutover-rollback/20261214T180000Z-pre-cutover
# Displaced current state to ~/.lf-machine/cutover-rollback/20261214T180000Z-pre-cutover.displaced-20261214T184500Z-abcd1234
# Restored and verified 6 members, zero store sidecars

# 2b. Once cutover verification passes on both Machines — retire and re-enable updates
python3 scripts/cutover_rollback.py retire \
  ~/.lf-machine/cutover-rollback/20261214T180000Z-pre-cutover
# Retired ~/.lf-machine/cutover-rollback/20261214T180000Z-pre-cutover
```

## Why `loopflow.db.backup-*` is not a rollback point

`lf`'s automatic pre-migration clone (`<LF_HOME>/loopflow.db.backup-<version>-<16hex>`)
is not a cutover rollback point:

- **Deleted on settlement:** `lf install` deletes `loopflow.db.backup-*` when a
  switch settles and no older `lf` process is running—which is always true on a
  quiesced Machine.
- **Pruned after 7 days:** Even when a live older process keeps a clone past
  settlement, hourly server maintenance removes it 7 days after the latest
  schema migration.
- **Incomplete scope:** It copies `loopflow.db` only. It omits `history.db`
  (which upgrades lazily outside the migration ledger), staged CLI artifacts
  under `<LF_HOME>/bin/`, install selection state under
  `~/.lf-machine/install/`, `/Applications/Loopflow.app`, and
  `~/.local/bin/lf`.
- **No safe restore path:** There is no restore command. Copying a raw `.db`
  file back over active `-wal`/`-shm`/`-journal` sidecars replays migrated
  frames or corrupts the schema.

## What a bundle captures

Bundles live under `<HOME>/.lf-machine/cutover-rollback/<YYYYMMDDTHHMMSSZ>-<label>/`
(`0700` directory; `0600` database copies and `manifest.json`), outside every
automated pruner (`migration_runner`, `file_retention`, `lf install` artifact
pruning, `scripts/disk_cleanup.py`, and OS temp/cache sweeps).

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
| State store | `lf_home:loopflow.db` | `sqlite` | Core store; required |
| History store | `lf_home:history.db` | `sqlite` | Conversation/turn store; recorded `present: false` when absent |
| Staged CLI artifacts | `lf_home:bin/` | `tree` | Versioned `lf-<64hex>` binaries referenced by `active.json` |
| Install selection | `home:.lf-machine/install/` | `tree` | `active.json`, `gates/`, `artifacts/`, and `receipts/` |
| Installed app | `app:` | `tree` | `/Applications/Loopflow.app` on a Desktop Machine; recorded `present: false` when absent |
| Entry | `home:.local/bin/lf` | `symlink` or `file` | Shell entry point |

Key mechanics:

- **Quiet home required:** Both `snapshot` and `restore` fail with no bypass
  if `machine.lock` or `loopflow.db.migration.lock` is held, `machine.sock` is
  accepting connections, or `lsof` finds any process with `loopflow.db`,
  `history.db`, or a `-wal`/`-shm`/`-journal` sidecar open.
- **WAL-safe SQLite capture:** Both databases are copied via SQLite's online
  backup API (`mode=ro`), sealed to `PRAGMA journal_mode=DELETE` with zero
  sidecars, and checked with `integrity_check` and `foreign_key_check`.
- **Coverage check:** `snapshot` verifies that every path named under
  `selection` and `published_fallback` in `active.json` resolves inside a
  captured member, and fails otherwise.
- **Displace, never delete:** `restore` verifies the bundle first, then moves
  every displaced member—each database together with its `-wal`/`-shm`/`-journal`
  sidecars as one set—into `<bundle-dir>.displaced-<YYYYMMDDTHHMMSSZ>/` before
  placing archived members atomically and re-verifying. The bundle itself is
  never modified, so `restore` is repeatable. Pass `--stores-only` to restore
  only `loopflow.db` and `history.db`.

## Rules the script cannot enforce

- **Stop both Machines before either snapshots, and roll back both or neither.**
  Each store records its peer exchange frontier (`plan_carriers.seen_seq`).
  Restoring one Machine without its peer leaves its sequence behind what the
  peer already believes it sent.
- **Keep scheduled updates off from before snapshot until `retire`.** The
  `com.loopflow.refresh` LaunchAgent runs `lf install` unattended and would
  start—or after a rollback, restart—the cutover.
- **External effects and post-snapshot work are not undone.** Anything the new
  build already pushed to trackers, GitHub, or a Hub stays there. Work or
  Sessions created after the snapshot are absent from the restored store, but
  remain readable in `<bundle-dir>.displaced-<timestamp>/`.

## Machine shapes covered

This runbook covers the two macOS cutover shapes:

- **macOS Machine with Desktop:** has `/Applications/Loopflow.app` (where
  `~/.local/bin/lf` resolves to the bundled helper), `<LF_HOME>/bin/`, and
  `~/.lf-machine/install/`.
- **Secondary always-on macOS Machine:** same layout; `/Applications/Loopflow.app`
  is optional (recorded `present: false` when absent).

Linux is outside this cutover and is not covered here.

## Pre-cutover checklist

Complete every step on **both** Machines before switching either build.

1. **Check free disk space** on the volume holding `<HOME>` and `<LF_HOME>`.
   Reserve at least the combined size of `loopflow.db` and `history.db` plus
   install trees (trees share blocks when cloned on one APFS volume):

   ```bash
   df -h ~ "${LF_HOME:-$HOME/.lf}"
   ```

2. **Disable scheduled updates** on both Machines:

   ```bash
   launchctl disable gui/$(id -u)/com.loopflow.refresh
   launchctl bootout gui/$(id -u)/com.loopflow.refresh
   ```

3. **Quiesce both Machines before either snapshots:**
   - Quit Loopflow Desktop on the Desktop Machine.
   - Stop the server LaunchAgent if loaded:

     ```bash
     launchctl bootout gui/$(id -u)/com.loopflow.server 2>/dev/null || true
     launchctl bootout gui/$(id -u)/com.loopflow.machine 2>/dev/null || true
     ```

   - List remaining `lf` processes and open store handles:

     ```bash
     ps -axo pid,etime,command | grep -E '[ /]lf( |$)'
     lsof -- "${LF_HOME:-$HOME/.lf}/loopflow.db"* "${LF_HOME:-$HOME/.lf}/history.db"* 2>/dev/null || true
     ```

   - Stop any remaining `lf server run`, `lf holder run`, `lf session serve`,
     or CLI processes individually by PID (`kill <pid>`). Never use `pkill` or
     `killall`.

4. **Snapshot and verify** on each Machine:

   ```bash
   python3 scripts/cutover_rollback.py snapshot --label pre-cutover
   python3 scripts/cutover_rollback.py verify \
     ~/.lf-machine/cutover-rollback/<timestamp>-pre-cutover
   ```

   Record the exact bundle path on each Machine before proceeding to cutover.

## Rollback procedure

Run on **both** Machines or neither.

1. **Confirm scheduled updates are still off** on each Machine:

   ```bash
   launchctl print gui/$(id -u)/com.loopflow.refresh 2>&1 | head -n 5
   ```

2. **Quiesce both Machines again** (quit Loopflow Desktop, boot out
   `com.loopflow.server`, and stop every remaining `lf` process individually by
   PID until `lsof` reports no open `loopflow.db*` or `history.db*` handles).

3. **Restore the bundle** on each Machine:

   ```bash
   python3 scripts/cutover_rollback.py restore \
     ~/.lf-machine/cutover-rollback/<timestamp>-pre-cutover
   ```

   Confirm the command reports zero sidecars beside the restored stores and
   note the `.displaced-<timestamp>` path in case post-cutover rows or switch
   receipts need inspection later.

4. **Check the restored build and stores** before starting services:

   ```bash
   lf --version
   lf machine doctor --json
   ```

5. **Restart the pre-cutover server and app** *(unrehearsed in sandbox)*:
   - Run `lf install server` on each Machine (and launch
     `/Applications/Loopflow.app` on the Desktop Machine). If macOS reports
     disabled background access after swapping the app bundle, re-enable
     Loopflow in System Settings → Login Items and re-run `lf install server`.
   - Verify health on both Machines:

     ```bash
     lf server status --json
     lf machine doctor --json
     lf work ls --json
     lf session ls --json
     ```

Keep the bundle and its `.displaced-*` directory until you decide whether to
retry the cutover or inspect displaced state. Leave `com.loopflow.refresh`
disabled until ready to cut over again.

## Verification and retire

Only retire the rollback bundles after cutover verification passes on **both**
Machines:

- [ ] Both Machines run the expected target build (`lf --version`, `lf server status --json`).
- [ ] `lf machine doctor --json` passes on both Machines with no store, schema, or lock errors.
- [ ] Existing Work and Sessions read cleanly (`lf work ls`, `lf session ls`) and live runs behave normally on both Machines.
- [ ] Peer state between the two Machines is healthy and no rollback is needed.

Then retire each Machine's bundle (removes the bundle and any `.displaced-*`
directories after validating `manifest.json`) and re-enable scheduled updates:

```bash
python3 scripts/cutover_rollback.py retire \
  ~/.lf-machine/cutover-rollback/<timestamp>-pre-cutover
launchctl enable gui/$(id -u)/com.loopflow.refresh && lf schedule
```

## Rehearsal scope and unrehearsed steps

| Area | Rehearsal coverage |
| --- | --- |
| Paired WAL-safe snapshot and restore of `loopflow.db` + `history.db` (including v6 and v7, absent `history.db`, and post-server-start copies with multi-MB `-wal`/`-shm` sidecars) | Covered by hermetic tests and isolated Seatbelt-sandbox rehearsal on disposable copies of both Machines' stores |
| Stale `-wal`/`-shm`/`-journal` displacement (and negative proof that raw copy over stale sidecars replays or corrupts) | Covered |
| Quiet-home refusal (`machine.lock`, `loopflow.db.migration.lock`, live open-fd writers via `lsof`), manifest tamper rejection, and `retire` validation | Covered |
| Member put-back across different `--home` roots (`bin/`, `.lf-machine/install/`, app tree, entry symlink, `active.json` path coverage, displaced-state readability) | Covered on disposable `--home` fixtures |
| Reopening restored stores with the pre-cutover `0.16.1` binary (`machine doctor`, `work ls`, `session ls`, `server run`, `server status`, clean `SIGTERM` stop) | Covered in isolated Seatbelt sandbox |
| Live `/Applications/Loopflow.app` in-place replacement, macOS `SMAppService` / `launchd` registration, and Desktop relaunch | **Unrehearsed** (sandboxed rehearsal cannot touch `/Applications` or user launchd) |
| Rolling back only one Machine while its peer stays on the new build | **Unrehearsed** (follow the both-or-neither rule above) |

## Command reference

```bash
python3 scripts/cutover_rollback.py snapshot --label <label> [--home <dir>] [--lf-home <dir>] [--app <path>]
python3 scripts/cutover_rollback.py verify <bundle-dir>
python3 scripts/cutover_rollback.py restore <bundle-dir> [--stores-only] [--home <dir>] [--lf-home <dir>] [--app <path>]
python3 scripts/cutover_rollback.py retire <bundle-dir>
```
