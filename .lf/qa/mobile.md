# Mobile QA

## Hermetic offscreen screenshots

```bash
uv run python scripts/loopflow-dev.py screenshots
```

In `.lf/scratch/screenshots/manifest.json`, the mobile entries cover shared chat and Task components rendered on AppKit at 390×844 pt. Compare these PNGs with the plan's Visual Intent across themes. For iPhone navigation, `LoopflowiOS` screens, and the native composer, capture the affected screen in Simulator using `.lf/qa/iphone-simulator.md`.

## Phone access against the Mac's real Tailscale

Use a fresh private `LF_HOME` and one `lf` binary that contains the server
change under test for all commands. Check whether the installed signed `lf`
already includes it:

```sh
/Applications/Loopflow.app/Contents/MacOS/lf --version
# lf 0.16.1+f6b561a88 (build f6b561a88 on v0.16.1)
git diff --stat f6b561a88..HEAD -- rust
```

If that diff leaves the server untouched, use
`/Applications/Loopflow.app/Contents/MacOS/lf`. macOS Application Firewall
already allows the Developer ID–signed install; freshly built ad-hoc branch
binaries trigger an interactive firewall prompt per build, holding inbound
non-loopback connections until a person approves them (not runnable headless).

Put a `tailscale` script first on `PATH` that appends one line per invocation
to a private log. Start `lf server run` in that environment and wait for
`lf server status` to report ready before running `lf server mobile`.
This keeps the server under the test's control. Capture its PID for cleanup.
A custom-home `lf server run` exits after 10 minutes with no clients, held
terminals, or unfinished Runs/agents (`CUSTOM_HOME_IDLE` in
`rust/loopflow/src/server/service.rs`); keep a client or check active during
longer runs.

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
the listener answers with an empty reply (curl exit 52); before saved access
opens, the port refuses (curl exit 7); a connect timeout against a listening
port on an ad-hoc branch binary means macOS Application Firewall is waiting on
an interactive prompt.
