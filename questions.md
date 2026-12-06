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
