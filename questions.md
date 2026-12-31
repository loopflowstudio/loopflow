# Open questions — Abandon Work in Desktop

Each has an assumed answer the plan builds on. All are reversible.

1. **Does a childless abandon confirm?** Assumed yes, always, as Mobile does.
   The brief only names threading `ending` onto the children sheet; without a
   confirm, one click in the bar would close a PR and delete a branch.
2. **No undo for abandon.** Assumed: not in ⌘Z, no Reopen Notice, matching
   Mobile. Reopen restores planning only. Alternative: a "Reopen" Notice whose
   copy says the branch and PR stay gone.
3. **Two red buttons.** Under abandon both child answers end the parent, so
   both are `.destructive` and nothing is the Return default. Alternative:
   **Move Children** neutral, only **Abandon Children** red. Decide on the
   screenshots.
4. **Rename `CompleteChildrenSheet` to `EndWorkSheet`.** Assumed yes since it
   now confirms Work with no children. Costs three renamed snapshot scenes.
5. **Batch wording "Abandon 3 selected Work?"** Treats Work as a mass noun.
   Alternative: "3 Tasks" when every selected row is a Task.
6. **Retained checkout is invisible.** A dirty worktree keeps its checkout and
   PR after abandon and neither Desktop nor Mobile hears about it. Left as a
   follow-up because the fix is on the wire.
