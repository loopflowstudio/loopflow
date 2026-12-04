---
requires: intended change and an implementation plan
produces: one working slice of the plan, a focused check, and an updated plan
action_style: procedural
---
Turn the next slice of the plan into working code.

Read `.lf/scratch/plan.md`, the agent guide, and any affected user docs (keep their edits intact).

## Build one end-to-end slice

- **Pick the slice that teaches the most** — the join, data shape, or risky path that could prove the plan wrong. Carry it from caller to storage in one pass (~2,000 non-test lines soft ceiling); stop cleanly before context gets heavy or when a decision is needed.
- **Search by job, not location** before writing code. Unify duplicated helpers when copies diverge on nuance; leave simple copies independent rather than coupling unrelated areas.
- **Reshape what exists.** Move real consumers and data migrations in the same slice. No flags, `v2` types, fallbacks, or dual writes unless the plan names their deletion date.
- **Design for real load:** inspect query plans, bound hot-path reads, keep writes short.
- **Write focused behavioral tests** for new and changed behavior, and **delete what the slice replaces** (code, tests, and docs) in the same commit.
- **Commit each coherent change** explaining what changed and why.

## Check

Run only the narrowest test targeting what changed — never whole packages, workspace-wide builds, release builds, or heavyweight E2E suites (leave those to CI). Skip builds for prose-only edits; don't rerun passing commands unchanged. Exercise the slice as a person would and reread affected docs.

## When the plan breaks or a convention is missing

- **Unclear:** make the simplest reversible choice and note it in `.lf/scratch/questions.md`.
- **Contradicted by a counterexample:** stop building on the broken premise and record what broke in `.lf/scratch/plan.md`.
- **Undocumented convention discovered:** first enforce it in code, types, lints, or tests. Edit the agent guide only for a repo-wide invariant checks can't catch, and cull or merge something stale so the guide does not grow.
- When ready for review, write `.lf/scratch/tour.yaml` (`lf help tour`).

## Loop verdict (when asked to decide)

- **With `.lf/scratch/plan.md`:** collapse the finished pass to one line with its commit; return `iterate` while planned passes remain, `advance` when passes are built or a counterexample requires replanning.
- **Without `plan.md`:** the brief is the plan. Return `blocked` if it isn't one reviewable slice or a counterexample contradicts it; otherwise build it and return `advance`.
