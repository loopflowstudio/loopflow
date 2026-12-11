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

## Assumptions taken

- The branch was not actually on `c777cc5592` when design started; it was
  fast-forwarded (no local commits) before reading the code.
