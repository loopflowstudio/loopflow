# Terminal Transport & Holders

The holder and viewer protocols use the same five-byte frame header. Each
protocol defines its tags and payload limits in its own `wire.rs`.

## Architecture

- **Server** prepares the Session and its provider command, and owns the
  pure-Rust [`loopflow-terminal`](../../../loopflow-terminal/README.md) raw byte
  ring, OSC/mode scanner, attachment and sizing state. The holder starts the
  prepared command directly on the PTY.
- **Holder (`lf holder run`)** is one process per build SHA-256: no SQLite, no async runtime, exclusive lock, `setsid` + `AbandonProcessGroup`/`KillMode=process`, 2 MiB PTY ring, exits after 60 s idle.
- Holders outlive server restarts and upgrades. The server adopts an existing
  terminal using `meta.json`, `exit-record.json` and the holder's inventory.
  The holder writes `exit.json` when its child ends.

## PTY & protocol invariants

- Filter fresh-attach snapshots in `loopflow-terminal` (stripping queries, one-shot effects, and stale OSC state) so fresh viewers need no fence; drain stale query replies after continuation catch-up (`from: Some(pos)`) using a `CSI 5 n` barrier.
- Return the entrance's retryable waiting response until adopted output has reached the holder's recorded position and any withheld native output has been incorporated.
- Never resize or nudge unviewed held PTYs during server restart adoption. Nudge PTY width 1 column narrower for 0.4 s (without mutating viewer size ownership, cancelling the restore on any real resize) only on a viewed runtime holder gap or when the sizing owner attaches fresh or falls back to a snapshot of truncated history at unchanged dimensions—with no preceding same-size `SIGWINCH`—forcing dimension-caching agent TUIs to repaint.
- Deliver at most one `SIGWINCH` per resize: let `TIOCSWINSZ` signal dimension changes, send an explicit `SIGWINCH` only when dimensions are unchanged, and skip PTY signaling on same-size handoffs or no-op resize frames.
- Track viewer DEC mode 1004 across multi-chunk snapshots so focus reporting is enabled once after snapshot delivery, and deduplicate forwarded focus reports (`\x1b[I` / `\x1b[O`) per child without blocking focus-driven sizing handoff.
- Persist ended Session previews to `<Machine home>/screens/<session>.screen` (`lf-terminal-screen/1\n` + mode header + up to 256 KiB of filtered raw tail); legacy `.ghostsnp` files read as absent and are removed on the next `.screen` write.
- Close unfinished bracketed paste when a view detaches.
- Gate `aside` messages with a per-session nonce (`ESC _ lf1;<nonce>;…`) to prevent program spoofing.
- Use monotonic uptime for liveness heartbeats and wall-clock `SystemTime` for 15-min completed-Task retirement.
- Advance `HELD_PROTOCOL_REVISION` alongside entrance handshakes in `transport_tests.rs` and `machine_commands.rs`.
