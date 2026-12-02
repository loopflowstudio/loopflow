# Open questions

Concept review questions, answered headless with its recommendation; all
reversible text choices, flagged for ship-review:

1. Name the next step when the Graph waits: took (a) "the next code step reads
   it when it starts". Alternative: list only existing conversations.
2. Reader names: took (a) role and title (`running implement step "LOO-1145
   implement"`). Alternatives: role and ID; role only.
3. Sender reading its own steer: took (a) leave it out of both, in a separate
   Task (listed under Deferred findings in plan.md, not filed).

Implement pass 1:

4. One unlabeled reader beside labeled ones on a 3+ reader steer: named, not
   counted as "1 other Sessions". Docs updated to match.
5. Unrelated intermittent: `server::wake::tests::a_slow_held_wake_keeps_its_original_steer_after_the_claim_expires`
   failed once in a module run (at the held-terminal `Place::of` /
   fixture `UPDATE`), passed alone twice and in a full module rerun. Not filed.
6. This checkout is a shallow clone: storage's build script needs
   `LOOPFLOW_MIGRATION_ORDER` (first-parent `git log --diff-filter=A` of both
   migration directories) to build locally.

Concept review of pass 1 (taken headless, recommended (a), text only):

7. Steering an idle/paused Task with a Graph row: took "the code Graph's next
   step reads it when LOO-… runs" / "is unpaused and runs". Alternative: main's
   "nothing reads it until LOO-… runs" with no Graph named.
8. Not-yet-started step wording: took "the code Graph's next step".
   Alternatives: "the next code step" (pass 1), "the next step".

Implement pass 2:

9. `transport::registry::tests::an_interrupted_paste_ends_before_the_next_view_types`
   timed out once ("waiting for paste child exit receipt") in a module run;
   unrelated to steers. Not filed.
10. The main checkout is shallow too; its `git log --diff-filter=A` order is
    wrong. `/tmp/loo1145-pass22-migration-order.txt` builds.

Concept review of pass 2 (taken headless):

11. Copy rule stated twice (`scopes()` and the `next_graph` CASE): took (a)
    share two SQL fragments in this Task (pass 3). Alternative: leave it to
    the storage test.
12. Sender reads its own Task steer: review recommends filing a Task; left in
    plan.md Deferred findings for ship-review, not filed headless.

Concept review of pass 3 (taken headless):

13. Interactive Graph step running: took (a) name both it and "the code
    Graph's next step reads it when it starts" (pass 4). Alternative: name
    only the person's step.
14. Sender reads its own Task steer: still recommended "File Task"; left in
    plan.md Deferred findings for ship-review.

Concept review of pass 4 (taken headless):

15. Live non-Graph worker (batch) on a Task with a Graph row: took (a) drop
    the next-step clause whenever any live headless member exists (pass 5).
    Alternative: only a Graph step suppresses it.
16. Sender reads its own Task steer: fifth review recommending "File Task";
    left in plan.md Deferred findings for ship-review.

Concept review of pass 5 (taken headless):

17. Live batch on a busy Task: took (a) name it first, never counted, as
    `running implement batch "…"` (pass 6). Alternatives: bare title first
    and uncounted; leave it.
18. Sender reads its own Task steer: sixth review recommending "File Task";
    left in plan.md Deferred findings for ship-review.

Concept review of pass 6 (taken headless):

19. Ready to ship after the two `docs/work.md` phrases: took (a); docs fixed
    in realign.
20. Sender reads its own Task steer: seventh review recommending "File Task";
    left in plan.md Deferred findings for ship-review.

Publish:

21. The branch carries `lf wave` rename/add commits (product→apps,
    intelligence→flow, infrastructure→runtime, foundations added). Kept them
    in PR #2071 and named them in the body; dropping them would lose the
    renames. Alternative: move them to their own PR.

Headless ship-review:

22. The Wave renames are already in the checkout base tree, and GitHub's
    changed-file list contains no Wave files. No split is needed. Correct the
    historical note in the PR body at the next publication.
23. Use the title of a starting worker once its current Graph step is
    identifiable. Before that, use the Graph forecast. Put a live interactive
    step ahead of its distinct future-worker forecast.
24. Prefer the title alone when a steer directly names a Session ID. Leave
    optional server summaries and the unmeasured recipient scan as they are.
25. Filed the sender echo as LOO-1210 and the held-wake fixture failure as
    LOO-1212. The paste teardown timeout is already tracked by LOO-1028.

Receipt follow-up:

26. Use `starting implement step "…"` while the latest worker's recorded
    launcher is live and its provider has no PID. Quote titles with Rust's
    string escaping so line breaks, controls and quotes remain legible.
27. The QA probe runs an interactive Graph from the Task checkout with the
    Task Graph stopped. Managed Task Graph steps use the headless Worker
    launch kind even under `lf -i task run`.

Concept review of pass 7 (taken headless):

28. Following a receipt up: took (a) titles only in the text receipt; docs say
    the ID is in `--json` `delivery.sessions[].session` and `lf session list`.
    Alternative: print a short ID after each title.
29. Ship after the docs fix: took (a).

Compress:

30. If the provider exits during a receipt read, use the same process
    observation for its role and delivery timing.

Republish:

31. Keep the existing scratch review pages available to the next Graph step.
    Delivery clears added scratch files.

Headless ship-review pass 2:

32. Keep the role and title in the text receipt and the ID in JSON. Use
    the title alone for direct Session steers. The docs explain how to find
    the worker ID, and both choices remain on the review page.
33. Drop the pre-existing non-UTF-8 argv panic from this pass. QA hit it
    while deliberately building a control-laden title and found no ordinary
    workflow affected. The valid Unicode input tested the receipt escaping.
