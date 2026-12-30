# 03042e — Polish Desktop Session page links, Changes Machine default, and Brief Workspace link

One small PR on the `desktop` flow closing three `.session`-place gaps left by PR #2429 (`a974593255`).

## Outcome & demo

Three user-visible Desktop behaviors on `.session` places:

1. **Page links from a Session open Review instead of falling back to Brief.** Clicking a `.page(...)` link (from Chat's page card, transcript/terminal, or Shell dock) on an unbound Session whose enclosing Workspace belongs to a Work navigates to `.work(owner)` with the `.page(...)` target instead of staying on the unbound Session where `WorkDetailView` drops `.page` to `.brief`. Staying inside a bound Work or parent/repository Review scope preserves `canvas`.
2. **Changes defaults to the Session's Machine.** Opening Changes on a bound `.session` place of a multi-Machine Work defaults to that Session's Machine (matching `.workspace`), while an explicit Machine selection still wins, multi-Machine `.work` still prompts to choose a Machine, and a cross-Machine Session whose Work only has a single checkout elsewhere falls back to that sole checkout rather than stranding on a one-item picker.
3. **Brief shows and links the Session's Workspace.** On a `.session` place, Brief renders the Session's reported Workspace (`status.value.workspaceId`) using `workspaceFacet` right after the `Session` facet, with the branch button linking to `.workspace(machineId:id:)`.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkCompanionTests|WorkReviewTests|DesignDisciplineTests|DesignRatchetTests' < /dev/null
```

Followed by rendered screenshot inspection across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  uv run python scripts/loopflow-dev.py screenshots --skip-build < /dev/null
```

Proves:
- `WorkDesktopNavigationTests`: `window.openLink(.page(...), ...)` on an unbound Session with an owned Workspace navigates `canvas` to `.work(owner)` and target `.page(...)`; a bound Session whose Work includes `owner` keeps `canvas == sessionPlace`; an unbound Session with an unowned or absent Workspace posts `"Review pages require a bound Workspace."` without changing `canvas`, `target`, or `navigationGeneration`; cross-bound Chat `openPage` still navigates to `.work(owner)`.
- `WorkReviewTests`: sibling `.page(...)` links clicked inside repository Review still keep `canvas == .work(repository)` while `.file(...)` links jump to `.work(page.workId)`.
- `WorkCompanionTests`: `ChangesScope` and mounted `WorkDetailView` default a bound `.session` on a multi-Machine Work to the Session's Machine without changing multi-Machine `.work`, and Brief on a `.session` renders the Workspace facet whose branch button navigates to `.workspace(machineId:id:)`.
- `OffscreenSnapshotHarnessTests`: `desktop-work-unbound-session-brief-*.png` shows the Session facet followed by the linked Workspace facet in Dark, Light, and Terracotta.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `WorkWindow.openLink(_:files:)` | **survives** | Canonical Desktop link router; `.page` arm uses `pagePlace(machine:workspace:)` starting from `canvas` and posts a notice instead of navigating when `nil`. |
| `WorkWindow.pagePlace(machine:workspace:)` | **survives** (private helper, optional) | Single rule returning `ViewAddress.Place?`: stays on `canvas` when bound scope includes `owner`, switches to `.work(owner)` when Workspace is bound outside scope, returns `nil` when both `canvas` and Workspace are unbound. |
| `WorkSessionDeckView.chatActions.openPage` inline scope check (`included ? selection : .work(owner)`) | **deleted** | Collapsed into `window.openLink(.page(path: path, fragment: nil), files: .workspace(place: selection, machine: files.machine, workspace: files.workspace))`. |
| `WorkTreeProjection.boundCheckout(_:)` | **survives** | Still gates `readPage`/`openPage` availability, `WorkFilesView`, and `WorkPalette`. |
| `ViewAddress.Place.machineId` | **added** | Computed property returning `machine` for Machine-pinned Places (`.workspace`, `.session`) and `nil` for Machine-spanning Places (`.work`, `.portfolio`), replacing double projection lookups in `WorkDetailView.changes`. |
| `ChangesScope` | **survives** | Gains optional `preferred: String? = nil` (distinct from strict `requested: String?`) so `.workspace` and `.session` default to their Machine when present in `choices` without stranding cross-Machine Sessions. |
| `WorkDetailView.workspaceFacet(_:)` | **survives** | One Workspace presentation shared across `.work`, `.workspace`, and `.session` Brief; link guard widens from `if case .work = selection` to `if selection != .workspace(machineId: report.machine, id: workspace.id)`. |
| `WorkTreeProjection.machine(for:)` | **deferred** (0 callers) | Unused helper whose `.work` arm returns `states[id]?.first?.machine`; intentionally not used by Changes (would override multi-Machine `.work` prompting). |
| `OffscreenSnapshotHarnessTests.Scene.unboundSessionBrief` | **survives** (test scene) | Renders `.session` Brief with a reported Workspace so screenshot inspection covers the new facet alongside existing `.unboundSession` (Files). |

Migration-only pieces: none (no storage, schema, or wire DTO changes).

## Source of truth & affected surfaces

- **Canonical state:** `WorkTreeProjection` (built from `MachineState` reports).
  - Workspace ownership: `projection.workID(for: .workspace(machineId: machine, id: workspace))`.
  - Scope inclusion: `projection.includes(owner, under: bound)`.
  - Session's enclosing Workspace: `report.value.workspaceId` resolved via `projection.workspace(.workspace(machineId: report.machine, id: workspaceId))`.
  - Session's Machine for Changes: `selection.machineId` on `ViewAddress.Place` (returns `machine` for `.workspace` and `.session`, `nil` for `.work` and `.portfolio`).
- **Affected Desktop surfaces (`swift/LoopflowMac/Work/` & `swift/Loopflow/Models/ViewAddress.swift`):**
  1. `WorkWindow.swift` — `openLink` `.page` arm uses `pagePlace(machine:workspace:) -> ViewAddress.Place?` starting from `canvas` (NOT `LinkFiles.workspace.place`). Probe against `WorkReviewView.swift:202` and `WorkReviewTests.swift:658-663` proved `WorkReviewView` passes `place: .work(owner)` specifically so `.file(...)` links jump to the child Work's Files pane, while sibling `.page(...)` links inside repository Review must stay on `canvas` (`.work(repository)`). When `pagePlace` returns `nil` (both `canvas` and the Workspace are unbound), `openLink` posts `Notice("Review pages require a bound Workspace.")` without navigating so Companion stays on Files/Brief.
  2. `WorkSessionDeckView.swift` — `chatActions.openPage` delegates to `window.openLink(.page(path: path, fragment: nil), files: .workspace(place: selection, machine: files.machine, workspace: files.workspace))` (still gated on `pageFiles != nil`, preserving `files` from `checkouts(for:)` for bound Sessions with `workspaceId == nil`). `WorkPage` is only mounted for `window.canvas.selection` (`WorkWindowView.swift:53`), so `canvas == selection`.
  3. `ViewAddress.swift`, `WorkCompanionStore.swift` & `WorkDetailView.swift` (`changes`) — `ViewAddress.Place.machineId` exposes the pinned Machine of `.workspace`/`.session` (`nil` for `.work`/`.portfolio`). `ChangesScope(_:requested:preferred:)` checks `requested` strictly, then `preferred` only if present in `groups`, then sole Machine when `machines.count == 1`. `WorkDetailView.changes` passes `preferred: selection.machineId`.
  4. `WorkDetailView.swift` (`brief`, `workspaceFacet`) — `.session` branch renders `workspaceFacet(workspace)` after `WorkFacet("Session")` and before `bindFacet` when `report.value.workspaceId` resolves in `projection.workspace(...)`. `workspaceFacet` renders the branch as a button whenever `selection != .workspace(machineId: report.machine, id: workspace.id)`. `WorkspaceActionsView` already passes `.workspace(machineId: report.machine, id: workspace.id)` explicitly.
  5. `docs/surfaces.md` — concise update to the Desktop Brief and Changes bullets so docs match behavior (updated in `write-docs`).

## Docs updated

- `docs/surfaces.md` — updated **Brief / Overview (⌥⌘1)** (Session Brief shows its reported Workspace with a clickable branch link) and **Changes (⌥⌘2)** (Changes defaults to the Workspace's or Session's Machine when the Work has a checkout there).
- **Sibling surface check (Mobile & Desktop callers):**
  - **Loopflow Mobile (`swift/LoopflowiOS/`):** No standalone `.session` or `.workspace` canvas pages exist; `WorkPanelsView` always renders within a bound `Work` and routes Review pages via `row?.workspace` and Changes via `workspace?.machineId`. No Mobile changes needed.
  - **Desktop callers of `WorkWindow.openLink`:**
    - `WorkSessionPane.openLink` (Chat links, TUI links): passes `place: selection, machine: address.machine, workspace: presentation.status.value.workspaceId`. Now opens bound Workspace pages on `.work(owner)` from unbound Sessions.
    - `WorkSessionPane.chatActions.openPage` (Chat page card): now routes through `window.openLink` with identical behavior.
    - `WorkShellDockView` (Shell terminal links): passes `place: window.canvas, machine: dock.checkout.machine, workspace: dock.checkout.workspace`. Gains the same `.page` routing.
    - `WorkReviewView` (live Review HTML links): passes `place: .work(owner)` for `.file(...)`; `.page(...)` uses `canvas`, preserving repository/parent Review navigation.
    - `WorkReviewView` (retained/landed links): passes `.landed`; unchanged (`ReviewLanding.filesUnavailable` notice).
- **Absent & error states:**
  - Unreported / unowned Workspace on `.page` link (`workspace == nil` or `owner == nil`): on a bound Place (`workID(for: canvas) != nil`), `pagePlace` returns `canvas` (Review resolves against listed pages or shows its unavailable state); on an unbound Place (`workID(for: canvas) == nil`), `pagePlace` returns `nil` and `openLink` posts `Notice("Review pages require a bound Workspace.")` without navigating or switching Companion away from Files/Brief.
  - Unreported / pruned Workspace on `.session` Brief (`workspaceId == nil` or `projection.workspace(...) == nil`): no Workspace facet and no placeholder copy (Files pane already explains missing Workspaces).
  - Ended-but-still-reported Workspace on `.session` Brief: `workspaceFacet` renders branch/PR/landing, and `WorkspaceActionsView` disables Sync/Publish/Move via `canOperateWorkspace` (`endedAt == nil`).
  - Offline / missing explicit Machine in Changes (`requested` not in `choices`): stays strict (`destination == .chooseMachine`), never silently switches to another Machine's diff.

## Boundaries & security

- Pure in-memory Swift view/navigation logic over existing `WorkTreeProjection` data; zero new RPCs, threads, timers, storage, auth, or outbound data.
- Latency: $O(\text{depth})$ ancestor walk (`includes`) and $O(1)$ dictionary lookups on the main actor; well under the 100 ms interaction budget.
- `lf security-review` is not needed (no auth, secrets, network, shell/command execution, or untrusted input parsing changes; `TerminalHyperlink` validation is untouched).

## What goes

- **Deleted:** the duplicate `let included = work.map { ... }; window.navigate(...)` branch inside `WorkSessionDeckView.swift` (`chatActions.openPage`), replaced by `window.openLink`.
- **Exclusions:** no changes to `WorkFilesView`, `WorkTreeProjection.checkouts(for:)`, `TerminalHyperlink`, Rust/CLI/wire DTOs, or `swift/LoopflowiOS/`.

## Visual Intent

- **Chrome budget:** zero new window chrome, headers, toolbars, or controls. `WindowHeader` and `PaneHeader` remain untouched (1 `PaneHeader` per pane, ≤ 3 trailing controls, 0 added rows).
- **Hierarchy:** on a `.session` Brief, the `Session` facet stays first, the `Workspace` facet follows as a peer `WorkFacet("Workspace")` matching Work Brief, and `Bind` (when local and unbound) stays last. Monotonic `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` are preserved.
- **Surfaces and themes:** strictly reuses existing `WorkFacet`, `SectionHeading`, `workspaceFacet` (`contentStrongFont` branch + `Typography.meta` `chevron.right` in `palette.textTertiary`), `WorkspaceActionsView`, and `Spacing.xl` stack spacing on `.stage`. Healthy stays silent; no placeholder copy when no Workspace is reported; all 24 bundled themes remain compliant.
- **Visual verification:** add `unboundSessionBrief` (`desktop-work-unbound-session-brief`) to `OffscreenSnapshotHarnessTests.swift`, run `uv run python scripts/loopflow-dev.py screenshots --skip-build`, and directly inspect the rendered PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (plus `DesignDisciplineTests` and `DesignRatchetTests`) before publishing.

## Passes

### Pass 1 — Unified `.page` routing (`WorkWindow.pagePlace` + Chat `openPage` collapse)
Riskiest behavior first (Review scope switching across unbound Session, bound Session, cross-bound Session, and repository Review).
- Add `pagePlace(machine:workspace:) -> ViewAddress.Place?` on `WorkWindow` (starting from `canvas`; returning `nil` when both `canvas` and the Workspace are unbound) and wire it into `openLink`'s `.page` case, posting `Notice("Review pages require a bound Workspace.")` when `nil`. Add a brief comment on `LinkFiles` noting that `.file` opens in `place` while `.page` routes from `canvas`.
- Replace `WorkSessionDeckView.chatActions.openPage` inline navigation with `window.openLink(.page(path: path, fragment: nil), files: .workspace(place: selection, machine: files.machine, workspace: files.workspace))`.
- Extend `WorkDesktopNavigationTests` to cover:
  - unbound Session + owned Workspace `.page` link → `canvas == .work(owner)` and target `.page(...)`;
  - bound Session whose Work includes `owner` → stays on `canvas == sessionPlace`;
  - unbound Session (on `.files`) + unowned or absent Workspace → posts `"Review pages require a bound Workspace."` without changing `canvas`, `target`, or `navigationGeneration`.
- Run `WorkDesktopNavigationTests` and `WorkReviewTests` (verifying repository Review sibling `.page` links still stay on `.work(repository)`).

### Pass 2 — Changes Machine default, Brief Workspace facet, snapshot scene, and docs
- Add `var machineId: String?` on `ViewAddress.Place` (in `ViewAddress.swift` or internal extension in `WorkCompanionStore.swift`) and `preferred: String? = nil` to `ChangesScope.init` in `WorkCompanionStore.swift`; pass `preferred: selection.machineId` from `WorkDetailView.changes`.
- Render `workspaceFacet(workspace)` in `WorkDetailView.brief`'s `.session` branch and widen `workspaceFacet`'s branch link condition to `selection != .workspace(machineId: report.machine, id: workspace.id)`.
- Add focused tests in `WorkCompanionTests` for:
  - `ChangesScope` `preferred` selection, explicit `requested` precedence, cross-Machine fallback to sole checkout, and strict missing `requested`;
  - mounted `WorkDetailView` Changes on a bound `.session` of a multi-Machine Work vs `.work` of the same multi-Machine Work;
  - `.session` Brief showing `workspaceFacet`, tapping its branch button to navigate to `.workspace(machineId:id:)`, and omitting the facet when `workspaceId` is nil/unreported.
- Add `unboundSessionBrief` snapshot scene in `OffscreenSnapshotHarnessTests.swift`, update `docs/surfaces.md` (Brief & Changes lines), run `scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkCompanionTests|WorkReviewTests|DesignDisciplineTests|DesignRatchetTests'`, render and inspect screenshots in Dark, Light, and Terracotta.

## Deferred findings

- **Dead `WorkTreeProjection.machine(for:)` (`WorkTreeProjection.swift:1021`):** Zero callers in `swift/`; its `.work` arm returns `states[id]?.first?.machine` (which is wrong for multi-Machine `.work` Changes). Leave `WorkTreeProjection.swift` untouched in `03042e` and evaluate deletion in `ship-review` / separate cleanup.
- **Repeated `workEvidence(report)` on `.session` Brief:** Top evidence line, `Session` facet (`sessionLine`), and `Workspace` facet (`workspaceFacet`) each render the Machine label (`This Mac` 3×), mirroring existing `.workspace` Brief. Inspect rendered `desktop-work-unbound-session-brief-*.png` in Pass 2 before deciding whether to trim the top line rather than adding a flag to `workspaceFacet`.
- **`LinkFiles.workspace(place:...)` naming asymmetry:** `place` is used only by `.file` links while `.page` starts from `canvas` (Review is hierarchical; Files is per-Work/Workspace). Documented via comment in Pass 1; renaming the label across callers/tests can wait unless `LinkFiles` changes again.
- **`WorkSessionPane.openLink` vs. `chatActions.openPage` `workspaceId == nil` boundary:** Intentional that `chatActions.openPage` passes `files` from `checkouts(for:)` while `WorkSessionPane.openLink` stays tied to `presentation.status.value.workspaceId` (`WorkDesktopNavigationTests.swift:472`). Do not collapse `chatActions.openPage` into `self.openLink`.
