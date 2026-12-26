# Mobile QA

## Hermetic offscreen screenshots

```bash
uv run python scripts/loopflow-dev.py screenshots
```

In `.lf/scratch/screenshots/manifest.json`, the mobile entries cover shared chat and Task components rendered on AppKit at 390×844 pt. Compare these PNGs with the plan's Visual Intent across themes. For iPhone navigation, `LoopflowiOS` screens, and the native composer, capture the affected screen in Simulator using `.lf/qa/iphone-simulator.md`.

## Phone access against the Mac's real Tailscale

Use a fresh private `LF_HOME` and the same `lf` for every command. Get the
installed build ID from `/Applications/Loopflow.app/Contents/MacOS/lf --version`.
If `git diff --stat <build>..HEAD -- rust` leaves the server under test unchanged,
use that signed install. Otherwise build the branch. If connections time out
despite a ready listener, check for a macOS Application Firewall prompt.
Each ad-hoc build may need interactive approval for non-loopback traffic.

For the idle check, put a `tailscale` script first on `PATH` that logs one line
per invocation to a private file. Otherwise use the real CLI.

Start `lf server run` and save its PID. Wait for
`lf server status` to report ready before running `lf server mobile`. A private
server exits after 10 minutes without clients, held terminals or unfinished
Runs or agents (`CUSTOM_HOME_IDLE` in `rust/loopflow/src/server/service.rs`).

## Idle phone connection

Paste the reported HTTPS address into Loopflow on an iPhone signed into
the same Tailscale account. On a single-account Mac, an iOS Simulator can
use the same address after `touch "$LF_HOME/mobile-same-device"`. Open the
Task list and leave it connected for at least two minutes. Record readiness
and the trap's invocation count at both ends of the window.

Use local timestamps from `date '+%F %T'` for the start and end. On a quiet
Mac there should be zero Tailscale configuration records in this window.

```sh
/usr/bin/log show --info --start "$start" --end "$end" \
  --predicate 'process == "nehelper" AND eventMessage CONTAINS[c] "Tailscale"'
```

In a separate window, invoke the installed Tailscale CLI once by its full
path with `status --json` and discard stdout. Run the same log query for
that window to confirm it shows the configuration activity. Keep unrelated
Tailscale activity out of both measurements.

Run `lf server mobile --off`. The phone disconnects and the local server
keeps its instance. Stop the private server by its captured PID.

## Daemon outage and recovery

The `server_mobile_changes_preserve_local_connections_and_saved_disable`
transport fixture exercises an outage without interrupting the Mac's tailnet.
It holds a phone connection and local subscription open, changes the daemon
owner, stops the private socket, and brings the approved owner back at the
same address. The virtual-clock test in `server/remote.rs` holds requests
open to exercise status and cancellation while the daemon is unresponsive.

## A phone-shaped client from the Mac

With `mobile-same-device` in the private home, a WebSocket to
`wss://<endpoint>/v1/machine` from this Mac is admitted:
`uv run -q --no-project --with websockets python -I ws.py <url>` sending the
same `hello` JSON as the Unix socket (`client.kind` `mobile`). Without the file
the listener answers with an empty reply (curl exit 52). Before saved access
opens, the port refuses (curl exit 7).
