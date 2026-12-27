# Kickoff assumptions (headless)

1. **Rename `WorkTreeProjection.Rollup.strongestExecution` → `strongest`.**
   Only two call sites exist (`WorkTreeProjection.swift` and one assertion in `WorkPortfolioTests.swift`). Unifying the property name with `MobileWorkTree.Rollup.strongest` avoids carrying an alias wrapper.

2. **Exclude ended Work from `WorkScopes.Summary.activeAgents` on both platforms.**
   `WorkTreeProjection` already ignores execution reports on ended Work (`work.ended != nil`). Previously `MobileWorkTree` recorded ended Work with a live execution in `activeIndices` and filtered `!row.ended` only after `PendingChanges.apply` (which only mattered if a pending `workReopen` raced a stale live execution). Filtering `isOpen` once in `WorkScopes.summarize` is simpler and guarantees Desktop/Mobile parity.

3. **Keep `WorkScopes.swift` free of `LoopflowDesign`.**
   No file in `swift/Loopflow/Models/` currently imports `LoopflowDesign`. `RepositoryGraph.swift` keeps `statusFacts` on `WorkTreeProjection.Rollup`, and `MobileAgents.swift` reduces into `WorkScopes.Rollup<WorkExecution>` before calling `MetaLine.Fact.agentStatus`.

4. **Swift toolchain version on this host.**
   This host has Swift 6.1.2 (macOS 15) while `swift/Package.swift` requires Swift 6.2 / macOS 26, so SwiftPM compilation and benchmarks were not executed here (Swift conditional conformance + typealias extension were verified via `swift -e`). Full Swift/iOS verification runs on a Swift 6.2 host or CI.

# Plan review (headless, 2026-12-27)

5. **No code exists yet; questions 1–4 above are intentions, not results.** HEAD is the base commit `385d6b273`.

6. **The performance bar cannot be checked on this host or by CI as it stands.** `syntheticPairedBenchmark` is opt-in, asserts no threshold, and `.github/workflows/macos.yml` never sets `LOOPFLOW_OUTLINER_BENCH`. Assumed: measure base and HEAD by hand on one macOS 26 host and report both; otherwise the PR says it was not measured. Missing input if this must be proven before merge: access to a macOS 26 / Xcode 26 Machine.

7. **`Activity` renamed `Reading`, and `summarize(roots:)` relabelled `under:`** to keep "activity" meaning the Desktop chip counts and "roots" meaning `scopes.roots`. Reversible naming.

8. **Dropped the planned cycle guard in `preorder`.** Deduplicating IDs in `WorkScopes.init` already makes revisits impossible; a test proves termination.

9. Kept sorting at the consumers. Mobile reorders after pending changes, and Desktop alone sorts reports directly. Mobile review checkpoints use the full subtree so they include the selected Work.
10. SwiftPM rejected the 6.2 manifest on Swift 6.1.2. Used a temporary 6.1 package with the projection, tree, shared models, selected supporting declarations and fixture tests. This checks behavior only. No paired timings or iOS results.

# Built review (headless, 2026-12-27, cd8051d30)

11. Advanced without the benchmark. No pass on this host can produce base-vs-HEAD timings, so looping would not help; the one remaining review target is owed in the PR text. Missing input is still a macOS 26 / Xcode 26 Machine.
12. Left `WorkExecutionReading` beside `Reading` un-renamed: the protocol should go with the `Placement`/`Report` merge, not be relabelled.

# Compress

13. Kept the generic summary and existing Machine report types. Renamed the scoped lookup to `agents(under:)` to match both consumers. Verified with a Swift 6.1 fixture executable using the contract models and extracted Revisions and HubCarrier declarations. No Desktop timings or iOS suite.
