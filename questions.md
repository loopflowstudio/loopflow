# Questions

Asked on `.lf/scratch/explore.html`. Each has an assumed answer that the build
uses unless someone says otherwise.

1. Direction: answered. Hybrid B + A (see plan).
2. Should the Files reader edit code? Assumed: read-only; a line note goes to
   the agent. Editing needs write operations for remote checkouts, conflict
   rules with a running agent's turn, and highlighting after the grammars were
   removed.
3. An agent runs `lf page open` while a diff is open in that Work. Assumed: a
   card in Chat only; the companion changes when clicked.
4. Where does a note on a diff line go? Assumed: with the next message to the
   Session, as page notes do today.
5. Anything from the old three-pane repository window to keep (file outline,
   jump to symbol, find in files, ordered review stream, Markdown redline)?
   Assumed: none in slice 1.

## Raised by the design

6. Run is named in the chosen direction's switch (`Page | Changes | Files |
   Run | Review Page`). Assumed: Run stays a facet of Page until the Run view
   increment, since a Run entry today would only move that facet.
7. The crumb trail moves from the companion's header into the Page body to
   make room for the view switch. Assumed yes; the alternative is a second
   strip, which the chrome budget rules out.
8. "Split into multiple panes on demand": assumed to mean shells and Sessions
   arranged freely in the conversation side's split tree, with the companion
   staying one pane. Showing a diff and a review page at once (a pinned view
   as its own pane) is left undesigned.
9. Shells need a Work with a started Workspace (`lf desktop shell` refuses
   otherwise). Assumed: no shells on unbound Workspace or Session pages.
10. Placement: the Task sits under LOO-1270 in the `flow` Wave; the follow-up
    increments are not filed and their placement is open.

## Raised by the concept review

11. The layout menu's `Page` option shows the whole companion, which may be a
    diff or a file. Assumed: labels stay `Page + Session / Session / Page` in
    Increment 1. Alternatives: `Both / Conversation / Companion`, or one toggle.
12. The review-page menu sits beside a segment called `Page`. Assumed: titled
    `Review pages`, not `Pages`.
13. Several review pages opened in one Work. Assumed: one closable segment for
    the page showing, the rest in the menu; closing returns to the previous
    view. Alternative: a closable chip per opened page.
14. Renaming `Task*` DTOs and wire fields (`task_id`, `issue_identifier`) to
    Work is a protocol revision. Not assumed; needs a decision before anyone
    starts it.

## Raised by the built concept review

15. A note pinned on a branch diff's working file keeps its line number after
    the agent edits the file. Assumed for Increment 1: left as built.
    Recommended: follow the note's text using the existing
    `ReviewComments.reconcile`, and send "lines since changed" when the text is
    gone. Alternative: keep the number and delete the unused re-anchoring code.
    Questions 12 and 13 are built as assumed.

## Assumptions taken

- The branch was not actually on `c777cc5592` when design started; it was
  fast-forwarded (no local commits) before reading the code.
- Branch diffs return `headCommit == nil` from `work.diff` because the head is
  the working tree; new-side and context lines take notes as
  `ReviewSelection.Source.file(draft: false)` ("working file"), while turn diffs
  keep `snapshot.headCommit` so notes match `ChatTurnDiffCard`.
- A Work's checkout is its live Workspace on the Machine the Work runs on. On
  this Machine no Work reports two live Workspaces (`lf machine state --json`),
  so the tie-break between Machines is untested against a real case.
- The header `Review pages` menu discovers built `.lf/scratch/*.html` files (excluding
  `.page.html`) via `workspace.files.find(query: nil, limit: 0)`, which reads
  the server's cached `TaskFileInventory.scratch` without walking repo paths over
  the wire or failing when `.lf/scratch/` does not exist yet.
- Below ~340 pt companion width (e.g. a resting 240 pt companion on an 840 pt
  window with sidebar open), the companion header's view switch and `Review pages` menu
  collapse via `ViewThatFits(in: .horizontal)` into a single `DropdownMenu` so
  `Attend`, `Memory`, and `⋯` never clip.
- When a Work has no live Workspace (`checkout == nil`, e.g. Areas, Repositories,
  unstarted Works, or unbound Workspaces), the companion header omits the view
  switch and `Review pages` menu while still keeping the crumb trail in the Page body
  for uniform vertical rhythm.

- Changes and Files will keep a quiet **Refresh** control in their content rows.
  An explicit page open will read the current HTML, and opening **Review pages**
  will refresh discovery. Turn-driven refresh can wait for live watch support.
- The existing Workspace file RPCs validate a Workspace ID, then resolve the
  Work's local checkout. The diff RPCs take Work and Machine directly. The
  normal placement path binds the Work to its repository and SQLite permits one
  live Workspace per Work and repository on a Machine. Exact addressing across
  multiple local repositories would require server support.
- Returning to Changes from Page restores the selected comparison. Use
  **Whole branch** to leave a turn comparison. An explicit pane layout also
  takes precedence over restoring focus to a pane that layout hides.
- **Whole file** opens the path in the current checkout, including from a turn
  diff. Its tooltip names that source, and the reader reports a missing file
  when the path has since moved or been removed. Historical source browsing
  would need its own navigation semantics.
- The Review pages picker is available for every live checkout. Its popover
  refreshes discovery on open, including when the last inventory was empty.
  Narrow panes keep the review page's Close button beside the view picker.
- Chat and Changes both display moved code as ordinary removed and added lines. Keep that ordering and remove move matching, viewed marks, and diff navigation stops from the shared parser.
