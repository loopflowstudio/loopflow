# Update clients and servers together for protocol 73

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 73 requires an exact match
(`x-revision: 73`, `x-min-revision: 73`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `work.abandon` returns `{ label, cleaned }` in place of a label string.
  `cleaned` reports whether cleanup finished for the named Work.
- Loopflow Desktop and Loopflow Mobile warn when cancellation succeeds but
  the checkout, branch, or PR may remain. Desktop groups affected rows in
  one Notice.
- `lf abandon` and `lf work abandon` now report a retained checkout when
  the PR already merged.
