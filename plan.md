# Work-window views: Files & Diffs, Review Pages, Run inspection

Status: direction chosen — **hybrid of B (main experience) + A (shells & multi-pane splits on demand)**.

Visions page: `.lf/scratch/explore.html` (source `.lf/scratch/explore.page.html`).

## Chosen Direction (Hybrid B + A)

- **Port first, don't reinvent:** Port the existing functionality from the pre-PR-#2177 Desktop views (file browser/reader, diff review, in-app HTML review page viewer, shell/pane splits — recover reference implementations from git history before `c28fbc61b3` / `58cf00e98b`) onto rev 32 `workspace.*` / `work.{changes,diff}` RPCs, focusing on making the layout and integration cohesive rather than redesigning everything from scratch.
- **Main experience (B):** One companion pane beside the conversation switching cleanly between `Page | Changes | Files | Run | Review Page` — replacing the modal sheets (`WorkCheckoutBrowserView` sheet and `WorkReviewPageSheet`) so diffs and review pages sit beside Chat/TUI without covering the composer.
- **Multi-pane & shells on demand (A):** Keep the ability to add shells and split into multiple panes when desired (Rex-style split flexibility on demand without forcing a heavy 3-pane default layout).
- **Sequencing:** Sync onto `main` after PR #2177 (`5dcdc3`) merges, then run on the `desktop` flow (composing from `swift/Loopflow/Design/` per `DESIGN.md` with rendered Dark/Light/Terracotta screenshot verification).

## Observations

- This checkout is based on `3b6fd28d8b` and still contains the legacy views.
  The baseline the brief describes lives on PR #2177 (open, branch
  `jack-heart/5dcdc3-protocol-v2-2`, read at `e02b5fb330`). Implementation has
  to stack on or follow that PR; `lf sync <its Task>` before `kickoff` if it has
  not merged.
- On that branch `WorkPage` is a `RatioSplit` of the Session deck and
  `WorkDetailView` (the Page), with a `Page + Session | Session | Page` picker.
- Files and Changes are a sheet (`WorkCheckoutBrowserView`, state in
  `WorkCheckoutBrowser`). Review pages are a second sheet
  (`WorkReviewPageSheet` around `TaskHTMLView`). Both cover the conversation.
- The Run facet is a sentence, a chip per executed step, and the checkpoint.
- Joins already on the wire: `RunStep.session_id`, `session.turn_diffs`
  (`before_oid`, `after_oid`, `missed_reason`), `Checkpoint.page_path`,
  `RunStep.execution_ordinal`. `ChatTurnDiffCard` already expands turn diffs
  inline with line notes.
- Missing for a step rail: upcoming steps (a named Flow travels as its name
  only) and which page a non-checkpoint step built.

## Visions shown

- A. Everything is a pane: typed leaves in the split tree. Large; fails at the
  840 pt minimum; rebuilds the three-pane window.
- B. One companion pane: the Page slot gains modes (Page, Changes, Files, Run,
  an open review page). Small; no wire change; deletes both sheets.
- C. The conversation carries it: step dividers, inline diffs and pages in
  Chat. Half exists; nothing in TUI mode; no home for the whole-branch diff.
- D. The Run is the table of contents (the radical one): a rail of executed
  steps scopes conversation, diff and page. Medium to large; needs the frozen
  Flow outline on `Run`.

## Recommendation (proposed, not chosen)

B, shaped so D is its next slice.

- Slice 1: the companion pane. Changes and review pages open in the Page slot
  from the cards Chat already shows; `WorkReviewPageSheet` and the checkout
  `.sheet` are deleted. Demo: click a turn-diff card, read the diff in the
  right pane, and type a reply without anything covering the composer.
- Slice 2: the Run facet's chip row becomes D's step rail, and selecting a
  step scopes the companion.

Reason: B and D are one window with different navigation (by kind, by step)
and they compose, so B first ships a usable change with no wire work and keeps
D reachable without a rewrite. A is the only vision that composes with none of
the others.

Trade-offs accepted with B: one companion view at a time, and the Brief is
hidden while reading a diff.

## Open

See `.lf/scratch/questions.md`.
