# Open assumptions (b83bb7)

- **Kind, not flag.** The brief allows "flag/kind". The plan stores `loss: LinkLoss?` because the
  kind already selects the sentence. Nothing reads which kind it was today. A `Bool` would work if
  the enum feels heavy.
- **Constants removed, not aliased.** About 22 call sites change spelling so the old
  `RegistryQueryError(ServerLink.disconnected)` cannot compile. Keeping the constants would shrink
  the diff and reopen the hole.
- **Rebuilt errors left alone.** `WorkListView.swift:80`, `ServerClient.swift:225` and
  `RemoteMobileClient.swift:393/402` rebuild a `RegistryQueryError` from stored text and drop
  `loss`. No `lostLink` check sees those errors today (traced by reading callers, not by a test).
  If one later should retry, it needs to carry the error rather than its text.
- **`handshakeExpired` copy says "10s"** while the limit is `ServerLink.handshake`. Left as is;
  out of scope.
- **`test_desktop.sh --filter`** is passed through to `swift test` by the script's argument loop;
  not run during design.
