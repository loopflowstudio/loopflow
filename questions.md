# Assumptions & passed-over options (b35a76)

1. **Git revision extraction vs. creating the worktree before admission (Pass 1):**
   - *Chosen:* Read-only `git ls-tree -r -z <rev>` + `git cat-file --batch` of the 9 definition pathspecs into a `TempDir`, with `SkillOrigin.path` rebased onto the target worktree path.
   - *Passed over:* Materializing the git worktree before `admit_workspace_and_run` (would break the two-phase atomic admission invariant and leave orphan branches/worktrees when a graph is invalid), or auto-fast-forwarding the remote's default clone (mutates a human checkout that may have local branches/edits).

2. **Releasing failed launches when the remote is unreachable (Pass 2):**
   - *Chosen:* Release only when `owner_detail` affirmatively confirms no Graph started (idle / empty `graph_processes` / not running / not terminal, or remote server `ErrorCode::NotFound`). Keep the claim on transport/unreachable errors.
   - *Passed over:* Releasing unconditionally on any non-zero SSH exit (would break `a_placed_task_retries_on_its_owner_after_the_launch_connection_breaks` and risk double-running a Task when SSH drops mid-launch).

3. **Pool machine slot CLI & scheduling policy (Pass 3):**
   - *Chosen:* Both `lf machine add <target> --slots <N>` (default `1`, merging onto existing ownership fields) and `lf machine pool slots <machine> <N>` (alias `lf pool slots`), mirroring `lf ondemand max <name> <N>`. `free_machine` chooses the least-loaded unexpired machine with `tasks.len() < slots`, breaking ties by `machine_id` order.
   - *Passed over:* First-fit bin packing (would stack two Tasks onto one mini while another mini sits empty) and requiring `lf machine add` (with SSH probe) just to resize slots on an already-added machine.

4. **A new Task's Graph comes from the commit on every Machine, the laptop too (concept review):**
   - *Chosen:* Definitions for an unmaterialized Task come from the commit its checkout will hold, wherever it runs. A graph edited in the default checkout but not committed and pushed no longer drives `lf task run <new Task> <graph>` locally; today it does, though the checkout then created from the base never contains that edit.
   - *Passed over:* Keeping the default-checkout fallback for local runs only (two rules for one question, and the pooled bug returns whenever the "local" Machine is a mini with a stale clone).

5. **Release reuses the take-back and treats a stopped Graph as started (concept review):**
   - *Chosen:* Extend `hand_back_prepared` (restore the owner before `sent`: local claim or unowned) rather than add `release_placement_prepared` with a `restore_local` flag; "started" is `graph.is_some() || !graph_processes.is_empty() || terminal`.
   - *Passed over:* The plan's first predicate (`!position.running`), which released a Task whose Graph ran and failed on the machine; and having the destination write its own release, which is cleaner under the single-writer rule but changes what a forwarded `lf task run` carries.

6. **Where Task placement realizes its selected commit (Pass 1):**
   - Task runs and started admissions reserve a checkout and call `restore_task_checkout`, not `apply_placement_plan` (used by unowned worktrees). Carry the prepared commit through that restore call. Receipts retried after a committed admission keep their captured Graph and restore from recorded placement as before.

7. **An already captured Graph is not selected again (Pass 1):**
   - `lf task create --run` is the conversation-first receipt path. It captures its Graph before the conversation prepares a checkout, and the launch keeps that capture. The base-revision rule applies where `work run` / `work admit` take up a fresh Graph. The Task Start restart test protects the existing receipt behavior.

8. **Take-back must converge on the destination too (Pass 2):**
   - A destination treated the incoming placement as an open local claim, even after the sender appended an Unassign. A sender's immediately following take-back now closes only the incoming claim it wrote. An independent claim written at the destination stays open. No ownership marker or schema change.
   - A failed `lf task move` still keeps the Task on its sender, even if it was unowned before the move. Its matching `leaving` row distinguishes it from a placement.

9. **Resizing is the same ownership edit as re-adding (Pass 3):** A slots-only update uses the same transactional merge as `lf machine add`, without its SSH probe. A registered non-rental can set capacity before it joins a pool. The usual ownership and rental checks apply, so there is no separate slot record or resize write path.

10. **Hub exchange before pooled launch is best effort (built review):** Wait for one exchange when available. If it fails, the destination may still have enough of the plan to launch, so keep the saved claim and try SSH. Only destination evidence licenses taking it back.

11. **Shared Git reads (compress):** Share the streaming `cat-file --batch` reader. Scratch restore keeps its file exclusions, and Task definition extraction keeps its symlink checks. Git archive would apply export attributes to definition contents.

12. **QA uses real SSH between disposable Homes:** Use a loopback OpenSSH daemon and a private bare Git origin to reproduce the two-Machine workflow without touching the registered mini, live Tasks, or paid rental capacity. Use command-only Graphs so no provider login is needed.
