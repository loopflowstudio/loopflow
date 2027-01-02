# Update clients and servers together for protocol 83

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 83 requires an exact match
(`x-revision: 83`, `x-min-revision: 83`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `session.attach` (when attaching by Session without an explicit `terminal_id`
  and with no held or pending terminal) now returns `conflict`
  (`data.reason = "take_over_required"`, `data.session_id`, `data.summary`,
  `data.cost`) when the interactive Session is running in an unshared terminal
  (or its client's liveness is unknown), matching `session.open`. Saved
  Sessions with no live client and headless Sessions still return `not_found`;
  an absent or unreadable Machine store returns `unavailable`.
- Loopflow Mobile now lands directly on `This Session is running in another
  terminal.` with **Take over…** when you choose **Use terminal here** (or
  reconnect after an unconfirmed take-over), without passing through
  **Start it**.
- The CLI passes the take-over choice to `session.open` after an attach
  conflict. Older CLIs would stop at the conflict even with `--take-over`,
  which is why the protocol revisions must match.
