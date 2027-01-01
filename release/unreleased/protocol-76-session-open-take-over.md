# Update clients and servers together for protocol 76

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 76 requires an exact match
(`x-revision: 76`, `x-min-revision: 76`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `session.open` now requires `take_over` (`true` or `false`, no default).
  With `take_over: false`, opening a Session running in an unshared terminal
  returns `conflict` (`data.reason = "take_over_required"`, `data.session_id`,
  `data.summary`, `data.cost`) instead of stopping the other client.
- Pass `lf resume <session> --take-over` to stop a live unshared client and
  continue in this terminal, or `--fork` to start a new Session while leaving
  the other client running. Loopflow Desktop (local and remote TUI panes) and
  Loopflow Mobile show `This Session is running in another terminal.` with
  **Take over…** and ask for confirmation before sending `take_over: true`.
- Desktop's local status socket (`LF_SERVER_STATUS`) adds required-nullable
  `take_over_cost` on readings and the `take_over` action, so Desktop and the
  `lf` binary it launches must update together.
- Held-terminal entrance protocol advances to revision 6 (`CloseNotice` carries
  `CloseCause` so automatic Task cleanup refuses with `Busy` while a viewer is
  attached or reconnecting after a server restart).
