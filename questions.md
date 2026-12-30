# Open assumptions (b83bb7)

- **Kind (`LinkLoss?`), not `Bool`.** The brief allows "flag/kind". Storing `loss: LinkLoss?` avoids
  a parallel boolean because `LinkLoss` already selects the sentence.
- **Constants removed, not aliased.** Removing `ServerLink.disconnected`, `.unanswered`, and
  `.handshakeExpired` touches ~22 call sites so `RegistryQueryError(ServerLink.disconnected)` fails
  to compile instead of silently dropping retry behavior.
- **`handshakeExpired` copy says `"10s"`** while the constant is `ServerLink.handshake`. Kept
  verbatim; out of scope.
- **Bulk/ticketed EOF errors (`ServerLink.swift:414, 448`)** stay plain `RegistryQueryError(...)`
  (not lost links), preserving current behavior.
- **Field on `RegistryQueryError`, not a dedicated error type.** Concept review weighed making
  `LinkLoss` the thrown error; kept the field because the brief names it and it leaves every
  `is RegistryQueryError` check (notably `machineConnectionMessage`) true.
- **Transfer timeout test.** Reuse the existing stalled Unix peer. Its socket can return EOF on
  shutdown, so the test maps EOF to a disconnect and checks that the deadline still wins.
