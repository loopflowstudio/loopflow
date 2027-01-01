# Update clients and servers together for protocol 79

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 79 requires an exact match
(`x-revision: 79`, `x-min-revision: 79`). Older clients and servers receive
`incompatible` at handshake. No SQLite migration or manual cleanup is required.

- `work.abandon` returns `{ label, retained }` in place of `{ label, cleaned }`
  (replacing the result shape described in `protocol-73-abandon-result.md`).
  `retained` is required-nullable: `null` when cleanup finished or there was
  nothing to retire, or the single-Work retained-cleanup sentence when cleanup
  did not finish.
- `lf abandon` and `lf work abandon` print `<label>: canceled` when cleanup
  finishes (including unstarted Work) and print the `retained` sentence on
  stdout when cleanup does not finish (while keeping the failure detail on
  stderr).
- Loopflow Desktop and Loopflow Mobile render `retained` verbatim for a single
  affected Work; Desktop keeps its multi-Work batch count Notice when more than
  one selected Work has incomplete cleanup.
- Revision 77 compatibility for pinned `work.attend` forwarding is retired; all
  pinned `work.attend` writes forward as resident peer writes.
