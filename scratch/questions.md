# Questions (LOO-1134)

Assumptions made with nobody here; each is reversible.

- "Post merge checks" is read as the `macOS on main` workflow, the only red
  workflow on main at `8e7cc155c8`.
- Concept review at `a0dcf0649b`, questions 1–3 taken at their
  recommendations: attach and watch open bounded at 45 s, effectful terminal
  actions keep 120 s (1a); Try again on Not started re-checks via `open()`
  (2a); `MachineSocket` move filed as a follow-up (3a).
- 45 s is a pick between clients' 60 s and the 10 s peer handshake; any
  routed read legitimately slower than that would change it.
- A shell's first start can be refused before it has a checkout. Keep its
  automatic start available on the next open after that refusal.
- Concept review at `5d4716950c`, questions 1–3 taken at their
  recommendations: `MachineSocket` move stays a follow-up (1a); a failed
  first shell start keeps auto-start for Reconnect (2a); `query_until` /
  `request_until` replace `request_as` in single-use callers here (3a).
- Both routed save assertions check receipts by request ID. Keep those IDs
  through the `test-support` client method `request_with_id`.
- Concept review at `d8027f9838`, questions 1–2 taken at their
  recommendations: `MachineSocket` move (1a) and keeping both servers'
  `lf.log` on failure (2a) are follow-up Tasks; LOO-1134 goes to ship-review.
- The blocking SSH client can poll its existing stdout pipe for readability.
  Keep one deadline across partial reads and let the caller consume the bytes.
