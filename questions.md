# Assumptions & Notes (Headless Kickoff)

1. **`private var agentsLevel: WorkId??` behind `agentsExpanded(at:)`, `setAgentsExpanded(_:at:)`, and `foldAgents(outside:)`:**
   Concept review tightened `public private(set)` to `private`: nothing outside the deck needs the double optional, and tests assert through `agentsExpanded(at:)`. Reversible.

2. **`foldAgents(outside: newValue)` in `MobileDeckView.scope` setter vs removing the setter hook completely:**
   Chose `deck.foldAgents(outside: newValue)` because omitting it leaves `agentsLevel == .some(nil)` after root → repo → Back (re-opening root Agents and leaving root's tiles mounted underneath in `NavigationStack`), which contradicts `docs/surfaces.md` ("Changing levels or opening Work folds it again") and `docs/view-ontology.md` ("Changing scope or opening Work folds the grid"). Meanwhile `foldAgents(outside: nil)` preserves `.some(nil)`, making `showAgents()` order-independent. Reversible if push-and-Back is ever intended to remember expansion.

3. **Build host / flow note:**
   This Machine runs macOS 15.5 / Xcode 16.4 (Swift 6.1.2), while `swift/Package.swift` requires Swift 6.2 / macOS 26 (Xcode 26.2). Also, this Task is currently running on the `code` flow, whereas `AGENTS.md` / `DESIGN.md` specify the `mobile` flow with Simulator render inspection for `swift/` UI changes (even though this refactor makes zero visual changes).

4. **`level == scope &&` dropped from `workList`'s binding getter (concept review):**
   Assumed redundant once the deck holds a level: `agentsLevel` is `nil`, the current scope, or a just-ended scope whose page is popping. Not verifiable on this host; CI's iOS captures are the check, and restoring the one condition is the fallback.


5. Collapse clears the single expanded level. AgentsGrid only sends false by toggling the expanded heading.
