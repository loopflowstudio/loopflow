# Abandon one Work from where you are looking at it (Desktop)

Single-PR, Swift-only change (plus `docs/surfaces.md` and `docs/work.md`). No wire, Rust, `LoopflowDesign`, or SQLite migration changes. Follows up PR #2512 (Task `261ec0`), which added batch Abandon to the sidebar triage bar and introduced `EndWorkSheet`.

## Outcome & demo

From any open, non-repository Work inside a repository on Loopflow Desktop, a person can trigger **Abandon Work…** without entering multi-select mode:

1. **Sidebar row** context menu (`WorkSidebarView.swift`).
2. **All Work / All repositories table row** context menu (`WorkOutlinerTable.swift`).
3. **Command Palette** (`⌘K`) while viewing that Work's page (`WorkPalette.swift`): title **Abandon Work…**, note set to `work.displayName` (tail-truncated, read by VoiceOver as `"Abandon Work…, <name>"`).

All three call the existing `window.triage(.abandon, works: [id])`, opening `EndWorkSheet` naming that one Work (and any open descendants). Nothing is written until the sheet is confirmed; `Return` never confirms; cancelling preserves any marked `sidebarSelection`.

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter 'WorkDesktopNavigationTests|WorkScopeTests|WorkPaletteShellTests|DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/loopflow-dev.py screenshots --themes "Loopflow Dark,Loopflow Light,Terracotta"
```
Passing row-action, scope, palette-shell, and design discipline tests, plus inspected PNGs for `end-work-abandon` and `work-palette-abandon` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

**Interactive demo:**
Run `uv run python scripts/loopflow-dev.py run-debug`, right-click an open Task in the sidebar → **Abandon Work…** → `EndWorkSheet` names that Task → **Abandon Work** → the row leaves the sidebar. Repeat from an **All Work** table row, then from `⌘K` (type `"aban"`, press Return) on a Task page.

## Source of truth & affected surfaces

- `WorkStore.triageAvailability(for:)` checks the revision-fenced ended state, repository ancestry and Machine reachability in one pass. Batch `canApply` also requires a current Run for Pause. Unattend keeps its own rules.
- `WorkWindow.abandonAction(for:)` builds a single `WorkRowAction` for both menus and the palette. Its closure takes the window at invocation and captures the clicked ID. The window still checks eligibility when triage starts.
- `WorkWindow.rowMenu(for:)` returns navigation and optional Abandon sections. The table adds Attend/Unattend before them. The sidebar keeps attendance on its hover bell.
- `WorkPaletteController.Destination.command` accepts the operation to perform after dismissal. This includes shortcuts, Open Repositories and Abandon. Keep the Work name in `PaletteShell.Row.note` for VoiceOver and tail truncation. The fixed-size `detail` would crowd out the action title.
- **Sibling surface parity (Mobile vs Desktop):**
  - Mobile (`swift/LoopflowiOS/WorkPanelsView.swift`) puts `Button("Abandon Work…", role: .destructive)` inside the Work page's `···` menu when `!row.isRepository && !row.ended && feed.pendingChanges.acceptsChanges`, confirming via `.confirmationDialog`.
  - Desktop intentionally differs in three documented ways (recorded in `.lf/scratch/questions.md`): (1) Work-page entry is `⌘K` rather than adding a `···` header button for one item; (2) row context menus use plain ink because AppKit `NSMenu` and SwiftUI `.contextMenu` cannot share a destructive tint cleanly and must match each other; (3) row items show disabled (without tooltip, matching the batch bar) while the Machine is offline or triage is busy, whereas the palette lists only enabled commands (matching `WorkAction.commands`).
- **Absent, stale & error states:**
  - Repository rows, ended rows (including rows in the `pendingEnded` fence), and unbound Workspaces/Sessions: **Abandon Work…** is absent from row menus and palette.
  - Owner Machine not live, `triaging == true`, or `asking != nil`: row menu item is shown disabled; palette omits the command.
  - Menu left open across a fleet/work-list refresh: `triage(.abandon, works: [id])` re-checks `canTriage` and `store.canApply`, so stale triggers no-op safely.
  - Right-clicking one row while other rows are marked in `sidebarSelection`: acts strictly on `[id]`; cancelling keeps `sidebarSelection` intact; confirming removes only `id` from `selectedWorkIDs` (existing `write` behavior).
  - Preview or write failure: existing `Notice` path reports the error and preserves state; no Undo and no Reopen Notice (matching batch Abandon).

## Boundaries & security

- **Performance:** `rowMenu(for:)` walks `ancestors(of:)` on demand when a context menu opens ($O(\text{depth})$, bounded by tree depth); the palette check runs once per `⌘K` open. Zero background polling or extra network calls.
- **Recovery / safety:** `Return` never confirms `EndWorkSheet` for `.abandon`; destructive writes require explicit confirmation click. Revision-fenced `ended(id)` blocks accidental double-abandon before the stream update arrives.
- **Security & privacy:** No auth, secrets, credentials, remote transport, or untrusted-input changes. `lf security-review` is not needed.

## Visual Intent

- **Chrome budget.** Zero chrome added; nothing folded or removed. Adds one item behind a divider to two existing context menus and one searchable command row to `PaletteShell`. `WindowHeader` and `PaneHeader` remain untouched.
- **Hierarchy.** Unchanged at a squint (`Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` unchanged). In row menus, navigation actions come first and **Abandon Work…** sits last behind a divider. In `⌘K`, **Abandon Work…** appends after every other command, so it is never the first row and an immediate Return cannot choose it. How far down it sits depends on how many commands are enabled; the plan promises position, not that it is below the fold. Choosing it only opens `EndWorkSheet`, where Return never confirms.
- **Surfaces and themes.** Reuses native context menus, `PaletteShell.Row` (plain ink, `Typography.meta` `textSecondary` note), and `EndWorkSheet` on `SheetSurface`. No new colors, tokens, badges, or destructive tints in menus.
- **Visual verification.** Native context menus do not render in the offscreen harness and are covered by row-action unit/view tests. Before publishing, capture and directly inspect PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` for:
  - Existing `end-work-abandon` (`EndWorkSheet · Abandon`) — what all three entry points open.
  - New `work-palette-abandon` scene in `OffscreenSnapshotHarnessTests.swift` — Command Palette open on the live Task page with `"abandon"` typed, verifying row alignment, truncation, and contrast.

## Passes

- Pass 1 complete in `b58fa3d160` — sidebar and table menus share the single-row action and revision-aware eligibility. The AppKit menu test chooses Abandon after the row collapses. ViewInspector cannot open the SwiftUI context menu, so the sidebar check invokes the shared action and taps Cancel on the real sheet. Physical right-click remains for interactive review.
- Pass 2 complete in `4fb5fea85d` — ⌘K names the target and opens confirmation. Focused Desktop and design checks passed, including the corrected Cancel test. Inspected all three themes for `work-palette-abandon` and `end-work-abandon` in `.lf/scratch/screenshots/`. The existing edits in `docs/surfaces.md` and `docs/work.md` match.

- Compress complete. Removed the duplicate ancestor walk and command dispatch cases. All 10 selected checks passed in `.lf/scratch/compress-tests.log`.

- Built concept review at `48bcf35bd9`: advance. Concepts match the code; no review targets. Page: `.lf/scratch/concept-review.html`.

## Deferred findings

For `ship-review`. None blocks this Task.

- **Attend/Unattend is still outside the row menu model.** The table builds it by hand; the sidebar offers it only on the hover bell. Folding it in as the first `rowMenu` section would give both surfaces one menu and add Attend to the sidebar's right-click. It needs a `help` string on `WorkRowAction` (the table item carries `attendanceHelp(id)` as a tooltip). Separate Task, about half a day with tests and docs.
- **Disabled Abandon says nothing about why.** `questions.md` item 4 stands, with one correction: Desktop does have per-item reasons (`attendanceHelp(id)` on the table's Attend item, `PageAway.machine` in Review), just none for triage. Once `WorkRowAction` has `help`, a triage reason is a one-line addition; until then it matches the batch bar.
- **Right-click on a marked row acts on that row only** (`questions.md` item 2). Kept: every other item in the same menu (`Open in New Window`, `Scope Window to…`) already acts on the clicked row, and the sheet names what ends. Challenge to revisit if the demo surprises: act on the marked selection and title it "Abandon N Selected…".
- **The page stays on an abandoned Work** (`questions.md` item 5). Same as Review's single-Work Complete today. Observe in the demo before changing navigation.
- **`triageAvailability` changes batch triage at the fence.** A Work reopened but not yet streamed becomes eligible; one abandoned but not yet streamed becomes ineligible. Both are more correct than `work.ended == nil`, and the fenced test in Pass 1 covers the second.
- **Review hides Complete where the row menu greys Abandon.** `WorkReviewView.complete` returns no button when triage cannot run now. Different controls, and ⌘K follows the same hide rule. Align only if a triage reason sentence arrives.
