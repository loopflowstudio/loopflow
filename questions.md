# Assumptions & Notes (Headless Kickoff)

1. **`public private(set) var agentsLevel: WorkId??` + helper methods vs raw mutable `public var`:**
   Chose `private(set)` with `agentsExpanded(at:)`, `setAgentsExpanded(_:at:)`, and `foldAgents(outside:)` so callers never trip Swift's implicit `WorkId?` → `WorkId??` promotion (where assigning a `nil` `WorkId?` sets `.some(nil)` instead of `.none`). Reversible if direct mutation is preferred.

2. **`foldAgents(outside: newValue)` in `MobileDeckView.scope` setter vs removing the setter hook completely:**
   Chose `deck.foldAgents(outside: newValue)` because omitting it leaves `agentsLevel == .some(nil)` after root → repo → Back (re-opening root Agents and leaving root's tiles mounted underneath in `NavigationStack`), which contradicts `docs/surfaces.md` ("Changing levels or opening Work folds it again") and `docs/view-ontology.md` ("Changing scope or opening Work folds the grid"). Meanwhile `foldAgents(outside: nil)` preserves `.some(nil)`, making `showAgents()` order-independent. Reversible if push-and-Back is ever intended to remember expansion.

3. **Build host / flow note:**
   This Machine runs macOS 15.5 / Xcode 16.4 (Swift 6.1.2), while `swift/Package.swift` requires Swift 6.2 / macOS 26 (Xcode 26.2). Also, this Task is currently running on the `code` flow, whereas `AGENTS.md` / `DESIGN.md` specify the `mobile` flow with Simulator render inspection for `swift/` UI changes (even though this refactor makes zero visual changes).
