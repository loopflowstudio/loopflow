# Immediate steer stopped an Antigravity Chat

On 2026-12-07 at 19:00 UTC the page loopback server (`a164610bb`) saved an immediate steer for the idle `agy` Session `session_460c23650c8a41b5ae35192f6f270f8c` on LOO-1270. Its terminal was still owned by CLI `e7966415a`. The outgoing provider exited on the wake, and the reserved replacement never spawned. An earlier mixed-revision Antigravity wake at 17:08 UTC logged the same pair of failures for a different Session.

## Evidence and restoration

Before recovery, `lf session card <id> --json` reported `liveness=dead` and `state=closed` with `last start failed: invalid data: capture does not belong to a recorded Session in this Machine`. `lf session steers <id> --json` reported one pending steer.

The original log spans lines 135142–135146 of `~/.lf/logs/lf.log`. The request finished successfully, then the old CLI logged `provider history has no admitted Session`. The server received EOF and logged `the provider did not start a turn`. The original capture files, terminal receipt, and Session/steer snapshots are preserved locally in `.lf/scratch/incident-evidence/`.

`lf open --host desktop --no-focus --session <id>` initially reported an attachment failure. The JSON receipt on reopening said Desktop was opening the Session. Subsequent `lf session card` returned `liveness=live` and `state=active`. `lf session steers` returned `pending=0` with the original steer delivered. The provider thread and capture were retained. No store repair or install was required.

## Cause

The migration `single_writer_run_session_steer_move` moved captured rows from `session_events` to `session_inputs`. Read-only SQL found the incident capture in `session_events` in the pre-upgrade backup, and found zero matching captured rows there and one in `session_inputs` in the current store, with the same sequence and Session ID. The older launcher still queried `session_events` both when recording the outgoing provider's reported thread and when resolving the capture for the replacement. The old wake endpoint treated a connection as permission to cycle and sent SIGTERM before checking whether it could reopen. Thus both errors could occur with the capture intact. The server and CLI version difference explains which query each issued. The page request itself had already saved the steer.

## Prevention and verification

The Machine sends a direct Antigravity wake only to parents that advertise the checked wake socket. An older parent keeps its Session and can read its steer at the next prompt. A checked parent verifies the current capture, its Machine's schema, the Task, the checkout and the executable before claiming steers or signaling `agy`. It holds the shared promotion lock on the installed Machine through replacement startup so promotion cannot move the storage between the check and the spawn.

The scratch WebSocket probe runs both binaries in a disposable Machine with the repository's Antigravity fixture provider. It leaves the old launcher running while the new server migrates the database. The before case reproduced `provider history has no admitted Session`, then `the provider did not start a turn`, then `invalid data: capture does not belong to a recorded Session in this Machine`. The same request on the patched server returned `is idle and needs to be reopened to wake on its own`. The old provider stayed on the same PID, thread and capture and delivered the steer on a keyboard turn. With a patched parent, the page started a replacement and delivered the steer on the same Session, thread and capture. The three results are in `incident-websocket-before.log`, `incident-websocket-after.log` and `incident-websocket-current.log`.

`cargo test -p loopflow --test session_launch_contract antigravity` passed seven tests. The unreadable-capture regression failed before the fix because the original provider exited. With the fix it handled the next keyboard turn and its pending steer. The regular wake tests exercise replacement through the same CLI invocation and preserve Ctrl+C and wedged-provider behavior. `cargo test -p loopflow --lib server::wake::tests` passed 24 tests, including the idle wake matrix across every harness. The focused `inherited_capture_requires_a_recorded_owner_and_matching_payload` test also passed. The broader `session_record::` run was stopped while its fixtures contended in SQLite schema setup.

The observed healthy Session was restored with the existing installation. The patch was exercised in private Machines. The checked wake still depends on the OS starting the replacement after preflight. An executable or checkout removed during that interval, or a provider that fails after spawning, can still interrupt the TUI.
