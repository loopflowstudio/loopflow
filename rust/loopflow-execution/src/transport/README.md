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
- Adoption replays the holder ring without resizing the PTY. If the sizing
  owner needs a snapshot of truncated history or a live view loses output to
  a holder gap, narrow the PTY by one column for 400 ms to force a repaint.
  Restore the width even if the viewer leaves. A real resize during the nudge
  or during catch-up supplies the repaint itself and cancels any restore.
- Let `TIOCSWINSZ` signal dimension changes. Send one explicit `SIGWINCH` for
  a fresh owner at unchanged size with complete history. Same-size handoffs,
  continuations and redundant resize frames leave the PTY alone.
- Track viewer DEC mode 1004 across multi-chunk snapshots so focus reporting is enabled once after snapshot delivery, and deduplicate forwarded focus reports (`\x1b[I` / `\x1b[O`) per child without blocking focus-driven sizing handoff.
- Persist ended Session previews to `<Machine home>/screens/<session>.screen` (`lf-terminal-screen/1\n` + mode header + up to 256 KiB of filtered raw tail); legacy `.ghostsnp` files read as absent and are removed on the next `.screen` write.
- Stream host names in `Event::Title` and refresh detach and exit text from the full Session title. Held viewers never poll SQLite.
- Local viewers send `Request::Placement` once per connection. On child replacement, reuse the cached Session title and the latest placement from a connected local viewer.
- Close unfinished bracketed paste when a view detaches.
- Gate `aside` messages with a per-session nonce (`ESC _ lf1;<nonce>;…`) to prevent program spoofing.
- Process incoming viewer frames (refreshing heartbeat liveness) before expiring silent viewers.
- `Request::CloseNotice` carries `CloseCause` (`TaskCompleted`, `TaskAbandoned`, `ShellClosed`, `TaskUnassigned`). Cleanup causes (`TaskCompleted`, `TaskAbandoned`) return `Reply::Busy` while any viewer is attached or during an adopted previously-viewed terminal's 10 s monotonic reconnect grace (`VIEWER_RECONNECT_GRACE`); explicit causes (`ShellClosed`, `TaskUnassigned`) always end the terminal.
- Use monotonic uptime for liveness heartbeats and reconnect grace, and wall-clock `SystemTime` for 15-min completed-Task retirement.
- Advance `registry::REVISION` (revision 6) alongside `scripts/benchmarks/server_idle.py` and `swift/Loopflow/Services/OwnerProtocol.swift` (`transport_tests.rs` and `machine_commands.rs` read `registry::REVISION` directly).
