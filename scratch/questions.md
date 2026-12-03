# Open choices made for review

Headless choices follow `scratch/concept-review.html`; the plan's **Decisions** section carries them.

1. **Telemetry codebase cards** — removed (Q1a). Alternatives: keep the two cards with a Desktop-only `repo.tokens` read (Q1b), or keep codebase size everywhere and drop this part of the Task (Q1c).
2. **`lf wt timing`** — deleted; the v0.13.9 one-second p95 target is checked only with `scripts/benchmarks/wt-list/profile.py` from now on (Q2a). Alternative: keep recording until the target is met (Q2b).
3. **Move checkout retirement into `lf server`?** Would delete the per-minute `com.loopflow.cleanup` job and hidden `lf task retire`. Separate from LOO-1228; not filed. Needs a person's call on whether to file the Task.
4. **Telemetry Repo picker** — "All repositories" default (review Q1a). Keep the picker with one local repository so a valid selection can still be cleared after refresh and local runs without a repository can be filtered out. Alternatives: remove the picker (Q1b), leave it as built (Q1c).
5. **Worktree listing default branch** — keep it beside the worktree states. Text output and pruning need the same branch the listing used and would otherwise have to read it again.
