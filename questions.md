# Open questions — 482414

Design and kickoff ran headless; each item names the assumption taken so implementation can
proceed.

1. **Ink for a stuck completion: warning or failure?**
   Taken: `warning`. `DESIGN.md` reserves `failure` for genuine Run failure and `warning`
   for a human decision; a closed PR or stacked blocker needs a decision, and Mobile already
   paints a refused request in warning. The wire status is still named `failed` as the brief
   asked.

2. **Should a stuck completion make the row Waiting?**
   Taken: no. `status`, `status_word`, the dot, rollup counts, Next Waiting and attention
   notifications stay about Runs and checkpoints. Consequence: a stuck completion is visible
   on its row and in the detail pane but is not counted in "1 waiting" and does not notify.
   If it should pull attention, that is a change to what Waiting means, not to this design.

3. **Row word for the waiting state.**
   Taken: `Completes on merge`; the no-PR, no-error state reads `Ready to complete`
   (concept review: `Completing` claimed progress while the sentence asks for a command). (18 characters in a 244–268 pt sidebar; `WorkSidebarRow`
   wraps `MetaLine` tiers in `ViewThatFits` so it drops whole when the title needs room,
   because `MetaLine` alone truncates its last survivor). Shorter candidates considered:
   `On merge`, `Queued`. Screenshots at the narrow sidebar width decide.

4. **Does the sentence need the Task label on its own row?**
   Taken: keep `LOO-12 will complete when PR #1979 merges` everywhere — it is shipped, pinned
   in docs and fixtures, and the Notice (detached from the row) needs the label. A label-less
   row sentence would be a second phrasing of one fact.

5. **`TaskCompleted.pending: String?` stays a string.**
   Taken: leave the command receipt alone; it is always the waiting sentence. Moving it to
   `QueuedCompletion` would touch the Mobile Undo path for no visible change.

6. **Queued Work that this Machine would not otherwise list.**
   `machine_facts` lists Work with an unended primary Run, a live Workspace, an open view or
   a hold. Assumed: a Task with an open PR always has a live Workspace here, so a queued
   request never hides, avoiding a migration for a partial index on
   `work_local(completion_request)` (which `query_plans::growing_scans` would otherwise
   require). `observed_execution` still checks `facts.completion.is_none()` so
   `WorkDetail.execution` never hides it.

7. **Non-held Task at `end` with an open PR.**
   `actions.reason` stays the PR's next move (`merge head … on GitHub`, `GitHub auto-merge is
   settling head …`) and `completion.sentence` says what follows the merge. Only the refusal
   (`merge it or abandon the Task`) is replaced when a request is queued.

8. **Outliner State column ink & Detail facet without a primary Run.**
   Taken: paint `"Completion failed"` in `warning` ink in `OutlinerCell` too (via
   `OutlinerTablePalette`), with `completion.sentence` in the cell tooltip; and render
   `WorkDetailView.runFacet` whenever `primaryRun != nil || !checkpoints.isEmpty ||
   completion != nil` (displaying `completion.sentence` below `report.value.sentence` if a
   live Run or hold owns the primary sentence).

9. **Multi-Machine Idle tie-break & parent rows.**
   Taken: in `WorkTreeProjection.strongestLive`, break an equal `statusPriority` toward the
   report with a queued completion, inline (no `completionPriority`; the request is
   Machine-local, so `failed > waiting` never orders two reports). On sidebar rows,
   gate `completionFact` on `entry.execution?.value.workId == entry.id` so a collapsed parent
   or `WorkSummaryRow` never inherits a child's queued completion from `rollup?.strongest`.

10. **Source of "ship-review d2".** The f11dfe ship-review text was not recoverable (its
    checkout is retired and the Task comment only names d1/d2). The plan works from the
    Task brief and the code.

11. **Which name does the sentence use for a named Work?** (concept review)
    Taken: the `work_label` rule (path name, else short ID) everywhere, because the
    `lf work complete` receipt and `lf work show` already use it. Consequence: `lf task
    status --json` and `lf roadmap --json` stop printing the tracker identifier in this one
    sentence for a Work that has a path name. Reversible in `queued_completions_in`.

12. **Queued requests on abandoned Tasks.** (concept review)
    Taken: the reader returns nothing for ended Work. The local store has four such rows.
    PR #2537 now clears the request on abandon and sync.

13. **Lookup cost in Machine state.** The existing join on `work_local` can select
    queued IDs directly. Use it to skip extra statements when nothing is queued.
    Batch the remaining lookups, including collision checks across both local ID
    spellings. Exclude deleted planning rows along with done and abandoned Work.

14. **CLI sentence ownership.** `work::detail` already projects the answering Machine’s
    queued request into `WorkExecution`, even without a live Workspace. Reuse that
    snapshot in plain `lf work show` and leave the second read for auto alone. This
    keeps text and JSON consistent on remote-owned Work. When a completion owns the
    execution or action sentence, print its text once under `completion:`.

15. **Sidebar fitting and ink.** Give the title first claim in WorkRow so
    ViewThatFits measures the real remaining width. The full sentence stays on
    hover. Attach fact and tone to QueuedCompletion itself so the child list and
    the native State cell use the same warning rule. Use MetaText for the empty
    child list. The four queued scenes were captured in isolation and restored
    to the normal screenshot catalog after inspection.

16. **Compression.** Read the active PR and standing completion in the same
    snapshot wherever both are needed. Reuse the indexed batch query even for
    a single Task. Preserve the separate PR action while a PR remains open.
    MetaLine now handles the last fact as well as the lower-priority facts in
    the sidebar. All 12 queued screenshot PNGs matched the originals byte for byte.


17. **Sync after #2536.** Local `main` was five commits behind. GitHub API and
    `origin/main` both confirmed `d6695e4ceb`. SSH refused signing, so the final
    `lf sync origin/main --manual` used HTTPS for that invocation only. If SSH
    still refuses during delivery, use this prefix without changing Git settings.

    ```sh
    GIT_CONFIG_COUNT=3 GIT_CONFIG_KEY_0='url.https://github.com/.insteadOf' GIT_CONFIG_VALUE_0='git@github.com:' GIT_CONFIG_KEY_1=credential.helper GIT_CONFIG_VALUE_1='' GIT_CONFIG_KEY_2=credential.helper GIT_CONFIG_VALUE_2='!gh auth git-credential' GIT_TERMINAL_PROMPT=0
    ```

    The compile-time assertion in `write.rs` required deleting the revision 77
    workaround when raising the minimum. The resident route still passes the
    idempotency key through to storage. No Desktop rendering changes.

18. **Compression after sync.** Keep a Task’s finished reason separate from
    its recommended action because a hold or a live Run can override that
    action. Derive them together for the roadmap. The protocol and Desktop
    rendering stay unchanged.
