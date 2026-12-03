# LOO-1227 open questions

- Concept review Q1 (remove `sessionStart`, `sessionSteers`, `serverDiagnostics`, `sessionBoundary` too): took 1a, remove here. Reversible; revisit if a Desktop caller is in flight on another branch (none on origin/main as of 2026-12-03).
- Concept review Q2 (drop the argv spelling of served operations): recommended 2a, its own Task after this lands. Not filed yet; listed under Deferred findings for ship-review.
- Removed the unused `SessionMoveReport`, `SessionSteerPage`, and `ServerDiagnostics` DTOs with their operations. The Swift diagnostics fixture uses the existing JSON decoder, and Rust keeps the typed fixture coverage.
- Second concept review (at `de710ce8a2`) Q1 (remove the unread explanation answer types and `SessionEvent`): took 1a, remove here. Reversible from history when an explanation screen is built; revisit if one is in flight elsewhere (no `swift/` commits on origin/main since base as of 2026-12-03).
- Second concept review Q2 (argv spelling): still 2a, its own Task after this lands; left in Deferred findings for ship-review to file.
- `SessionEvent.swift` also held three live types. Put `AgentSessionId` and `AgentProcessId` with `SessionRecord`, and `JSONValue` beside `RawJSON`. Their encoding and decoding are unchanged.
- Both passes removed 27 served cases, four `ServerOperation` cases, and 19 unread answer types.
- Compression leaves diagnostics and hook-boundary payload checks to Rust. The Swift fixture sweep still decodes both response envelopes.
