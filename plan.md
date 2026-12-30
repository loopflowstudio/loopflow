# 77b9b2 — Route Desktop session checkouts, chat actions, and forkTurn from `SessionStatus.workspaceId`

Single-PR Swift change (~55 lines net) following 8511c3 (#2426), which added `workspace_id` to every `SessionStatus` at base `6deb2419aa` (protocol revision 59). No Rust, SQLite, or wire changes.

## Outcome & demo

Desktop resolves a Session's checkout, file-opening capability, chat page/file actions, and turn-fork routing from the right owner (`SessionStatus.workspaceId`, the resolved Workspace's binding, and `presentation.key`) instead of conflating all three with the page's Work (`workID(for: selection)`):

- On an **unbound Session page** whose Session runs inside a live Workspace: Companion **Files** lists that checkout's directory tree (browse-only if the Workspace is unbound; full file open, live watch, and `⌘K` file search if the Workspace is bound), **Shell** (`⌘J` and palette `.shell` mode) opens in that checkout instead of posting `"No Workspace yet."`, and Chat **`@file` completion** searches that checkout.
- On a **bound Session page** whose Session runs inside an **unbound Workspace**: Companion **Files** stays browse-only (`bound: false`) and `⌘K` offers no unopenable file hits, matching the server's `workspace::file_owner` rule instead of failing live watch and file reads.
- On a **bound or unbound Workspace page** showing an unbound or cross-bound Session: Chat `@file` completion resolves from the Session's checkout (`sessionFiles`); `readPage` / `openPage` require a bound Workspace (`workID(for: files.place) != nil`) and route `openPage` to `.work(owner)` when the current page's Work does not include that Workspace's owner.
- **Fork** on a turn diff card is offered only for local bound Sessions (`!remote && key.task != nil`) and sends `session: key.sessionId, task: key.task, machine: key.machineId` (the Session's own binding and Machine routing) instead of `task: work?.rawValue, machine: nil`.
- On a **bound Session page** whose Work has multiple live checkouts, Files, Shell, and palette search narrow to the Session's own live `workspaceId`, falling back to the Session's bound Work's live checkouts when `workspaceId` is absent or ended.

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter 'WorkCompanionTests|WorkDesktopTests|WorkShellDockTests|WorkPaletteShellTests|DesignDisciplineTests|DesignRatchetTests'
```
Followed by rendered screenshot verification across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`:
```bash
uv run python scripts/loopflow-dev.py screenshots
```

## Noun inventory

| Noun | Verdict | Role / justification |
|---|---|---|
| `SessionStatus.workspaceId` | survives | Server-resolved canonical live enclosing `WorkspaceId?` on every Session status (landed in #2426). |
| `WorkTreeProjection.checkouts(for:)` | survives | Single checkout-resolution query for `.workspace`, `.session`, and `.work`. Gains the `.session` branch checking `session(place)?.value.workspaceId` first, then falling back to `workID(for: place)`. |
| `WorkTreeProjection.workID(for:)` | survives (reused) | Already resolves a Workspace's binding via `workID(for: files.place)`; reused in `WorkDetailView`, `WorkPalette`, and `WorkSessionPane` so no new `isBound(_:)` helper is needed. |
| `WorkSessionPresentation.key` (`SessionTranscriptKey`) | survives | Existing canonical Session routing tuple `(machineId, sessionId, task)` from `WorkSessionDeckStore.transcriptKey`; now also drives `forkTurn`. |
| `WorkSessionPane.checkoutFiles(_:)` | **deleted** | Subsumed by `WorkTreeProjection.checkouts(for: .session)` filtered to `address.machine`. Only caller was `chatActions`. |
| `WorkSessionPane.sessionFiles` | collapsed (private property) | 3-line same-Machine single-choice filter over `checkouts(for: .session(machineId: address.machine, id: address.id))` (replaces `work.flatMap(checkoutFiles)`). Zero public surface. |
| `WorkSessionPane.work` | survives (narrowed) | Still drives page-scoped UI (`WorkAgentsDrawer`, tracker `referencePrefixes`, `openChanges`, `readPatch`, and Review inclusion check in `openPage`). No longer drives Session checkout lookup or `forkTurn`. |

Migration-only pieces: none.

## Source of truth & affected surfaces

**Canonical records:**
- `SessionStatus.workspaceId` (`MachineState` → `WorkTreeProjection.sessionIndex`) is the source of truth for which Workspace a Session runs in.
- `WorkTreeProjection.workspaces` indexes both bound (`work.workspaces`) and unbound (`body.unboundWorkspaces`) Workspaces by `.workspace(machineId:id:)`.
- `WorkTreeProjection.workID(for: files.place)` (`workspace(files.place)?.value.workId`) is the source of truth for whether a resolved Workspace satisfies server `workspace::file_owner` (`workspace.file.read`, `workspace.file.save`, `workspace.files.watch`) and `WorkReviewView.linkedOwner`.
- `WorkSessionDeckStore.transcriptKey(for:in:)` (`SessionTranscriptKey`) is the source of truth for a Session's own Work binding (`task`) and Machine pin (`machineId`).

**Affected consumers:**
1. **`WorkTreeProjection.checkouts(for:)`** (`swift/LoopflowMac/Work/WorkCompanionStore.swift:29`):
   ```swift
   func checkouts(for place: ViewAddress.Place) -> [WorkspaceAddress] {
       if case .workspace(let machine, let id) = place {
           guard let report = workspace(place), report.value.endedAt == nil else { return [] }
           return [.init(workspace: id, machine: machine)]
       }
       if case .session(let machine, _) = place, let id = session(place)?.value.workspaceId {
           let own = checkouts(for: .workspace(machineId: machine, id: id))
           if !own.isEmpty { return own }
       }
       guard let work = workID(for: place) else { return [] }
       return (states[work] ?? []).flatMap { report in
           report.value.workspaces.filter { $0.endedAt == nil }.map {
               WorkspaceAddress(workspace: $0.id, machine: report.machine)
           }
       }
   }
   ```
   Callers that automatically pick up the new `.session` behavior:
   - `WorkWindow.toggleShell` / `openShell` / `WorkShellDockView.tabs` (`WorkShellDock.swift:113,124,222`) — `⌘J` opens a Shell in the Session's live Workspace instead of posting `"No Workspace yet."`.
   - `WorkPaletteController.open(.shell)` (`WorkPalette.swift:161`) — Shell picker lists the Session's live Workspace.
   - `WorkDetailView.changes` (`WorkDetailView.swift:93`) and `WorkStore.resolveLink` (`WorkStore.swift:371`) pass `.work(work)` — unaffected.

2. **`WorkDetailView.filesMode` (`swift/LoopflowMac/Work/WorkDetailView.swift:122-145`) & `WorkPaletteController.open(.search)` (`swift/LoopflowMac/Work/WorkPalette.swift:184-185`):**
   - Server `workspace::file_owner` (`rust/loopflow-execution/src/ops/workspace.rs:59`) gates `workspace.file.read` and `workspace.files.watch` on the **Workspace's** `work_id`, not the Place's `workID(for: selection)`.
   - In `WorkDetailView.filesMode`: pass `bound: window.store.projection.workID(for: files.place) != nil` instead of `work != nil` (removing the unused `let work = window.store.projection.workID(for: selection)`).
     - Unbound Session in an unbound Workspace → `bound: false` (browse-only).
     - Unbound Session in a bound Workspace → `bound: true` (file open, live watch, and clicked file links work).
     - Bound Session in an unbound Workspace → `bound: false` (avoids immediate `workspace.files.watch` / `workspace.file.read` server refusal).
   - In `WorkPaletteController.open(.search)`:
     ```swift
     let candidate = workWindow.canShowCompanion(.files)
         ? workWindow.companion(for: place).resolve(projection.checkouts(for: place)) : nil
     checkout = candidate.flatMap { projection.workID(for: $0.place) == nil ? nil : $0 }
     ```
     Preserves `WorkPaletteShellTests.unboundWorkspaceOffersNoFileOpenResults` (unbound Workspace has `workID(for: $0.place) == nil`), enables `⌘K` file search for unbound Sessions in bound Workspaces, and suppresses unopenable file hits for bound Sessions in unbound Workspaces.

3. **`WorkSessionPane.chatActions` & `sessionFiles`** (`swift/LoopflowMac/Work/WorkSessionDeckView.swift:709-801`):
   - Replace `let files = work.flatMap(checkoutFiles)` with `let files = sessionFiles`:
     ```swift
     private var sessionFiles: WorkspaceAddress? {
         let choices = window.store.projection.checkouts(for: .session(machineId: address.machine, id: address.id))
             .filter { $0.machine == address.machine }
         return choices.count == 1 ? choices.first : nil
     }
     ```
   - `.file` completion (`workspaceFind`) uses `files` directly (works on both bound and unbound Workspaces).
   - `readPage` and `openPage` require a **bound** Workspace so they never hit `file_owner` or land on a dead Review view:
     ```swift
     let pageFiles = files.flatMap { address in
         window.store.projection.workID(for: address.place).map { (address: address, owner: $0) }
     }
     ```
     `readPage` reads via `pageFiles`; `openPage` navigates to `selection` when `work.map { window.store.projection.includes(page.owner, under: $0) } == true`, and otherwise to `.work(page.owner)`. (On unbound Session pages `model.review` is `nil`, so `ChatPageCard` stays suppressed per `WorkCompanionTests.swift:668`.)

4. **`WorkSessionPane.forkTurn`** (`swift/LoopflowMac/Work/WorkSessionDeckView.swift:783-789`):
   - Gate the action on `forkTurn: remote || key.task == nil ? nil : forkTurn`, because `turn_fork` (`rust/loopflow-execution/src/ops/turn_fork.rs:48`) creates a child Work of the Session's Work and deterministically refuses unbound Sessions (`"Session <id> has no Work to fork from"`).
   - Update `forkTurn(afterOID:)` to:
     ```swift
     private func forkTurn(afterOID: String) async throws -> TurnFork {
         let key = presentation.key
         return try await deck.query.forkTurn(session: key.sessionId, task: key.task,
                                              machine: key.machineId, afterOID: afterOID)
     }
     ```
   - Why `machine: key.machineId` matters (verified against `rust/loopflow/src/server/catalog.rs:291` and `rust/loopflow/src/lf/commands/write.rs:1098,1259`): `session.turn_fork` runs `OnMachineOrWork`. When a local Session is bound to a Work owned by a remote Machine, `key.machineId` is the local Machine ID (`owner != address.machine`). Passing `machine: nil` would trigger `remote_task(work, None)` and forward the fork to the remote owner where the Session does not exist; passing `key.machineId` resolves `explicit_peer(local) == None` and runs locally, matching `switchSession`, `upload`, `sessionTurnDiffs`, and Loopflow Mobile (`SessionTranscriptStream.forkTurn`).

5. **Sibling host check (Loopflow Mobile / iOS):**
   - `swift/LoopflowMobile/SessionTranscriptStream.swift:306` already calls `forkTurn(session: sessionID, task: route.task, machine: route.machine, afterOID: afterOID)`.
   - iOS has no unbound Session pages or `checkouts(for:)` (`TaskWorkspaceView` only opens bound Work). No iOS edits needed.

**Absent / error states:**
- `SessionStatus.workspaceId == nil`, unknown Workspace ID, or Workspace with `endedAt != nil`: `.session` branch returns empty and falls back to `workID(for: place)` (`[]` for unbound Sessions → `"No Workspace yet"`, `files = nil`; bound Work's live checkouts for bound Sessions).
- Cached (offline) Machine report with live Workspace (`endedAt == nil`): matches existing `checkouts(for: .workspace)` and `activeCheckout` behavior (still addressable; reads report offline unavailability).
- Bound Session in an unbound Workspace: Files stays browse-only (`bound: false`), `⌘K` omits file hits, `readPage`/`openPage` stay `nil`, `@file` completion and Shell dock work normally.
- Unbound Session on a bound Workspace page: `Fork` button is hidden (`key.task == nil`); `forkTurn(afterOID:)` itself still routes through `presentation.key` rather than `work`.

## Boundaries & security

- **Latency & scale:** `checkouts(for: .session)` and `workID(for: files.place)` do O(1) dictionary lookups (`sessionIndex.byAddress`, `workspaces`); zero network calls or new subscriptions.
- **Security:** No auth, secrets, outbound data, or untrusted input surfaces change; `lf security-review` is not needed. Fixing `forkTurn` prevents a cross-bound or unbound Session from routing a write through an unintended Work's peer authorization (`require_peer_task`).

## What goes

**Deleted:**
- `WorkSessionPane.checkoutFiles(_:)` (`swift/LoopflowMac/Work/WorkSessionDeckView.swift:795-801`).

**Explicitly excluded (left unchanged):**
- `WorkSessionPane.chatActions` `openChanges` / `readPatch` remain gated on the page's `work` (`workDiff(work: work, …)`); `work.diff` requires a `WorkId`.
- `WorkSessionPane` keeps page-Work `referencePrefixes` and `WorkAgentsDrawer`.

## Passes

1. **Pass 1 (single end-to-end implementation pass):**
   - Update `WorkTreeProjection.checkouts(for:)` in `swift/LoopflowMac/Work/WorkCompanionStore.swift`.
   - Update `WorkDetailView.filesMode` in `swift/LoopflowMac/Work/WorkDetailView.swift` to derive `bound` from `projection.workID(for: files.place) != nil`.
   - Update `WorkPaletteController.open(.search)` in `swift/LoopflowMac/Work/WorkPalette.swift` to gate `checkout` on `projection.workID(for: $0.place) != nil`.
   - Update `WorkSessionPane.chatActions` (replace `checkoutFiles(_:)` with `sessionFiles`, derive `pageFiles` for `readPage`/`openPage` with `.work(owner)` fallback, gate `forkTurn` on `!remote && key.task != nil`) and update `forkTurn(afterOID:)` to use `presentation.key` in `swift/LoopflowMac/Work/WorkSessionDeckView.swift`.
   - Add focused tests (using existing `WorkFixtureTransport` + `RegistryQuery(serve:change:)` — no test-only production parameters):
     - `swift/LoopflowTests/WorkCompanionTests.swift`:
       1. Unbound Session with live unbound `workspaceId` → `checkouts(for: .session(M, id)) == [that Workspace]`, Files mode renders `bound: false` directory tree, and Shell dock (`toggleShell()`) opens in that Workspace.
       2. Same unbound Session after its Workspace has `endedAt != nil` → `[]`.
       3. Unbound Session with live **bound** `workspaceId` → Files mode opens files (`bound: true`) and `⌘K` file search queries that checkout.
       4. Bound Session with live **unbound** `workspaceId` → Files mode stays browse-only (`bound: false`, does not start `observeFiles`), `⌘K` offers no file hits, and `readPage`/`openPage` stay `nil`.
       5. Bound Session with live `workspaceId` among two live checkouts of Work X → narrowed to `[that Workspace]`.
       6. Bound Session with `workspaceId == nil` (or ended `workspaceId`) → falls back to Work X's live checkouts.
     - `swift/LoopflowTests/WorkDesktopTests.swift` (or `WorkCompanionTests.swift`):
       7. Unbound Session on an unbound Session page or unbound Workspace page runs `@file` completion (`workspaceFilesFind`) against its `workspaceId`.
       8. Cross-bound Session on a bound Workspace page emits `ServedWrite.sessionTurnFork(session:afterOID:task:machine:)` with `key.task` and `key.machineId` (not the Workspace's `work`), including a local Session bound to a remotely-owned Work; unbound Session on a bound Workspace page does not offer `Fork`.
       9. Cross-bound Session on its `.session` page (with `workspaceId` owned by another Work) opens a page card target under `.work(owner)` rather than dead-ending in `WorkReviewView`.
   - Run targeted Desktop tests (`WorkCompanionTests`, `WorkDesktopTests`, `WorkShellDockTests`, `WorkPaletteShellTests`, `DesignDisciplineTests`, `DesignRatchetTests`).
   - Run `uv run python scripts/loopflow-dev.py screenshots` (and confirm an unbound Session with a live Workspace renders Files cleanly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, inspecting the PNGs directly).

## Deferred findings

Carried for `ship-review` (separate outcomes outside this PR's Swift-only routing scope):

- **Unbound Workspace file reads & live watch (`workspace::file_owner`):** `rust/loopflow-execution/src/ops/workspace.rs:59` requires `workspace.work_id.is_some()` because `TaskFileSnapshot` and `TaskFilesRevision` carry a required Work ID. Relaxing that needs a wire protocol revision across Rust, Desktop, and Mobile.
- **Workspace-keyed turn diffs (`workspace.diff`):** `work.diff` and `work.changes` require a `WorkId`, so a bound Session running inside an unbound Workspace cannot expand `ChatTurnDiffCard` or open Changes until a `WorkspaceId`-keyed diff endpoint exists.
- **Minor Session-page polish:**
  1. `WorkWindow.openLink` (`WorkWindow.swift:366`) routes clicked `.page(...)` links to `place: canvas`, which falls back to Brief on an unbound Session page even when the enclosing Workspace is bound.
  2. `WorkDetailView.changes` (`WorkDetailView.swift:94`) defaults Machine from `workspace(selection)?.machine` (`nil` on `.session`) instead of `projection.machine(for: selection)`.
  3. `WorkDetailView.brief` (`WorkDetailView.swift:159`) on `.session` does not show or link to the Session's enclosing Workspace (`status.value.workspaceId`).
- **Speculative note:** On a bound Workspace page (`WS.workId == W1`) showing a cross-bound Session (`S.work == W2`), `ChatPageCard` uses `model.review` (`reviewQueues[W2]`) while opening the full page in `WorkReviewView` uses `reviewQueues[W1]`. Not worth changing unless cross-bound Sessions authoring review pages in another Work's checkout becomes a real workflow.

## Visual Intent

No new visual elements or chrome. Existing `LoopflowDesign` surfaces begin populating on unbound Session pages that have a live Workspace.

- **Chrome budget.** Unchanged: one measured `WindowHeader`, at most one `PaneHeader` per pane (`32 pt` Compact / `38 pt` Comfortable), unchanged 2-row resting composer (`72–76 pt`, unmounted under TUI). No chrome added or moved.
- **Hierarchy.** Unchanged: Conversation + Companion split (`>= 840 pt`) with `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY`. On unbound Session pages with a live Workspace, the Files companion pane transitions from the `"No Workspace yet"` `StateView` to the existing directory tree (`WorkFilesView`), and `⌘J` opens the existing `WorkShellDockView` beneath the split.
- **Surfaces and themes.** Reuses existing `Pane`, `PaneHeader`, `WorkFilesView`, `WorkShellDockView`, `MetaLine`, and `StateView` primitives on one stage level with neutral chrome across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect affected PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (including the unbound Session surface with Files populated from `SessionStatus.workspaceId`) before publishing.

## Docs

- `docs/surfaces.md` — updated Desktop Command Palette (`⌘K`), Companion **Files** (`⌥⌘3`), **Workspace Shell** (`⌘J`), inline `lf page` cards, **Fork a turn**, and Chat `@` file completion to document Session checkout routing via `SessionStatus.workspaceId`, Workspace-binding gating for file reads/watches/search, and bound-only local `Fork` routing. No new design questions surfaced.
