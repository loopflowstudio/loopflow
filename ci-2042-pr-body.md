Graph workers finish before review begins. At a Task breakpoint, the primary conversation presents the result, artifacts, and recommendation, and carries the chosen direction to the next worker.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** [Present finished step artifacts in the Task conversation at standalone Graph breakpoints · LOO-1096](https://linear.app/loopflow/issue/LOO-1096/present-finished-step-artifacts-in-the-task-conversation-at-standalone)
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- Put `- breakpoint` or `- breakpoint: <name>` after a worker in Graph YAML. Workers use their configured agents. Released `interactive:` definitions and captures still read as a worker followed by a breakpoint. Direct skill invocations remain interactive.
- `lf task run <ID>` continues with the recommendation. The Task conversation can send feedback or a different loop decision for the displayed arrival. Auto and batch take the default. `lf task wait --until breakpoint` returns at a review or the end of the run, even when a PR is already open.
- Standalone Graphs print their review and exit. `lf graph continue <run-id>` resumes the captured Graph in its original checkout from any directory. `lf graph list --runs --state breakpoint` lists only visits still waiting. History links to the continuation once it registers.
- Mac and iPhone highlight the current track position and use ▶ to continue the displayed arrival. A paused Task is Idle in Working. An unread review waits for the next turn or explicit reopen, and Run or Continue lifts the hold. These actions replace `lf task unpause`.
- One additive migration records Task arrivals, parked Graph checkpoints, and successor links, with a partial index for waiting runs.

## Gate review focus

- `breakpoint_feature_kickoff_receives_the_chosen_layout` is the acceptance check. The original primary presents the finished explore work and the chosen layout reaches kickoff rather than the recommendation.
- `breakpoint_arrival_scoping_lifecycle_and_query_plans` checks current-primary and visit scoping, once-only delivery, hold behavior, and indexed lookups.
- `standalone_graph_continues_its_capture_once_from_another_directory` checks single-claim continuation against changed Graph YAML and a different invocation directory.
- `TaskActionsTests/aReadyBreakpointAccentsPlayAndTheChipUntilPaused` checks the reviewed UI direction. The track is a highlight, ▶ is the continuation action, and Idle needs no separately named state.

## Evidence and boundaries

### Prior walkthroughs

The recorded Claude walkthrough restarted the primary during explore. It presented the artifact and numbered choices, and kickoff received the selected alternative verbatim. The standalone walkthrough raced two continuations after editing the YAML. The one that claimed the visit ran the saved suffix in the original checkout. These are historical walkthroughs. The gate uses hosted CI for the candidate, with display diagnostics and a new live-provider run deferred.

The pre-clear notes remain in `cb308e46e1e57f34a79332277ed0d88d01dcd163` (`git show cb308e46e1:scratch/plan.md`) and the up-to-date local notes are ignored under `.lf/scratch/`. LOO-1100 owns removal of released `interactive:` readers. Antigravity immediate idle wake is tracked in LOO-1098. The existing wire key `run_control.held` remains intact; the person-facing copy says paused.

### Gate fixes

- Breakpoint review links now resolve real `.lf/scratch/` artifacts. The acceptance fixture writes the page there without committing it and checks that the primary receives its resolved link.
- The Linux build surfaced two stale test callers after the main sync. The remote pause assertion now uses the paused-arrival copy, and the Work open test uses the shared wake predicate in chat mode. Clippy's redundant iterator conversion is removed.
- The README and docs index share the same opening again, with the current scratch path and commands. The focused opening assertion passed locally without its unrelated website server fixture.

Candidate `9536ecb73bfde7c7d9aaba872c2623b1a476c39a` passed architecture, migration, Python, e2e smoke and Task installation. Its Rust build, Clippy and website checks failed, and its Rust test partitions skipped after the failed build. Those results do not apply to the refreshed head.

Candidate `a187bbe20c27d464e4525f876dfd3528a7f72bd7` passed the hosted website check, migration, architecture, Python and e2e smoke. Rust build and Task installation stopped at a missing qualification in the new artifact test. Clippy also flagged an index-only loop in the Graph runner test. The next pass qualifies the test helper and iterates the slice directly. Rust test partitions did not run on that candidate.

### Breakpoint CI repair

- The launcher receipt names the step a breakpoint continues to, even when the decision returns to the first worker. The cold Clap command-tree build runs on a fresh stack so a roadmap read can classify a landing step without overflowing.
- Rust and Swift admission fixtures use explicit breakpoints and compare results after the arrival is recorded. Shared fixtures match the current Work DTO and distinguish recorded Session steps from breakpoints.
- The launcher test waits for the saved arrival before checking run history. The merge-warning test starts a fresh demo worker and observes its input before turning Auto on, so it cannot pass on a stale worker turn or wait on a worker the Graph never started.
- The Desktop sidebar test now checks that loading starts no Graph and mounts no terminal. The Machine can recover a prepared primary independently, so the presence of a provider process ID no longer makes that test depend on the recovery watcher’s timing.
