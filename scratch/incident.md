# Loopflow Desktop after restart — December 1, 2026

On This Mac, the installed Loopflow 0.16.0 (`10f43f143`) showed a “Last known” Work sidebar. At 2:25:27 PM PST, LOO-1133 stayed at “Reading workflow…” and both the Antigravity session and `docs/agent-api.md` reported “Server disconnected; refresh state before retrying a command”. At 2:26:26 PM, selecting LOO-1136 showed “Selected Work is unavailable” while the sidebar still said “Last known”. The original screenshots are in the incident conversation.

`lf desktop state --json` reproduced the unavailable reading. `lf server status` reported the listener ready (instance `0bc49063-d788-4607-9b24-b4dabfcd1a18`), and launchd reported server PID 8126 on its first run. Desktop PID 44399 had reconnected at 2:26:11 PM PST but still showed the failed Work read. The CLI could read LOO-1133.

A sample of PID 8126 (`/tmp/loopflow-desktop-incident.8r4HZ0/server-before.txt`) showed a Work subscription stuck in `acquire_checkout_watch` → `FsEventWatcher::stop`. The FSEvents callback, observation refresh, and Desktop's view-plan subscription were waiting on mutexes in the same sample. This matches the macOS watch deadlock fixed in LOO-1136 (#2065). LOO-1136 and LOO-1137 both already showed `ended: done` in `lf task status`, despite the cached Active sidebar.

`lf install` on the Machine's existing `dev` stream promoted `0.16.0+ba86d2e29` (package run `46731266347`), which includes both fixes. It retained the older binaries for running processes and kept the store clone at `~/.lf/loopflow.db.backup-remove_chapters-45be4fd9e9548770`. The new server instance `1b85a6ec-142c-46c8-8827-5fa2f13f26d3` reported the installed executable's SHA-256 and a Desktop client on the new build.

At 2:30 PM PST, `lf --task LOO-1133 open --host desktop` reopened the existing Antigravity session. Desktop reported current Work, Task and Session readings and a usable terminal attachment. `lf --task LOO-1133 desktop capture -p session --trim --json` returned terminal text. `lf --task LOO-1133 desktop files docs/agent-api.md --mode read` opened the file, and the native window showed its rendered Markdown and the `ship-review` workflow. The refreshed Active list contained LOO-1133 and LOO-1096. The new server also answered the diagnostics call that had hung on the old instance.

Recovery was verified through the installer-triggered app and server relaunch. A full Mac reboot was not repeated. The stale sidebar's “latest plan” message was observed during the disconnect, even though the underlying CLI Task records were readable.
