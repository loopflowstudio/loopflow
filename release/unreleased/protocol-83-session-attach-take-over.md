# Update clients and servers together for protocol 83

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 83 requires an exact match
(`x-revision: 83`, `x-min-revision: 83`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

Loopflow Mobile now offers **Take over…** as soon as you open a Session
running in another terminal. Reconnecting after an uncertain take-over asks
for fresh confirmation if the other client is still running.

**Start it again** and **New shell** now work after a terminal ends in Loopflow
Mobile; before, tapping them did nothing.

`session.attach` by Session now returns the same `take_over_required` conflict
as `session.open` for a live or possibly live unshared client. Older CLIs
stop at that conflict before they can send a confirmed open. A missing or
unreadable Machine store returns `unavailable`.
