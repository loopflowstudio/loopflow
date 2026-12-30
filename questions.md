# Open assumptions (03042e design)

- Page links use `LinkFiles.workspace.place` instead of `window.canvas` as the starting place. Callers pass the
  pane's own place (Session pane), `.work(owner)` (Review) or `window.canvas` (Shell dock), so the start is the same in practice.
  If a deck pane can show a Session other than the canvas, links now open relative to that pane. That seems more correct.
- Brief on a Session shows the full `workspaceFacet`, including `WorkspaceActionsView`, the same as a Work's Brief.
  Alternative: show only a branch link. The facet was chosen to keep one Workspace presentation.
- A Session whose Workspace report is missing shows no Workspace facet and no placeholder. This assumes Files
  already explains the absence.
