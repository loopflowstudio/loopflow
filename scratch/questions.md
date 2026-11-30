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
