# Kickoff assumptions (headless)

1. **Rename `WorkTreeProjection.Rollup.strongestExecution` → `strongest`.**
   Only two call sites exist (`WorkTreeProjection.swift` and one assertion in `WorkPortfolioTests.swift`). Unifying the property name with `MobileWorkTree.Rollup.strongest` avoids carrying an alias wrapper.

2. **Exclude ended Work from `WorkScopes.Summary.activeAgents` on both platforms.**
   `WorkTreeProjection` already ignores execution reports on ended Work (`work.ended != nil`). Previously `MobileWorkTree` recorded ended Work with a live execution in `activeIndices` and filtered `!row.ended` only after `PendingChanges.apply` (which only mattered if a pending `workReopen` raced a stale live execution). Filtering `isOpen` once in `WorkScopes.summarize` is simpler and guarantees Desktop/Mobile parity.

3. **Keep `WorkScopes.swift` free of `LoopflowDesign`.**
   No file in `swift/Loopflow/Models/` currently imports `LoopflowDesign`. `RepositoryGraph.swift` keeps `statusFacts` on `WorkTreeProjection.Rollup`, and `MobileAgents.swift` reduces into `WorkScopes.Rollup<WorkExecution>` before calling `MetaLine.Fact.agentStatus`.

4. **Swift toolchain version on this host.**
   This host has Swift 6.1.2 (macOS 15) while `swift/Package.swift` requires Swift 6.2 / macOS 26, so SwiftPM compilation and benchmarks were not executed here (Swift conditional conformance + typealias extension were verified via `swift -e`). Full Swift/iOS verification runs on a Swift 6.2 host or CI.
