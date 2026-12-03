# Open choices made for review

Headless choices follow `scratch/concept-review.html`; the plan's **Decisions** section carries them.

1. **Telemetry codebase cards** — removed (Q1a). Alternatives: keep the two cards with a Desktop-only `repo.tokens` read (Q1b), or keep codebase size everywhere and drop this part of the Task (Q1c).
2. **`lf wt timing`** — deleted; the v0.13.9 one-second p95 target is checked only with `scripts/benchmarks/wt-list/profile.py` from now on (Q2a). Alternative: keep recording until the target is met (Q2b).
3. **Move checkout retirement into `lf server`?** Would delete the per-minute `com.loopflow.cleanup` job and hidden `lf task retire`. Separate from LOO-1228; not filed. Needs a person's call on whether to file the Task.
4. **Telemetry Repo picker** — removed (review 2, Q1a). It lists launch directories (722 checkouts on this laptop), not repositories. Reverses review 1's "keep it, All repositories default". Alternatives: keep it labelled "All checkouts" (Q1b); record the repository on every Session and make it true in this Task (Q1c, adds a wire field).
5. **Worktree listing default branch** — keep it beside the worktree states. Text output and pruning need the same branch the listing used and would otherwise have to read it again.
6. **File a Task so Sessions record their repository?** (review 2, Q2) Enables per-repository totals and `lf session usage --repo`; the field name on `SessionHistory` is the lasting choice. Not part of LOO-1228; not filed. Needs a person's call.
7. **Telemetry header count** (review 3, Q1) — prints usage rows (33,945) labelled "Sessions" (22,656 real). Same on main; deferred, not changed here. Recommended: count distinct Sessions (Q1a). Alternatives: relabel as inputs (Q1b); leave (Q1c). The docs sentence that claimed it counts Sessions was rewritten to describe only the card.

8. **Empty remote branch lists** — kept the existing pruning behavior. A GitHub answer with all queried refs absent marks them gone. An empty Git fallback leaves them unknown.

9. **Telemetry Session usage fails on heavy Machines (QA, same on main).** `session.usage` for 30 days is 55 MB (33,965 rows) on the laptop. That is over the 32 MB `MAX_BULK` cap, so the card reads "server message exceeds its carrier limit". QA split the usage failure from ledger health so the other cards still load. The real fix needs a bounded read, either a `limit` on `session.usage` (`recent_conversation_history` exists) or a summary read, and it ties to the header count in question 7. Not filed; a person decides whether to file it.

10. **Publish review artifacts** — kept the working notes and screenshots in this checkout for ship review and cleared their additions from the PR diff.
