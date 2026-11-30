# Questions (LOO-1134)

Assumptions made with nobody here; each is reversible.

- "Post merge checks" is read as the `macOS on main` workflow, the only red
  workflow on main at `8e7cc155c8`.
- Concept review questions 1–3 taken at their recommendations: terminals
  through an injected carrier with a 10 s attach bound (1a); routed peer reads
  bounded at 45 s, writes keep 120 s (2a); `MachineSocket` move filed as a
  follow-up (3a). Alternatives are in `scratch/plan.md` at `8cff92792e`.
- 45 s is a pick between clients' 60 s and the 10 s peer handshake; any
  routed read legitimately slower than that would change it.
