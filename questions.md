# Open questions — Abandon Work in Desktop

Each has an assumed answer the plan builds on. All are reversible.

1. **Does a childless abandon confirm?** Assumed yes, always, as Mobile does.
   The brief only names threading `ending` onto the children sheet; without a
   confirm, one click in the bar would close a PR and delete a branch.
2. **No undo for abandon.** Assumed: not in ⌘Z, no Reopen Notice, matching
   Mobile. Reopen restores planning only. Alternative: a "Reopen" Notice whose
   copy says the branch and PR stay gone.
3. **Two red buttons.** Under abandon both child answers end the parent (including
   **Finish Children** when `allMerged` is true), so both proceeding buttons are
   `.destructive` and nothing is the Return default — matching Mobile.
   Alternative: **Move Children** neutral, only **Abandon Children** red.
   Decide on the screenshots.
4. **Rename `CompleteChildrenSheet` to `EndWorkSheet`.** Assumed yes since it
   now confirms Work with no children. Costs three renamed snapshot scenes.
5. **Batch wording "Abandon 3 selected Work?"** Treats Work as a mass noun.
   Alternative: "3 Tasks" when every selected row is a Task.
6. **Two-row triage bar at sidebar width.** Five `.quiet` buttons (~294 pt) do
   not fit in the 244 pt Compact or 268 pt Comfortable sidebar on one line.
   Assumed: `ViewThatFits(in: .horizontal)` with `.fixedSize()` buttons wrapping
   to Row 1 (`Unattend · Pause · Complete`) and Row 2 (`Abandon…` left, `Clear`
   right). Decide on the `sidebar-triage` screenshots in both densities.
7. **Retained checkout is invisible.** A dirty worktree or a live Run keeps
   the checkout, branch and PR after abandon; the Machine knows (`cleaned:
   false`) and the CLI says so, but the served answer drops it, so the sheet's
   "closes its PRs and deletes its branches" can be false. Left as a follow-up
   because the fix changes the `work.abandon` answer shape (plan.md Deferred
   findings 1).
8. **Child notes name the button.** Assumed: "Abandon Children also ends their
   open children." and "Abandon Children marks merged children done and
   abandons the rest." in both endings, since "Abandoning…" inside an abandon
   sheet reads as the parent. Changes the two complete-sheet notes too.
   Alternative: reword only under abandon.

Implementation decisions after rendering

- Kept the two-row text bar at both densities. The selection label originally masked individual buttons from macOS accessibility. Grouping the controls with `.accessibilityElement(children: .contain)` preserves each button’s name.
- Kept both proceeding buttons destructive and the same consequence text as Mobile. Linked to the retained checkout exception in `docs/surfaces.md`. The served result still cannot report cleanup.
- Scoped the local screenshot capture to the seven changed scenes in both densities. Restored the full scene list in the test harness after capture.

Compression

- Model the two ending actions as .end(WorkEnding). The sidebar still exposes four actions. Both supported sidebar widths already render the same two rows, so keep that layout directly.

CI repair

- Treat the parked checkpoint as the synchronization point in the gateway test. Keep the existing deadline and verify the mobile response against the committed checkpoint on mini. Leave Run state projection to its own tests.
