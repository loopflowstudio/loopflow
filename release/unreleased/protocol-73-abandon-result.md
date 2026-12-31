# Update clients and servers together for protocol 73

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 73 requires an exact match
(`x-revision: 73`, `x-min-revision: 73`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `work.abandon` now returns `AbandonOutcome` (`{ label, cleaned }`) instead of
  a bare label string. `cleaned` is `false` whenever cleanup does not finish
  for the named Work, including when its checkout is kept for an already-merged
  PR.
- Loopflow Desktop and Loopflow Mobile post a transient Notice when an abandon
  returns `cleaned: false`, noting that the Work is canceled but its checkout,
  branch, or PR may remain (aggregated into one count Notice for Desktop
  batches with more than one retained Work). Clean abandons stay silent.
- `lf abandon` / `lf work abandon` now prints the retained-checkout line when
  abandoning Work whose PR already merged and whose checkout is kept.
