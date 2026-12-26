# Open questions — 76ee0a

The ship-review text behind "Q2 → 2b" was not recoverable (the 8b8381
checkout is gone); the direction on record is the Task comment "filed
follow-up to align Portfolio/Repositories naming" and this Task's brief. The
choices below are assumptions made headless. All are string edits, reversible
in one commit.

1. **Scope label `Repositories`.** Assumed the scope takes the window's name
   because both list the same set by construction. Cost: "Repositories" names
   a window and a scope. Alternatives considered: keep `Projects` and rename
   nothing (leaves the mismatch the Task exists to remove); `Current`
   (matches `standing: current` but reads as a status filter beside
   Waiting/Working).
2. **A non-repository top-level row** would sit under a segment titled
   Repositories. None exists in the live store. If cross-repository Work at
   the top level becomes common, the label needs another look.
3. **Sentence wording.** Chosen: `Not in the manual list (path).` and
   `Removed from Repositories (path).` Concept review dropped "this Machine's":
   `lf work ls --all` prints one sentence followed by several Machine labels
   and Desktop appends `· <Machine>`, so "this" pointed at the wrong Machine
   for every remote reader; sibling sentences (`Checkout at …`) name none.
   Alternative: keep `…this Machine's manual list` / `…this Machine's
   repositories`, which reads better only in the local `checkout_missing`
   error.
4. **Stored preference word.** `PortfolioScope.repositories` keeps raw value
   `"projects"` so existing `desktop-preferences.json` files decode. The
   alternative, changing the raw value, resets every window's saved layout
   once because a failed decode deletes the file.
5. **"Project" as the word for a repository root in the sidebar tree** (docs
   `project → area → Work`, `projectCatalog`, `projectLabels`). Left alone.
   Worth its own Task if the tree's top level should be called a repository
   everywhere.
