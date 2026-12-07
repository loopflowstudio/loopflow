# Terminal Transport & Holders

The holder and viewer protocols use the same five-byte frame header. Each
protocol defines its tags and payload limits in its own `wire.rs`.

## Architecture

- **Server** prepares the Session and its provider command, and owns the
  `libghostty-vt` screen, attachment and sizing state. The holder starts the
  prepared command directly on the PTY.
- **Holder (`lf holder run`)** is one process per build SHA-256: no SQLite, no async runtime, exclusive lock, `setsid` + `AbandonProcessGroup`/`KillMode=process`, 2 MiB PTY ring, exits after 60 s idle.
- Holders outlive server restarts and upgrades. The server adopts an existing
  terminal using `meta.json`, `exit-record.json` and the holder's inventory.
  The holder writes `exit.json` when its child ends.

## PTY & protocol invariants

- Drain stale terminal query replies after replay using a `CSI 5 n` barrier.
- After server restart, nudge PTY width 1 column narrower for 0.4 s to force agent TUI repaint.
- Close unfinished bracketed paste when a view detaches.
- Gate `aside` messages with a per-session nonce (`ESC _ lf1;<nonce>;…`) to prevent program spoofing.
- Use monotonic uptime for liveness heartbeats and wall-clock `SystemTime` for 15-min completed-Task retirement.
- Advance `HELD_PROTOCOL_REVISION` alongside entrance handshakes in `transport_tests.rs` and `machine_commands.rs`.
- **OSC 7577 Program Resume (emit only):** local Session relays emit signed `ESC ] 7577 ; … ESC \` reports (`["lf", "session", "attach", "<session_id>"]`, no `cwd`) when `OSC7577_TOKEN` is set on a live TTY without `--json`, `LF_VIEWER_STREAM`, or `LF_SERVER_STATUS`, re-emit on replacement terminals, clear (`clear=1`) on `Ctrl+]`, `Event::Detached`, and `CloseReason::Finished | Retired`, and leave the record intact on `SIGHUP`, `SIGTERM`, and `stdin` EOF. Self-`exec()` paths preserve `OSC7577_TOKEN`; `relay_over` strips it from SSH children. Inner OSC 7577 sequences from held PTYs pass through viewers untouched, and holders do not mint `OSC7577_TOKEN` or restore programs from OSC 7577 reports.
