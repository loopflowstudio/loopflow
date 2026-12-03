# Maintained cron Machine

Run the infrastructure Wave's daily telemetry job on the Machine that runs the
Wave's Tasks. That setting is the authority; a hostname in a document is not.

Loopflow releases no longer run on this Machine: `.github/workflows/release.yml`
builds, signs, and publishes them from GitHub Actions ([`release/README.md`](README.md)),
and `lf release run` no longer publishes Loopflow. The daily `release-run` job
and `loopflow-release-publisher` host hook have been retired from
`scripts/bootstrap-cron-host.sh`.

```bash
scripts/bootstrap-cron-host.sh infrastructure
launchctl list | grep loopflow.cron.infrastructure   # macOS
crontab -l | grep loopflow:infrastructure            # Linux
```

With no Wave Machine default, the Wave runs where it is read, so any Machine
may bootstrap it. To pin it elsewhere, set your Machine for the Wave (a personal
value in this Machine's local store) and bootstrap from that Machine:

```bash
lf set machine mini --wave infrastructure
lf wave status infrastructure --json | jq -r '.wave.machine.id'   # must equal `lf machine id`
```

`bootstrap-cron-host.sh` fails before changing any schedule when the Wave is
placed on another Machine.

## Host prerequisites

- Promote an installed release `lf` (`lf install`). The bootstrap and scheduled
  job run its entry gate, `~/.lf-machine/install/gates/1/lf`, whatever `lf`
  comes first on your shell's PATH; promotion replaces the binary behind it.
- Keep the repository's authoritative checkout on the placed Machine.
- Sign in with the native Claude or Codex client on the placed Machine.
- Install `jq` (and any CLI tools used by `telemetry-daily`) on the host path.

The bootstrap reconstructs a minimal environment containing only host paths,
Machine/store paths, and basic locale/temp settings. It uses native provider
authentication and never reads or prints a secret or forwards a Task lease,
provider lease, GitHub token, PM token, or invocation context.

## Telemetry schedule

On macOS the job is a LaunchAgent in your login session's gui domain,
`~/Library/LaunchAgents/loopflow.cron.<wave>.telemetry-daily.plist`, with a
daily `StartCalendarInterval` at 09:00 host-local time. cron runs jobs outside
the login session, where the login Keychain holding provider credentials is out
of reach and Claude logins cannot be written. The agent needs someone logged in
to the Machine; the bootstrap fails with that instruction when the gui domain
is missing.

On Linux the job is a crontab line:

```text
0 9 * * * /bin/sh ~/src/loopflow/.lf/cron/infrastructure.telemetry-daily.sh # loopflow:infrastructure:telemetry-daily
```

Both schedulers run the same generated wrapper, which holds the ordinary `lf`
command in that minimal environment:

```bash
cat .lf/cron/infrastructure.telemetry-daily.sh
# cd ~/src/loopflow && exec env -i HOME=… PATH=… LF_HOME=… ~/.lf-machine/install/gates/1/lf --wave infrastructure --batch graph telemetry-daily >> .lf/logs/telemetry-daily.log 2>&1
```

cron reads only the first 999 bytes of a command and runs that prefix, and the
host PATH alone can exceed it, so the command lives in the wrapper. The
bootstrap refuses to write a line of 1,000 bytes or more.

The bootstrap's telemetry check runs the job the way its scheduler does: on
macOS `launchctl kickstart` starts the loaded agent and the bootstrap waits for
its exit code; on Linux it runs the wrapper. Rerun the bootstrap to rewrite the
wrapper after the host path or checkout moves.

One scheduler runs the job. On macOS the bootstrap first removes the Wave's
`# loopflow:<wave>:` crontab lines, leaving other entries alone, then replaces
any loaded agent of the same label. macOS may ask permission for that crontab
write, so run the bootstrap from a logged-in Terminal; a bootstrap stopped at
the prompt has loaded no agent beside the old lines.

```bash
launchctl print gui/$(id -u)/loopflow.cron.infrastructure.telemetry-daily | grep -E 'state|last exit'
crontab -l | grep loopflow:infrastructure   # nothing on macOS
```

launchd runs a firing missed during sleep when the Machine wakes; cron skips
it. Both use host-local time. Place the Wave on an always-on Machine when
uninterrupted wall-clock cadence matters.

## Retiring an existing release host

On a Machine bootstrapped before CI releases, remove the old `release-run`
agent or crontab line and keep `telemetry-daily`:

```bash
# macOS
launchctl bootout "gui/$(id -u)/loopflow.cron.infrastructure.release-run" 2>/dev/null || true
rm -f "$HOME/Library/LaunchAgents/loopflow.cron.infrastructure.release-run.plist"

# Linux: re-run scripts/bootstrap-cron-host.sh infrastructure to rewrite the crontab without release-run
```

Once CI has published a release, remove the Machine-local
`loopflow-release-publisher` executable as well.
