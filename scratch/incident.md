# Loopflow Desktop after restart — December 1, 2026

Fixed on This Mac in `0.16.0+ba86d2e29`. Desktop Work, the existing Antigravity session, and the file reader recovered after the installer relaunched Desktop and the server. A full Mac reboot was not repeated.

## What happened

On This Mac, the installed Loopflow 0.16.0 (`10f43f143`) showed a “Last known” Work sidebar. At 2:25:27 PM PST, LOO-1133 stayed at “Reading workflow…” and both the Antigravity session and `docs/agent-api.md` reported “Server disconnected; refresh state before retrying a command”. At 2:26:26 PM, selecting LOO-1136 showed “Selected Work is unavailable” while the sidebar still said “Last known”. The original screenshots are in the incident conversation.

`lf desktop state --json` reproduced the unavailable reading. `lf server status` reported the listener ready (instance `0bc49063-d788-4607-9b24-b4dabfcd1a18`), and launchd reported server PID 8126 on its first run. Desktop PID 44399 had reconnected at 2:26:11 PM PST but still showed the failed Work read. The CLI could read LOO-1133.

At 2:28:02 PM PST, a sample of PID 8126 (`/tmp/loopflow-desktop-incident.8r4HZ0/server-before.txt`) caught the Work subscription in `acquire_checkout_watch` → `FsEventWatcher::stop` for all 174 samples. The FSEvents callback, observation refresh, and Desktop view-plan subscription were waiting on mutexes throughout the same sample. The server process had started at 10:48 AM PST. LOO-1136 and LOO-1137 both showed `ended: done` in `lf task status` while the cached Active sidebar still listed them.

`lf install` on the Machine's existing `dev` stream promoted `0.16.0+ba86d2e29` (package run `46731266347`), which includes both fixes. It retained the older binaries for running processes and kept the store clone at `~/.lf/loopflow.db.backup-remove_chapters-45be4fd9e9548770`. The new server instance `1b85a6ec-142c-46c8-8827-5fa2f13f26d3` reported the installed executable's SHA-256 and a Desktop client on the new build.

At 2:30 PM PST, `lf --task LOO-1133 open --host desktop` reopened the existing Antigravity session. Desktop reported current Work, Task and Session readings and a usable terminal attachment. `lf --task LOO-1133 desktop capture -p session --trim --json` returned terminal text. `lf --task LOO-1133 desktop files docs/agent-api.md --mode read` opened the file, and the native window showed its rendered Markdown and the `ship-review` workflow. The refreshed Active list contained LOO-1133 and LOO-1096. The new server also answered the diagnostics call that had hung on the old instance.

An earlier follow-up on the same server instance also returned current Work, Task and Session readings, a usable terminal attachment, 2,129 bytes of session text, a `files` response for `docs/agent-api.md`, and server diagnostics. At 2:42:29 PM PST, a fresh `lf --task LOO-1133 desktop state --json` again reported all three readings `current` and the selected session attachment `usable`. At 2:42:30 PM PST, capture returned `available` with 2,129 bytes. Diagnostics returned, and status still showed instance `1b85a6ec-142c-46c8-8827-5fa2f13f26d3` with the upgraded Desktop client.

## Why it happened

1. **The subscription waited for a native watch change before it could return.** In `10f43f143`, `Cache::capture_inner` registers checkout watches before returning the reading. `acquire_checkout_watch` holds the shared watcher mutex while calling `notify::Watcher::watch`. On macOS, `notify` 8.2.0 stops the existing FSEvents stream when adding a path. `stop` yields until the run loop is waiting, which requires the callback to return. The sampled subscription was in that yield loop.
2. **The callback and observation refresh closed the lock cycle.** The old callback synchronously marks checkout facts dirty and takes an observation entry lock. The refresh thread holds an entry lock in `refresh_due_at` while `held_due_at` calls `is_checkout_watched`, which takes the shared watcher mutex. The three stacks match that cycle. Desktop's `subscribe_view_plan` was itself blocked in `observe::read`, so a Desktop reconnect could reach the same server without getting fresh Work. The sample shows the waits, while the old source and the private macOS reproduction in #2065 establish how they fit together. The specific triggering checkout or event, and whether Machine startup had any role, remain unknown.
3. **The coverage exercised steady subscriptions.** #2051 (`6c2560bd0f`) added this checkout-watch path to replace repeated polling. Its reported `file_edits` benchmark kept its Work subscriptions open. The failing overlap needs an event callback while the watch set changes and refresh checks a held fact. The affected build's macOS workflow did not run the focused Rust observation suite now enabled by #2065.

The old status probe answered before the server's hello or any Work read. Diagnostics used the observation cache to count held facts. That explains why a ready listener and a readable local CLI Task could coexist with unavailable served Work. The old hello also awaited Machine identity after taking a connection slot. #2066 addresses that separate failure path. This incident captured the watcher stall and a hung diagnostics call. The sample and incident-window log did not establish a Machine identity stall or 64 occupied slots.

## Prevention

**Shipped.** LOO-1136 (#2065) moves native watch changes to `observe-fs` and has the native callback queue events. Checkout status polls while its watch is pending or fails, and the worker refreshes watched checkouts after a stream restart. The macOS CI fixture holds the backend blocked while watch registration and an unrelated read complete. The private macOS run recorded in #2065 wedged 0.16.0 after one or two watch churn cycles in all three runs. The fixed build completed 1,812 cycles in 60 seconds and 3,444 in 120 seconds with zero churn, welcome, or Work timeouts. LOO-1137 (#2066) moves Machine identity off the hello path so that failure does not consume greeting slots. No additional watcher fix is indicated by this incident. The existing fixture covers a blocked backend, and the real-backend procedure is in [server QA](../.lf/qa/server.md#filesystem-watch-churn).

### Desktop follow-up in this checkout

Desktop's [Work detail](../swift/LoopflowMac/Views/WorkSurfaceView.swift) says “The latest plan does not include it” whenever the selected Task lookup returns no value. During the disconnect, the stale sidebar and a readable CLI Task made that claim misleading. When a selected Task cannot be resolved, use the existing Work reading status to show that the current plan is unavailable or still loading. Reserve the plan-omission message for a current reading that omits the Task. Keep the reread action available when the read fails.

A headless view test should retain the Task selection while its details cannot be resolved. Check the pending and failed readings, then deliver a current reading with the Task absent and check that the message changes.

### Verification after the next normal reboot

Reopen LOO-1133 and check for current Work, Task and Session readings, a usable terminal, and a readable `docs/agent-api.md`.
