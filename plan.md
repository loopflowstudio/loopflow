# Derive mobile Agents fold state from deck scope level

## Outcome & demo

Mobile's `AgentsGrid` fold state is derived from a single deck-owned `agentsLevel: WorkId??` on `MobilePanelDeck` instead of an order-fragile `agentsExpanded: Bool` reset inside `MobileDeckView.scope`'s setter.

- `showAgents()` no longer depends on calling `prepareWorkList(scope: nil)` before `deck.jumpToAgents(...)`.
- Changing scope (root → repo → Back, or repo → Back → repo) and opening Work (even within the same scope) still fold `AgentsGrid` as documented in `docs/surfaces.md` and `docs/view-ontology.md`.
- If a scoped Work ends remotely and `MobileDeckView.scope` falls back to root without invoking `scope`'s setter, root Agents stays folded automatically because `agentsLevel` still names the ended scope rather than `.some(nil)`.

**Headless acceptance check (requires a Swift 6.2 / Xcode 26.2 host or CI):**

```bash
# 1. Pure LoopflowMobile unit coverage (order-independence, level isolation, select/scope folding)
scripts/test_desktop.sh --filter MobilePanelDeckTests

# 2. Boundary and repo rules (runs on any host)
uv run python scripts/check_swift_multiplatform_boundaries.py && uv run python scripts/check_repo_rules.py

# 3. iOS Simulator integration tests for MobileDeckView + AgentsGrid
uv run python scripts/test_ios.py \
  -only-testing:LoopflowiOSTests/SessionChatTests/testChatTitleReturnsToRootAndOnlyLiveAgentsGetTiles \
  -only-testing:LoopflowiOSTests/SessionChatTests/testAgentsJumpScrollsToActiveTile \
  -only-testing:LoopflowiOSTests/SessionChatTests/testOnlyASwitcherJumpScrollsTheFoldedRoot \
  -only-testing:LoopflowiOSTests/SessionChatTests/testJumpWithoutAnActiveTileScrollsOnlyIfThereIsAnAgentsHeading \
  -only-testing:LoopflowiOSTests/SessionChatTests/testWorkScopesAcrossThemes
```

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `MobilePanelDeck.agentsExpanded: Bool` | **deleted** | Replaced by `agentsLevel: WorkId??` and derived query `agentsExpanded(at:)`. |
| `MobilePanelDeck.agentsLevel: WorkId??` | **survives** (new) | Single source of truth for Mobile Agents expansion: `nil` (folded everywhere), `.some(nil)` (expanded at root), `.some(id)` (expanded at scope `id`). `public private(set)` to avoid Swift's `WorkId?` → `WorkId??` implicit promotion trap on direct assignment. |
| `MobilePanelDeck.agentsExpanded(at:)` | **survives** (new) | Derived query `agentsLevel == .some(level)` for `MobileDeckView.workList`, `⌘O` shortcut, and tests. |
| `MobilePanelDeck.setAgentsExpanded(_:at:)` | **survives** (new) | Sets `agentsLevel = .some(level)` when expanding; clears to `nil` when collapsing only if `agentsLevel == .some(level)`, so a tearing-down navigation level cannot clobber a newer expanded level. |
| `MobilePanelDeck.foldAgents(outside:)` | **survives** (new) | Clears `agentsLevel` to `nil` only when `agentsLevel != .some(scope)`. Folds on real scope changes (preserving push → Back and Back → re-enter folding) without clobbering `.some(nil)` when `scope = nil` runs after `jumpToAgents()`. |
| `MobilePanelDeck.jumpToAgents(replacingWorkNavigation:)` | **survives** | Sets `agentsLevel = .some(nil)`, bumps `agentsJump`, and optionally bumps `workNavigationRevision`. |
| `MobilePanelDeck.select(_:)` | **survives** | Existing Work-open transition; now also sets `agentsLevel = nil` so opening Work folds Agents even when `nearestScope` equals the current scope. |
| `MobilePanelDeck.agentsJump`, `workNavigationRevision` | **survives** | Existing switcher scroll-jump counter and `NavigationStack` replacement key; unchanged. |
| `MobileDeckView.scope` | **survives** | Existing `@AppStorage("scope")` backed scope with live-tree ended-Work fallback; setter calls `deck.foldAgents(outside: newValue)` instead of unconditional `deck.agentsExpanded = false`. |
| `TaskListView.agentsExpanded: Binding<Bool>`, `AgentsGrid.expanded: Binding<Bool>` | **survives** | View-level boolean bindings wired from `MobileDeckView.workList(_ level:)`; keeps list and grid views decoupled from `MobilePanelDeck`. |

**Migration-only pieces:** none. Pure in-memory UI state; zero SQLite, preference, or wire DTO changes.

## Source of truth & affected surfaces

- **Canonical state:** `MobilePanelDeck.agentsLevel: WorkId??` (`swift/LoopflowMobile/MobilePanelDeck.swift`) owns which scope level (if any) has Agents unfolded. `MobileDeckView.savedScope` (`@AppStorage("scope")`) validated against `feed.tree` remains the source of truth for the active Work list scope.
- **Affected consumers:**
  - `swift/LoopflowMobile/MobilePanelDeck.swift` — replaces `agentsExpanded` with `agentsLevel`, `agentsExpanded(at:)`, `setAgentsExpanded(_:at:)`, `foldAgents(outside:)`, and updates `jumpToAgents(replacingWorkNavigation:)` and `select(_:)`.
  - `swift/LoopflowiOS/MobileDeckView.swift`:
    - `scope` setter: replaces `deck.agentsExpanded = false` with `deck.foldAgents(outside: newValue)`.
    - `workList(_ level:)`: binds `agentsExpanded` with `get: { level == scope && deck.agentsExpanded(at: level) }` and `set: { deck.setAgentsExpanded($0, at: level) }`.
    - `shortcuts` (`⌘O`): replaces `deck.agentsExpanded` with `deck.agentsExpanded(at: nil)`.
    - `showAgents()`: unchanged call flow, now order-independent between `prepareWorkList(scope: nil)` and `deck.jumpToAgents(...)`.
  - `swift/LoopflowTests/MobilePanelDeckTests.swift` — replaces `agentsExpanded` assertions with `agentsLevel` / `agentsExpanded(at:)` and adds full unit coverage.
  - `swift/LoopflowiOSTests/SessionChatTests.swift` — updates 3 `root.deck.agentsExpanded` references (`testChatTitleReturnsToRootAndOnlyLiveAgentsGetTiles`, `testAgentsJumpScrollsToActiveTile`, `testWorkScopesAcrossThemes`) and adds a check that stepping into a scope and popping Back keeps root folded.
- **Absent / error states:**
  - `agentsLevel == nil` means folded everywhere.
  - If the currently scoped Work ends remotely (`feed.tree?.rows[id]?.ended == true`), `MobileDeckView.scope` returns `nil` without calling `scope.set`; `deck.agentsExpanded(at: nil)` evaluates `.some(endedId) == .some(nil) == false`, so root stays folded and off-top levels stay hidden via `level == scope`.
  - Offline/empty agent lists continue to hide `AgentsGrid` in `TaskListView` unchanged.
- **Sibling platform (Loopflow Desktop):** `WorkWindowState.agentsExpanded: Bool` (`swift/LoopflowMac/Work/DesktopPreferencesStore.swift`, `WorkAgentsDrawer.swift`) is a per-window persisted drawer preference that intentionally stays open across navigation (`OffscreenSnapshotHarnessTests.swift`). Desktop has no scope-resetting `showAgents()` jump and stays untouched.
- **Passed-over alternative:** Removing any deck call from `MobileDeckView.scope`'s setter and relying solely on `agentsLevel == .some(level)` was rejected because expanding at root → stepping into a repository → tapping Back to root would keep `agentsLevel == .some(nil)` and re-open root Agents (and keep root's `AgentTile` rows mounted underneath in `NavigationStack`), contradicting `docs/surfaces.md` ("Changing levels or opening Work folds it again") and `docs/view-ontology.md` ("Changing scope or opening Work folds the grid").

## Visual Intent

- **Chrome budget.** Unchanged. `MobileDeckView` keeps the single full-bleed panel track, bottom `DeckTabBar`, and one folded `AgentsHeading` row per Work list level. Zero chrome added, moved, or removed.
- **Hierarchy.** Unchanged. Work rows remain visible by default because `AgentsGrid` starts folded at every level and folds on scope change, remote scope expiry, or opening Work. Switcher jumps still unfold at root and center the active tile (or land on `AgentsHeading`).
- **Surfaces and themes.** Unchanged. Continues composing `AgentsGrid`, `AgentsHeading`, and `BorderedSurface(selected:)` on `palette.stage` across all 24 bundled themes.
- **Visual verification.** This is a state-only refactor with zero visual, token, or layout edits. Per `DESIGN.md` / `AGENTS.md`, `swift/` UI changes run on the `mobile` flow and inspect Simulator renders (`work-agents-jump-{Light,Dark,Terracotta}` and `work-agents-{Light,Dark,Terracotta}`) across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing. Note the toolchain boundary below: this Machine cannot compile Swift 6.2 locally, so Simulator tests and renders must run on a Swift 6.2 / Xcode 26.2 host or CI.

## Boundaries & security

- **Performance & scale:** $O(1)$ optional equality (`WorkId??`), zero allocations, zero persistence or network changes.
- **Host toolchain probe result:** This checkout's Machine (`home_87e5dc2c4d2e0cac17957a17c89c5c50`) runs macOS 15.5 with Xcode 16.4 / Swift 6.1.2, while `swift/Package.swift` pins `swift-tools-version: 6.2` and `.macOS(.v26)` (Xcode 26.2). Running `swift test --package-path swift` here fails immediately with `package 'swift' is using Swift tools version 6.2.0 but the installed version is 6.1.0`. Code edits and `scripts/check_swift_multiplatform_boundaries.py` / `scripts/check_repo_rules.py` run locally; Swift compilation, `MobilePanelDeckTests`, `scripts/test_ios.py`, and Simulator captures require a Swift 6.2 / Xcode 26.2 host or CI.
- **Security and privacy:** `lf security-review` is not needed. No auth, credentials, telemetry, outbound network traffic, persistence, or untrusted input handling changes.

## What goes

- **Deleted:**
  - `MobilePanelDeck.agentsExpanded` stored property in `swift/LoopflowMobile/MobilePanelDeck.swift`.
  - Unconditional `deck.agentsExpanded = false` reset in `MobileDeckView.scope` setter in `swift/LoopflowiOS/MobileDeckView.swift`.
- **Exclusions:**
  - `swift/LoopflowMac/` (Desktop `WorkWindowState.agentsExpanded` is an intentionally sticky per-window drawer preference).
  - `swift/LoopflowiOS/TaskListView.swift` and `swift/LoopflowiOS/AgentsGrid.swift` (existing `Binding<Bool>` interfaces stay clean and unchanged).
  - `docs/surfaces.md`, `docs/view-ontology.md`, `DESIGN.md` (already specify the exact behavior).

## Passes

### Pass 1 — Derive Mobile Agents expansion from `MobilePanelDeck.agentsLevel` and verify

1. **`swift/LoopflowMobile/MobilePanelDeck.swift`:**
   - Replace `public var agentsExpanded = false` with `public private(set) var agentsLevel: WorkId??`.
   - Add:
     - `public func agentsExpanded(at level: WorkId?) -> Bool { agentsLevel == .some(level) }`
     - `public func setAgentsExpanded(_ expanded: Bool, at level: WorkId?)` (`agentsLevel = .some(level)` when `expanded`; clears to `nil` when `!expanded && agentsLevel == .some(level)`).
     - `public func foldAgents(outside scope: WorkId?)` (`if agentsLevel != .some(scope) { agentsLevel = nil }`).
   - Update `jumpToAgents(replacingWorkNavigation:)` to set `agentsLevel = .some(nil)`.
   - Update `select(_:)` to set `agentsLevel = nil`.
2. **`swift/LoopflowiOS/MobileDeckView.swift`:**
   - In `scope` setter, replace `deck.agentsExpanded = false` with `deck.foldAgents(outside: newValue)`.
   - In `workList(_ level:)`, bind `agentsExpanded` to `get: { level == scope && deck.agentsExpanded(at: level) }`, `set: { deck.setAgentsExpanded($0, at: level) }`.
   - In `shortcuts` (`⌘O`), replace `deck.agentsExpanded` with `deck.agentsExpanded(at: nil)`.
3. **`swift/LoopflowTests/MobilePanelDeckTests.swift`:**
   - Update `everySwitcherJumpUnfoldsAgentsAndRequestsPositioning` to assert `agentsLevel` and `agentsExpanded(at:)`.
   - Add unit tests covering:
     - Initial folded state at root and scoped levels.
     - Expanding at root vs a scoped `WorkId` isolates other levels, and collapsing a non-matching level does not clobber the active expanded level.
     - `foldAgents(outside:)` folds when leaving a level (root → repo, repo → root, repo A → repo B) and preserves expansion when scope matches.
     - Order-independence of `showAgents()`: `foldAgents(outside: nil)` before `jumpToAgents()` and `jumpToAgents()` before `foldAgents(outside: nil)` both end with `agentsLevel == .some(nil)` and `agentsExpanded(at: nil) == true`.
     - `select(_:)` folds both root and scoped Agents expansion.
4. **`swift/LoopflowiOSTests/SessionChatTests.swift`:**
   - Update the 3 `root.deck.agentsExpanded` references (`testChatTitleReturnsToRootAndOnlyLiveAgentsGetTiles`, `testAgentsJumpScrollsToActiveTile`, `testWorkScopesAcrossThemes`) to use `agentsLevel` / `agentsExpanded(at:)` / `setAgentsExpanded(true, at: nil)`.
   - Verify root stays folded after expanding at root, stepping into a repository, and popping Back (or via scope update).
5. **Verification:**
   - Run `uv run python scripts/check_swift_multiplatform_boundaries.py` and `uv run python scripts/check_repo_rules.py`.
   - Run `MobilePanelDeckTests`, the targeted `SessionChatTests` suite, and Simulator screenshot inspection on a Swift 6.2 / Xcode 26.2 host or CI.
