# Work-window views: Files & Diffs, Review Pages, Run inspection

Status: planned for **Increment 1 (Companion pane)** on the `desktop` flow;
plan-stage concept review applied (`.lf/scratch/concept-review.html`).
Settled direction: **Hybrid B + A** — one companion pane beside the conversation
(`Page | Changes | Files` + one closable review-page segment), with shells & multi-pane
splits on demand as Increment 2. Branch is on `c777cc5592` (#2177 merged).
Visions page: `.lf/scratch/explore.html` (source `.lf/scratch/explore.page.html`).

## Outcome & demo

A Work window keeps the conversation on the left and one companion pane on the
right (`WorkCompanionPane`), replacing both modal sheets (`WorkCheckoutBrowserView`
sheet and `WorkReviewPageSheet`). The companion switches between `Page`,
`Changes` (whole branch or a single turn's snapshot range, with inline line notes
sharing `ReviewFileView` with Chat turn-diff cards), `Files` (read-only directory
list + reader, side-by-side ≥ 560 pt and drilled < 560 pt), and in-app HTML
review pages (`TaskHTMLView` + a `Review pages` menu listing `.lf/scratch/*.html`;
the page showing is one closable segment that closes back to the previous view).
Nothing covers the composer, opening a diff or page from Chat leaves keyboard
focus in the composer, and leaving a Work and returning restores the companion's
layout, view, scroll positions, and split width.

**Interactive demo:** in a Work with a running Chat Session, click a turn-diff
card's **Open in Changes**; the companion opens to that turn's diff (widening to
≥ 420 pt if space allows) while focus stays in the composer. Shift-click two
lines, pin a note, type a reply in the composer, and send — the note travels
with the message and the diff stays visible. Click **Whole branch** to inspect
the full branch diff, then open `ship-review` from its Chat card (or the header
**Review pages** menu) and answer one of its controls.

**Headless acceptance check:**
```bash
uv run python scripts/test.py swift
uv run python scripts/loopflow-dev.py screenshots
```
Passes `WorkCompanionTests`, `WorkCheckoutBrowserTests`, `ChatTurnDiffTests`,
`WorkDesktopTests`, `DesignDisciplineTests`, `WorkPaletteTests`,
`check_swift_multiplatform_boundaries.py`, and `OffscreenSnapshotHarnessTests`,
and writes Dark, Light, and Terracotta screenshots for Page, Changes (branch +
turn), Files (wide + drilled), and Review Page at 840 pt and 1440 pt.

## Source of truth & affected surfaces

No protocol or Rust changes. All reads use existing rev 32 RPCs routed to the
Work's checkout Machine:

| Capability | Canonical RPC / Store | Consumers | Absent / error behavior |
| --- | --- | --- | --- |
| Live checkout identity | `WorkTreeProjection.checkout(for: WorkPageSelection) -> WorkCheckout?` — the only resolver. Workspace page: that Workspace when live and bound. Work page: the live Workspace on `work.owner?.machineId`, else the first live one reported in `states[work]`. Session page: its Work's checkout by the Work rule. Never reads pane focus. | `WorkPage` → `WorkCompanion.follow(_:)`; `WorkSessionPane.chatActions` (`readPage`, `openPage`, `readPatch`, `openChanges`, file completions) | `nil` on Areas, Repositories, unstarted Works, ended Workspaces, or unbound Workspaces (`workspace::task_of` requires `workId != nil`). Header omits view switch and `Review pages`; if a previously live checkout disappears, `WorkCompanion` resets readings and returns to `.page`. |
| Branch & turn change lists | `work.changes(work:base:head:machine:)` (`base: "parent", head: nil` for branch; `base: before, head: after` for turn — verified: `turn_snapshots` publishes `commit-tree` 40-char commit SHAs accepted by `resolve_file_base`) | `WorkChangesReading` | Empty list → `StateView("No changes", …)` (or `"No changes in this turn"` with **Whole branch** button). Machine/RPC error → `StateView("Changes unavailable", sentence:)` with **Retry**; never treated as empty. |
| Per-file diffs | `work.diff(work:path:base:head:machine:)` parsed with `ReviewDiff.parse` off main actor | `WorkChangesReading` (lazy per file), `ChatTurnDiffCard` (existing whole-turn read) | Binary → `"Binary file"`. Pure rename/empty → `"Renamed from …"` / `"No text changes"`. Truncated (> 1 MB server cap) → warning banner + parsed lines. Single-file failure → inline error + **Retry** in that file's section without breaking sibling files. For branch diffs `TaskDiffSnapshot.headCommit` is `nil` (`patch_snapshot`) because the head is the working tree; `ReviewFileView` then selects new-side and context lines with `ReviewSelection.Source.file(draft: false)` ("working file") and removed lines with `.diff(side: .old, revision: baseCommit)`. No sentinel revision string. |
| Directory listing & file read | `workspace.files.ls` (cursor-paged) & `workspace.file.read` | `WorkCheckoutBrowser` → `WorkFilesView` | Empty folder → `StateView("This folder is empty")`. Empty text file → `StateView("This file is empty")`. Non-text/oversize/missing → `StateView(file.state.title)`. Page error → inline error + **Retry page**. Stale replies dropped by `(checkout, directory/path, revision)` identity. |
| Review page discovery & HTML | `workspace.files.find(workspace:machine:query:nil, limit:0)` (`TaskFileInventory.scratch` filtered to `.html`, excluding `.page.html` — verified: returns `paths: []` and `scratch: []` cleanly when `.lf/scratch/` does not exist) + `workspace.file.read` | `WorkCompanion.availablePages` (`Review pages` menu), `WorkReviewPageView` (`TaskHTMLView`) | No built `.html` pages → `Review pages` menu omitted. Read failure or non-text HTML → `StateView("Review page unavailable", sentence:)` with **Retry** and **Close**. |
| Line & page notes | `WorkSessionDeckStore.reviewComments(for: work)` (`ReviewComments`) + `SessionChatModel.sentLineNotes` | `ReviewFileView` (in `ChatTurnDiffCard` and `WorkChangesView`), `ChatPageCard`, `TaskHTMLBridge`, `ChatComposerView` | Notes pinned in Changes or selected in a Review Page immediately populate the Chat composer annex and drain into the next steer; `sentLineNotes` from the Work's Chat panes render `"Sent HH:MM"` receipts inline in Changes. Notes belong to the Work, not a Session: whichever of the Work's Chat composers sends next carries them. When no Chat pane of the Work owns a composer (`sessions.isEmpty` or ended headless), `canNote` is `false`. |

### Core types & layout wiring

```swift
/// Identity of the checkout a Work window reads. Replaces `WorkCheckoutFiles`.
/// Branch, path, repository and remoteness are read from the projection when drawn.
struct WorkCheckout: Hashable {
    let machine: String
    let workspace: WorkspaceId
    let work: WorkId
}

enum WorkChangeRange: Hashable {
    case branch                                  // work.changes/work.diff base: "parent", head: nil
    case turn(before: String, after: String)     // session.turn_diffs commit OIDs
}

enum WorkCompanionView: Hashable {
    case page
    case changes(WorkChangeRange)
    case files
    case reviewPage(path: String)
}
```

- **`WorkCompanion`** (`@MainActor @Observable`, retained in
  `WorkSessionDeckStore` as `[WorkPageSelection: WorkCompanion]`): the one owner
  of how the right side of a Work window is arranged. Owns `layout: WorkPageLayout`
  and `splitRatio: Double = 0.62` (both moved out of `WorkPage`'s `@State`),
  `view`, `previous: WorkCompanionView` (what a closed review page returns to),
  `availablePages: [String]`, `checkout: WorkCheckout?`, `files: WorkCheckoutBrowser`,
  `changes: WorkChangesReading`, and a cache of `pageHTML: [String: String]` and
  scroll offsets for Changes, Files, and each review page. Page-view scroll stays
  with `WorkVisitLog` (`workVisitScroll`), which already saves it and drives
  Back/Forward. There is no open/closed page list: the built files are the list.
  - `show(_ view:)` records the current non-review view in `previous`, updates
    `view`, and updates `changes.range` for `.changes`.
  - `closePage()` returns to `previous`; cached HTML and scroll for the path stay.
  - `follow(_ checkout:)` is a no-op when equal; on change it resets `files`,
    `changes`, `availablePages`, and the page cache, and falls back to `.page` if
    `checkout == nil`.
- **`ReviewFileView`** (`public struct` in `swift/Loopflow/Views/ReviewFileView.swift`,
  multiplatform-clean — no `AppKit` import): extracted from `ChatTurnDiffFile`
  with `showsHeader: Bool = true` so `ChatTurnDiffCard` stays unchanged while
  `WorkChangesView` draws its own file header (path, rename origin, `+N −M`
  counts) and body. `after: String?` keeps its meaning: `nil` is the working
  file, and new-side lines then select with `.file(draft: false)`;
  `ReviewSelection.numbered(in:)` returns new-side lines for a file source so
  the note keeps its anchor text. `WorkCompanionPane` sets
  `.environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })`
  so Shift-click range selection works in Changes as well as Chat.
- **`WorkCompanionPane`** replaces `WorkDetailView` as the second child of
  `WorkPage`'s `RatioSplit` and as the full-width view when `sessions.isEmpty`
  or `layout == .page`. It owns the single header strip:
  - Leading (only when `companion.checkout != nil`): `ViewThatFits(in: .horizontal)`
    degrading cleanly without clipping:
    1. `SegmentedSwitch` (`Page | Changes | Files`, plus one closable segment named for the review page while `view` is `.reviewPage`) + `Review pages ▾` `DropdownMenu` (when `!availablePages.isEmpty`).
    2. `DropdownMenu(currentViewTitle)` (at narrow resting widths 240–340 pt) with Page, Changes, Files, and review pages.
  - Trailing (`layoutPriority(1)`): `Attend / Unattend`, `WorkMemoryButton`, and
    `⋯` (`WorkPageLayoutPicker` when `layout != nil`).
- **`WorkPage`** wiring:
  - `SessionChatActions` gains `openChanges: ((_ before: String, _ after: String) -> Void)? = nil`
    (default `nil` so iOS and existing tests are untouched). `ChatTurnDiffCard`
    renders a quiet **Open in Changes** button on its collapsed/expanded header
    row when `openChanges != nil` and `missedReason == nil`.
  - `SessionChatActions.openChanges` is non-nil exactly when `readPatch` is
    (the Session shares the Work's checkout), and both use
    `projection.checkout(for:)`, so a card never opens a turn or page on a
    different checkout than it previewed.
  - Opening `.changes`, `.files`, or `.reviewPage` sets `companion.layout = .both` if
    it was `.session`, and if the companion's width in `RatioSplit` (measured
    via `onGeometryChange` on the split container) is `< 420 pt`, lowers
    `companion.splitRatio` to give 420 pt clamped by
    `SplitSizing(extent: splitWidth, firstMinimum: 240, secondMinimum: 240)`.
  - Opening from Chat (`openPage`, `openChanges`) does **not** set
    `stageFocus = .detail` and never moves AppKit first responder away from the
    composer.

## Boundaries & security

- **Latency & scale:**
  - `WorkChangesReading` fetches `work.changes` once per `(checkout, range, revision)`
    (counts + paths only) and fetches `work.diff(path:)` lazily as `LazyVStack`
    file sections mount, parsing via `Task.detached { ReviewDiff.parse(...) }`.
    Per-file diff rendering keeps `rowLimit = 200` with **Show more lines**;
    server caps each patch at `MAX_FILE_BYTES = 1 MB`.
  - `WorkCheckoutBrowser` preserves cursor paging (`workspace.files.ls`) and
    deduplication across pages.
  - `availablePages` uses `workspace.files.find(query: nil, limit: 0)` backed by
    the server's `observe::checkout_files` cache (zero repo-path payload).
  - Wide/narrow breakpoints (`560 pt` for Changes file rail and Files split vs
    drill-down) use `GeometryReader` so first-frame layout and offscreen
    snapshot renders get exact width without a one-frame flash.
- **Recovery & stale reads:**
  - Every async read (`WorkCheckoutBrowser`, `WorkChangesReading`, review page
    HTML read, `availablePages` read) captures `(checkout, target, revision)`
    and discards late or cancelled responses after any checkout/range/reload
    change.
- **Security & privacy:**
  - No protocol, auth, credential forwarding, telemetry, or install/release
    changes; `lf security-review` is not required for Increment 1.
  - `TaskHTMLView` keeps its existing offline `ReviewPageRules` network block,
    external-link browser handoff, and `keepEmbeddedPageFocusLocal()` script.
  - `TaskHTMLBridge` is attached only when the HTML contains
    `ReviewPageBridge.stamp`, preserves `localDirectoryOverride` for remote
    checkouts, ignores non-main-frame messages, and requires `NSAlert`
    confirmation (`confirmOperation`) before sending any operation to
    `ServerClient`.
  - **WebPage bridge isolation invariant:** `TaskHTMLView` registers its
    `WKScriptMessageHandlerWithReply` once when creating `WebPage`. Every
    mounted review page therefore carries `.id(ReviewPageIdentity(checkout: checkout, path: path))`
    so switching pages never reuses a prior page's `TaskHTMLBridge(path:)`.

## Visual Intent

- **Chrome budget.** One header strip per pane stays one (`32 pt` Compact /
  `38 pt` Comfortable): `WorkCompanionPane` owns the companion's strip with the
  adaptive view switch and Work actions; the crumb trail moves into
  `WorkDetailView`'s body above the serif title. Removed: both sheets' title
  bars and Close buttons, the checkout sheet's Refresh row, and the Workspace
  facet's Files/Changes buttons. The Changes range/files line and the Files
  path/back line are 24 pt content rows, never second header strips.
- **Hierarchy.** In a one-second squint the conversation dominates and the
  companion reads as its reference. Inside Changes: file title (`Typography.textStrong`)
  > diff lines (`Typography.mono`) > counts and notes (`Typography.meta`). Below
  560 pt the file list collapses to a `N files` `DropdownMenu` in the range row;
  below 560 pt Files drills from directory list into reader with a back row.
- **Surfaces and themes.** `paneStage(focused:)` for the companion pane;
  `palette.desk` for the wide Files/Changes side rail; diff tints from
  `palette.successTone.fill` / `palette.failureTone.fill` (identical to
  `ChatTurnDiffCard`); selected view by `SegmentedSwitch`'s 2 pt
  `selectionEdge` line; the review-page segment is a `SegmentedSwitch` item with
  a close affordance; no cards inside the diff stream; nothing green except
  added lines. Compose strictly from `swift/Loopflow/Design/` primitives
  (`SegmentedSwitch`, `DropdownMenu`, `SidebarRow`,
  `SectionHeading`, `StateView`, `LoopflowButtonStyle`).
- **Visual verification.** Render real screenshots via
  `uv run python scripts/loopflow-dev.py screenshots` with scenes in
  `OffscreenSnapshotHarnessTests` for Page, Changes (branch with pinned note and
  turn range), Files (wide and drilled), and Review Page, inspected directly in
  `Loopflow Dark`, `Loopflow Light`, and `Terracotta` at `840×720` (minimum
  window) and `1440×900`.

## What goes

Delete in the same change — do not maintain:

- `WorkCheckoutFiles`, `WorkSessionPane.checkoutFiles(_:)`, and
  `WorkReviewPageSheet.Page` (all replaced by `WorkCheckout` +
  `WorkTreeProjection.checkout(for:)`); `WorkPage`'s `@State` `layout` and
  `splitRatio` (moved to `WorkCompanion`).
- `WorkReviewPageSheet`, `@State private var reviewPage`, and
  `.sheet(item: $reviewPage)` in `swift/LoopflowMac/Work/WorkSessionDeckView.swift`.
  (Survives: HTML read via `workspace.file.read`, `TaskHTMLBridge` with stamp
  check & remote `localDirectoryOverride`, Retry.)
- `WorkDetailView`'s header bar, `@State private var checkoutBrowser`,
  `.sheet(item: $checkoutBrowser)`, and the Files/Changes buttons in
  `WorkDetailView.workspaceFacet` in `swift/LoopflowMac/Work/WorkDetailView.swift`.
- `WorkCheckoutBrowser.Tab`, `Listing`, `Preview`, `Content`, `select(tab:)`,
  and diff-reading code in `swift/LoopflowMac/Work/WorkCheckoutBrowser.swift`.
- `WorkCheckoutBrowserView`'s sheet frame, sheet header, Close/Refresh buttons,
  `dismiss`, `changeRows`, `patchLines`, and `tint` in
  `swift/LoopflowMac/Work/WorkCheckoutBrowserView.swift` (reshaped into
  `WorkFilesView`). Keep `PatchLineKind` in `swift/Loopflow/Models/TaskWorkspace.swift`
  (still used by iOS `TaskWorkspaceView.swift`).
- Sheet snapshot scenes (`checkout-files`, `checkout-changes`) in
  `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` and tab-switching
  tests in `swift/LoopflowTests/WorkCheckoutBrowserTests.swift` (replaced by
  companion scenes and `WorkCompanionTests`).

**Exclusions (not in this PR; follow-up increments on `desktop`):**

- Increment 2: Shells & multi-pane splits (`WorkPaneContent`, `shell/<id>`,
  explicit split/move verbs in `MultiplexerStore`).
- Increment 3: Reading depth (`CheckoutTree`, ⌘P `workspace.files.find`, grep,
  line notes in Files, `workspace.files.watch` live refresh).
- Increment 4: Run view (`case run` step rail + frozen Flow outline wire change).
- Increment 5: Editing (`workspace.file.save` + conflict rules).
- Never recovered from pre-#2177 history: `PaneContent.browser`, `BrowserTab`,
  `WorkPaneLayout` persistence, `DesktopServer`, `Grammar`/tree-sitter, diff
  tours, hidden patterns, viewed marks, `ReviewStep`, `GraphDiagramView`.

## Passes (Increment 1, riskiest first)

1. **`ReviewFileView` extraction + `WorkCompanion` / `WorkChangesReading` model & tests**
   - Extract `ChatTurnDiffFile` from `ChatTurnDiffCard.swift` into `public struct ReviewFileView`
     in `swift/Loopflow/Views/ReviewFileView.swift` (multiplatform-clean, `showsHeader: Bool = true`);
     keep `ChatTurnDiffCard` unchanged visually.
   - Add `WorkCheckout` (replacing `WorkCheckoutFiles` at every use) and
     `WorkTreeProjection.checkout(for:)`; point `WorkSessionPane.chatActions` at it
     and delete `checkoutFiles(_:)`.
   - Add `WorkChangeRange`, `WorkCompanionView`, `WorkChangesReading` (calling
     `work.changes` + lazy per-file `work.diff` parsed off main actor), and
     `WorkCompanion` in `swift/LoopflowMac/Work/WorkCompanion.swift`. Teach
     `ReviewFileView` and `ReviewSelection.numbered(in:)` the working-file source.
   - Slim `WorkCheckoutBrowser` to Files-only with `follow(_ checkout:)` and
     request-identity stale dropping.
   - Add `WorkCompanionTests` (checkout resolution per selection kind and its
     independence from pane focus, checkout switch drops stale replies, branch &
     turn diff reads, branch-diff note sent as `(working file)` with anchor text,
     review page close returns to the previous view, `.page.html` filtering) and update `WorkCheckoutBrowserTests`.
2. **`WorkCompanionPane` (Page + Changes), Chat turn-diff handoff, width rule, and note round-trip**
   - Retain `[WorkPageSelection: WorkCompanion]` in `WorkSessionDeckStore`; move
     `layout` and `splitRatio` from `WorkPage` `@State` into it.
   - Build `WorkCompanionPane` (single adaptive header strip, `Attend`/`Unattend`,
     `WorkMemoryButton`, layout menu, `extendsDiffSelection` environment) and
     `WorkChangesView` (wide ≥ 560 pt file rail + stream; narrow < 560 pt
     `N files ▾` menu in 24 pt range row; turn range banner with **Whole branch**).
   - Strip `WorkDetailView`'s header, checkout sheet, and Workspace facet
     Files/Changes buttons; move the crumb trail into `WorkDetailView`'s body
     above the serif title.
   - Wire `WorkPage` to resolve `WorkCheckout`, widen `splitRatio` to ≥ 420 pt
     (clamped by 240 pt conversation minimum) on non-Page open without moving
     focus from the composer, pass `sentLineNotes` into Changes, and add
     `SessionChatActions.openChanges` → **Open in Changes** on `ChatTurnDiffCard`.
   - Update `WorkDesktopTests` for `WorkCompanionPane` header buttons + moved
     crumbs, and extend `ChatTurnDiffTests` for branch/turn note steer delivery.
3. **In-app Review Pages & `Review pages` menu; delete `WorkReviewPageSheet`**
   - Add `WorkReviewPageView` in `WorkCompanionPane` with `.id(ReviewPageIdentity)`
     bridge isolation, `ReviewPageBridge.stamp` check, remote `localDirectoryOverride`,
     deep-link handoff, and HTML/scroll-offset caching on `WorkCompanion` (adding
     `initialOffset` + `onScrollOffsetChange` to `TaskHTMLView`).
   - Populate `availablePages` via `workspace.files.find(query: nil, limit: 0)`
     (filtered to `.html`, excluding `.page.html`); wire the header
     `Review pages` menu and the one closable page segment.
   - Route `SessionChatActions.openPage` to `companion.show(.reviewPage(path:))`
     + width rule (keeping composer focused); delete `WorkReviewPageSheet` and
     `.sheet(item: $reviewPage)`.
4. **`WorkFilesView` in the companion pane + offscreen visual verification**
   - Reshape `WorkCheckoutBrowserView` into `WorkFilesView` (remove sheet frame,
     header, Close/Refresh, `dismiss`, `patchLines`, `tint`); use `GeometryReader`
     at 560 pt for side-by-side vs drilled layout with a 24 pt back row.
   - Replace sheet scenes in `OffscreenSnapshotHarnessTests` with `WorkWindowView`
     companion scenes (Page, Changes branch + turn, Files wide + drilled, Review
     Page) at `840×720` and `1440×900`.
   - Run `uv run python scripts/test.py swift` and
     `uv run python scripts/loopflow-dev.py screenshots`; inspect every affected
     PNG across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Review targets

From the plan-stage concept review (`.lf/scratch/concept-review.html`). Each is
checkable in the built diff.

1. One checkout type and one resolver: `WorkCheckoutFiles`,
   `WorkSessionPane.checkoutFiles`, and `WorkReviewPageSheet.Page` are gone;
   `grep -rn "WorkCheckoutFiles" swift` is empty; Chat actions and the companion
   both call `WorkTreeProjection.checkout(for:)`; a test shows focusing another
   Chat pane does not change the companion's checkout.
2. No sentinel revision: `grep -rn '"working tree"' swift` is empty; a note on a
   branch diff's added line reaches the composer as `` `path:Ln` (working file) ``
   with non-empty anchor text.
3. No open-page list: `WorkCompanion` has no `openPages`; closing a review page
   returns to the view shown before it, not always to Page.
4. One arrangement owner: `WorkPage` holds no `@State` `layout` or `splitRatio`;
   leaving a Work with the companion hidden and returning keeps it hidden.

## Deferred findings

- "Page" names four things in the header (Work Page, layout option, companion
  segment, review pages). Increment 1 titles the menu `Review pages` and leaves
  the layout labels; see questions 11–13.
- `Task*` DTO and view names (`TaskDiffSnapshot`, `TaskChangesSnapshot`,
  `TaskFileInventory`, `TaskHTMLView`, wire `task_id` / `issue_identifier`)
  under `work.*` / `workspace.*` operations: a wire rename, separate outcome.
- Scratch files are listed by three wire fields (`TaskFileInventory.scratch`,
  `TaskChangesSnapshot.scratch`, `workspace.files.ls`); the companion reads the
  first via `find(limit: 0)`.
- `WorkTreeProjection.machine(for:)` and `checkpoint(for:)` also choose "the
  first Machine reporting"; same family as target 1, outside this area.

## Follow-ups (intent only)

- **Shells and splits (Increment 2).** `lf desktop shell <work> --id <id> --create
  --bootstrap …`, `TerminalIdentity.shell`, and `workspace.shell.{start,attach,close}`
  survived #2177. Extend the conversation split tree's leaf to
  `enum WorkPaneContent { case session(Address), shell(WorkShell) }` (`shell/<id>`),
  with explicit `MultiplexerStore` split/move verbs and per-Work shell ID
  persistence.
- **Reading depth (Increment 3).** Port `CheckoutTree` (expand in place), ⌘P
  over `workspace.files.find`, grep over `workspace.files.grep`, line notes in
  Files, and live refresh from `workspace.files.watch`.
- **Run view (Increment 4).** Vision D's step rail as `case run` scoping Changes
  and conversation; requires the frozen Flow outline on `Run` (the one wire
  change in the series).
- **`lf page show` in Desktop.** Needs server awareness that a Desktop window is
  showing the caller's Work.
- **Editing (Increment 5).** `workspace.file.save` exists; conflict rules with a
  running turn remain open (see `.lf/scratch/questions.md`).

## Docs

Updated before implementation:

- `docs/surfaces.md` — updated **Review pages**, the **Loopflow Desktop** layout
  diagram and companion pane section (**Page**, **Changes**, **Files**, and
  **Review pages**), and **Checkpoints, review cards, and turn diffs**
  (**Open full page** in the companion pane, **Open in Changes** on turn-diff
  cards).

**Open question exposed by writing docs:**

- **Reloading stale Changes, Files, and Review pages in Increment 1:** the old
  checkout sheet's **Refresh** button is removed, `WorkCompanion` retains its
  readings and `pageHTML` cache across turns and Work switches, and live
  `workspace.files.watch` refresh waits for Increment 3. After an agent edits
  files or runs `lf page build` to create or rebuild a review page, how should
  someone see the new state in Increment 1—an inline **Refresh** control in the
  24 pt range/path row (plus re-reading on `Review pages` menu open / rebuilt
  page), automatic refresh when a new turn diff lands, or both?
