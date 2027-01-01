# Open questions — 482414

Design ran headless; each item names the assumption taken so implementation can proceed.

1. **Ink for a stuck completion: warning or failure?**
   Taken: `warning`. DESIGN.md reserves `failure` for genuine Run failure and `warning` for a
   human decision; a closed PR or stacked blocker needs a decision, and Mobile already paints
   a refused request in warning. The wire status is still named `failed` as the brief asked.

2. **Should a stuck completion make the row Waiting?**
   Taken: no. `status`, `status_word`, the dot, rollup counts, Next Waiting and attention
   notifications stay about Runs and checkpoints. Consequence: a stuck completion is visible
   on its row and in the detail pane but is not counted in "1 waiting" and does not notify.
   If it should pull attention, that is a change to what Waiting means, not to this design.

3. **Row word for the waiting state.**
   Taken: `Completes on merge` (18 characters in a 244–268 pt sidebar; `MetaLine` drops it
   whole when the title needs the room). Shorter candidates considered: `On merge`, `Queued`.
   Screenshots at the narrow sidebar width decide.

4. **Does the sentence need the Task label on its own row?**
   Taken: keep `LOO-12 will complete when PR #1979 merges` everywhere — it is shipped, pinned
   in docs and fixtures, and the Notice (detached from the row) needs the label. A label-less
   row sentence would be a second phrasing of one fact.

5. **`TaskCompleted.pending: String?` stays a string.**
   Taken: leave the command receipt alone; it is always the waiting sentence. Moving it to
   `QueuedCompletion` would be tidier ("one concept, one type") at the cost of touching the
   Mobile Undo path for no visible change.

6. **Queued Work that this Machine would not otherwise list.**
   `machine_facts` lists Work with an unended primary Run, a live Workspace, an open view or
   a hold. Assumed: a Task with an open PR always has a live Workspace here, so a queued
   request never hides. If that is false, add
   `UNION SELECT work_id FROM work_local WHERE completion_request IS NOT NULL` (and a partial
   index, which is a migration).

7. **Non-held Task at `end` with an open PR.**
   `actions.reason` stays the PR's next move (`merge head … on GitHub`, `GitHub auto-merge is
   settling head …`) and `completion.sentence` says what follows the merge. Read as two
   different facts, not a duplicate; only the refusal (`merge it or abandon the Task`) is
   replaced when a request is queued.

8. **Source of "ship-review d2".** The f11dfe ship-review text was not recoverable (its
   checkout is retired and the Task comment only names d1/d2). The design works from the
   Task brief and the code.
