# LOO-1227 open questions

- Concept review Q1 (remove `sessionStart`, `sessionSteers`, `serverDiagnostics`, `sessionBoundary` too): took 1a, remove here. Reversible; revisit if a Desktop caller is in flight on another branch (none on origin/main as of 2026-12-03).
- Concept review Q2 (drop the argv spelling of served operations): recommended 2a, its own Task after this lands. Not filed yet; listed under Deferred findings for ship-review.
- Removed the unused `SessionMoveReport`, `SessionSteerPage`, and `ServerDiagnostics` DTOs with their operations. The Swift diagnostics fixture uses the existing JSON decoder, and Rust keeps the typed fixture coverage.
