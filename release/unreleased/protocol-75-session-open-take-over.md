# Update clients and servers together for protocol 75

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 75 requires an exact match
(`x-revision: 75`, `x-min-revision: 75`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `session.open` now requires `take_over` (`true` or `false`, no default).
  With `take_over: false`, opening a Session running in an unshared terminal
  returns `conflict` (`data.reason = "take_over_required"`, `data.session_id`)
  instead of stopping the other client.
- Pass `lf resume <session> --take-over` to stop a live unshared client and
  continue in this terminal, or `--fork` to start a new Session while leaving
  the other client running. Desktop and Mobile display the refusal with those
  commands.
- Held-terminal entrance protocol advances to revision 6 (`CloseNotice` carries
  `CloseCause` so automatic Task cleanup refuses with `Busy` while a viewer is
  attached or reconnecting after a server restart).
