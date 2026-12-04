# Terminal Transport & Holders

Wire enums live in `rust/loopflow-execution/src/terminal_holder/wire.rs` and `transport/wire.rs` (zero defaults).

## Architecture

- **Server** owns `libghostty-vt` screen state, attached views, and active sizing view.
- **Holder (`lf holder run`)** is one process per build SHA-256: no SQLite, no async runtime, exclusive lock, `setsid` + `AbandonProcessGroup`/`KillMode=process`, 2 MiB PTY ring, exits after 60 s idle.
- Holders outlive server restarts/upgrades; `meta.json` and `exit.json` in the holder directory are the crash-recovery receipt.

## PTY & protocol invariants

- Drain stale terminal query replies after replay using a `CSI 5 n` barrier.
- After server restart, nudge PTY width 1 column narrower for 0.4 s to force agent TUI repaint.
- Close unfinished bracketed paste when a view detaches.
- Gate `aside` messages with a per-session nonce (`ESC _ lf1;<nonce>;…`) to prevent program spoofing.
- Use monotonic uptime for liveness heartbeats and wall-clock `SystemTime` for 15-min completed-Task retirement.
- Advance `HELD_PROTOCOL_REVISION` alongside entrance handshakes in `transport_tests.rs` and `machine_commands.rs`.
