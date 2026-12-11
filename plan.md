# Work-window views: Files & Diffs, Review Pages, Run inspection

Status: designed, not yet planned or built. Direction chosen — **hybrid of B (main experience) + A (shells & multi-pane splits on demand)**. Branch is on `c777cc5592` (#2177 merged).

Visions page: `.lf/scratch/explore.html` (source `.lf/scratch/explore.page.html`).

## Chosen Direction (Hybrid B + A)

- **Port first, don't reinvent:** Port the existing functionality from the pre-PR-#2177 Desktop views (file browser/reader, diff review, in-app HTML review page viewer, shell/pane splits — recover reference implementations from git history before `c28fbc61b3` / `58cf00e98b`) onto rev 32 `workspace.*` / `work.{changes,diff}` RPCs, focusing on making the layout and integration cohesive rather than redesigning everything from scratch.
- **Main experience (B):** One companion pane beside the conversation switching cleanly between `Page | Changes | Files | Run | Review Page` — replacing the modal sheets (`WorkCheckoutBrowserView` sheet and `WorkReviewPageSheet`) so diffs and review pages sit beside Chat/TUI without covering the composer.
- **Multi-pane & shells on demand (A):** Keep the ability to add shells and split into multiple panes when desired (Rex-style split flexibility on demand without forcing a heavy 3-pane default layout).
- **Sequencing:** Sync onto `main` after PR #2177 (`5dcdc3`) merges, then run on the `desktop` flow (composing from `swift/Loopflow/Design/` per `DESIGN.md` with rendered Dark/Light/Terracotta screenshot verification).

## Shape

An **additive series**. Increment 1 (the companion pane) is detailed; 2–5 are
intent only. Each is its own PR on the `desktop` flow.

1. **Companion pane** — Page, Changes, Files and review pages share the right
   pane; both sheets die. No wire change.
2. **Shells and splits on demand** — a shell is a pane in the same split tree
   as Sessions.
3. **Reading depth** — file tree, find in files, grep, line notes in Files.
4. **Run view** — the step rail (vision D) as a fifth companion view.
5. **Editing** — `workspace.file.save` behind the old document model.

## The experience (increment 1)

A Work window is the conversation on the left and one companion on the right.
The companion shows one thing at a time. Its header carries the choice:

`Page │ Changes │ Files` and, once opened, one entry per review page
(`ship-review`, `tech-map`), each closable.

- **Page** is today's `WorkDetailView` body, unchanged.
- **Changes** is one scrolling stream of every changed file's diff, the same
  rendering a turn-diff card expands to, with line notes. A turn-diff card
  gains "Open in Changes", which shows that turn's range in the companion;
  a line in the stream's first row says which range is shown and offers
  "Whole branch".
- **Files** is the directory list and a read-only reader. Wider than 560 pt
  they sit side by side; narrower, the list drills into the reader with a
  back row.
- **A review page** is `TaskHTMLView` in the pane. A page card's Open selects
  it. A `Pages` menu in the header lists built `.lf/scratch/*.html`, so TUI
  mode and remote checkouts reach pages without a card.

Nothing covers the composer. Opening a diff or page from Chat leaves focus in
the composer. Leaving a Work and returning restores the view, the scroll
position, and the opened pages.

An agent running `lf page show` produces a card; the companion changes only
when someone clicks (assumed, question 3).

**Demo:** in a Work with a running Session, click a turn-diff card's "Open in
Changes", select two lines, write a note, type a reply in the composer and
send. The note travels with the message; the diff never left the screen. Then
open `ship-review` from its card and answer one of its controls.

## Data structures

```swift
/// What the companion pane shows. One value per Work Page, kept by the deck.
enum WorkCompanionView: Hashable {
    case page
    case changes(WorkChangeRange)
    case files
    case reviewPage(path: String)
}

enum WorkChangeRange: Hashable {
    case branch                                  // work.diff base "parent"
    case turn(before: String, after: String)     // session.turn_diffs oids
}

@MainActor @Observable
final class WorkCompanion {
    private(set) var view: WorkCompanionView = .page
    private(set) var openPages: [String] = []    // insertion order, closable
    private(set) var checkout: WorkCheckoutFiles?  // nil: no live Workspace
    let files: WorkCheckoutBrowser               // listing, paging, preview
    let changes: WorkChangesReading              // ReviewDiff for the range
    func show(_ view: WorkCompanionView)
    func close(page path: String)                // falls back to .page
    func follow(_ checkout: WorkCheckoutFiles?)  // resets readings on change
}
```

`WorkSessionDeckStore` keeps `[WorkPageSelection: WorkCompanion]` beside its
retained `WorkPanes`. `WorkCheckoutBrowser.Tab` and its `.changes` listing
are removed; the browser is Files only. `WorkChangesReading` reads
`work.changes` once, then `work.diff` per file as rows near the viewport
appear, parsed with `ReviewDiff.parse`.

Increment 2 extends the split tree's leaf from a Session address to
`enum WorkPaneContent { case session(Address), shell(WorkShell) }`, pane ID
`shell/<id>`, so one tree holds both. A pinned companion view as a third case
is the route to "diff and page at once"; it is not designed here.

## Key functions

- `WorkCompanionPane(store:selection:companion:…)` replaces `WorkDetailView`
  as the second child of `WorkPage`'s `RatioSplit` and as the full-width view
  when a Work has no Session. It owns the single header strip and switches on
  `companion.view`.
- `WorkDetailView` loses its header and both sheets and becomes the `.page`
  body.
- `ReviewFileView` — `ChatTurnDiffFile` moved out of `ChatTurnDiffCard.swift`
  so the card and the Changes stream draw diffs and notes with one view.
- `SessionChatActions.openPage` and a new `openChanges(before:after:)` call
  `companion.show`. The checkout comes from the rule `checkoutFiles(_:)`
  already applies: the Session's own Workspace when it is the Work's, else
  the first live one reported.
- Opening Changes, Files or a page while the companion is narrower than
  420 pt raises `splitRatio` to give it 420 pt, bounded by the deck's 240 pt
  minimum. It never hides the conversation.

## Constraints

- No protocol change. Everything reads `workspace.files.ls`,
  `workspace.file.read`, `work.changes`, `work.diff`, `session.turn_diffs`.
- Stale answers stay dropped by request identity, as `WorkCheckoutBrowser`
  does now; directory paging survives.
- Notes use the deck's `ReviewComments` for the Work, the instance Chat
  already drains into the next message.
- A remote checkout keeps the `TaskHTMLBridge` local-directory override and
  the `ReviewPageBridge.stamp` check.
- No syntax highlighting: the grammars were removed in #2177 and do not
  return here.
- Compose from `Design/` only: `SegmentedSwitch`, `DropdownMenu`,
  `SidebarRow`, `StateView`, `LoopflowButtonStyle(.quiet)`.

## Visual Intent

- **Chrome budget.** One header strip per pane stays one: the view switch
  takes the companion's strip; the crumb trail moves into the Page body as the
  line above the serif title. Removed: both sheets' title bars and Close
  buttons, the checkout sheet's Refresh row, the Workspace facet's Files and
  Changes buttons. The range line and the Files path line are content rows
  (24 pt), not strips.
- **Hierarchy.** In a one-second squint the conversation dominates and the
  companion reads as its reference. Inside Changes: file title > diff lines >
  counts and notes. The file list recedes to a `12 files` menu below 560 pt.
- **Surfaces and themes.** `paneStage` for the pane; diff tints from
  `successTone.fill` / `failureTone.fill` as the card uses; selected view by
  the switch's 2 pt line; no cards inside the stream; nothing green except
  added lines.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`
  with scenes for Page, Changes (branch and turn), Files (wide and drilled),
  and a review page, inspected in Dark, Light and Terracotta, at the 840 pt
  minimum window and at 1440 pt.

## Verify

Headless: `uv run python scripts/test.py --list`, then the Swift suite it
names. Expected new tests, each failing if the feature breaks:

- `WorkCompanionTests`: a page card's open selects `.reviewPage` and adds it
  to `openPages`; closing the shown page returns to `.page`; a checkout change
  resets readings and drops answers for the old one; a turn range reads
  `work.diff` with that base and head.
- `WorkCheckoutBrowserTests` keeps its paging and stale-answer cases, minus
  the tab cases.
- A note written in the Changes stream is in the next steer body
  (extends `ChatTurnDiffTests`).
- `OffscreenSnapshotHarnessTests` scenes for the screenshots above.

## Delete — do not maintain

- `WorkReviewPageSheet` and `.sheet(item: $reviewPage)` in
  `WorkSessionDeckView.swift`. Survives: the HTML read, the bridge, retry.
- `.sheet(item: $checkoutBrowser)`, its `@State`, and the Files/Changes
  buttons in `WorkDetailView.workspaceFacet`.
- `WorkCheckoutBrowserView`'s sheet frame, header, Close and `dismiss`;
  `patchLines` and `tint`; `WorkCheckoutBrowser.Tab`, `Listing.changes`,
  `Preview.diff`, `Content.diff`. `PatchLineKind` stays: iOS
  `TaskWorkspaceView.swift` still draws patches with it.
- Not to be recovered from history: `PaneContent.browser` and `BrowserTab`,
  `WorkPaneLayout` persistence, `DesktopServer`, `Grammar` and tree-sitter,
  diff tours, hidden patterns, viewed marks, `ReviewStep`, `GraphDiagramView`.

## Slices (increment 1, riskiest first)

1. `ReviewFileView` extraction with the card unchanged on screen.
2. `WorkCompanion` + `WorkCompanionPane` with Page and Changes (branch);
   header switch; crumbs moved. Delete the checkout sheet.
3. Turn range from the card; width rule; notes round trip.
4. Review page view and `Pages` menu. Delete `WorkReviewPageSheet`.
5. Files in the pane (wide and drilled). Screenshots.

## Follow-ups (intent only)

- **Shells and splits.** `lf desktop shell <work> --id <id> --create
  --bootstrap …` and `TerminalIdentity.shell` survived #2177, as did
  `workspace.shell.{start,attach,close}`. "New shell" (pane menu, ⌃`) splits
  below the focused pane; "Split right / below" and move are explicit
  `MultiplexerStore` verbs instead of `reconcile`'s alternating axis. Shell
  IDs persist per Work so a relaunch reattaches; there is no
  `workspace.shell.ls`. Close ends the shell on the Machine that started it.
- **Reading depth.** Port `CheckoutTree` (expand in place), ⌘P over
  `workspace.files.find`, grep over `workspace.files.grep`, line notes in the
  reader, live refresh from `workspace.files.watch`.
- **Run view.** Vision D's rail as `case run`: executed steps scope Changes
  and the conversation. Needs the frozen Flow outline on `Run` for upcoming
  steps, the one wire change in the series.
- **`lf page show` stays in Desktop.** Needs a fact the server does not have
  today: that a Desktop window is showing the caller's Work.
- **Editing.** `workspace.file.save` exists; conflict rules with a running
  turn are undecided (question 2).

## Earlier exploration

Four visions were shown on `.lf/scratch/explore.html`: A everything is a
pane, B one companion pane, C the conversation carries it, D the Run is the
table of contents. B + A was chosen; D returns as the Run view.

## Open

See `.lf/scratch/questions.md`.
