---
requires: a Task with human feedback or completed Run attempts
produces: default/template updates, executable checks, or minimal skill/guide edits, or nothing
---
Turn what this Task taught — human corrections and concrete harness or environment friction — into durable improvements so nobody hits the same issue twice.

**Read primary signals, not agent commentary.** Look at what people said (conversations, PR review comments, direction sent while steps ran) and at concrete friction the Run hit (failed or retried steps, broken fixtures or setup, missing files, silent tool failures, or misleading instructions that stalled a step). Ignore generic agent prose or speculation.

```bash
lf work show <ID> --json            # brief and comments
lf work show <ID>                   # local Workspace, PR and Sessions
lf run ls <ID> --json               # Run attempts and failed/retried steps
lf session history --work <ID>      # the Task's conversations
gh pr view --comments
```

**Leave most of it.** Most feedback and snags are specific to this change and teach nothing general. Act only when the same miss or friction would recur on future Tasks.

**Promote in strict order — prose is the last resort:**

1. **Change the single-source-of-truth default, template, or script** that future work copies (config default, generator, fixture helper, CLI flag default). Findings that stay only in notes or reports get ignored by the next run.
2. **Convert the invariant into an executable check** — a compiler lint, type constraint, static rule, or unit/integration test.
3. **Write prose only when neither (1) nor (2) can carry it.**

**Scope prose narrowly so it does not bleed across domains:**

- Never add domain-specific rules (one UI framework, one subsystem, one experiment harness) to a repo-wide generic skill override like `.lf/skills/implement.md` or `.lf/skills/concept-review.md` — child skills using `extends:` inherit them into unrelated work. Put domain rules in a scoped skill or alongside the owning module.
- A rule for every agent in the repository goes in `AGENTS.md` only if no linter or test can catch it. Leave `SOUL.md` human-curated unless explicitly asked to edit it.
- Write in the file's own imperative voice, never as a story about this Task and never naming who said it.

**Remove as much as you add.** Before adding prose, delete what it replaces, what is now enforced by code/tests, and what agents already infer from neighboring code. Instructions that only grow stop working.

With no recurring lesson from people or run friction, change nothing and say so in one line. Otherwise list each edit with the words or failure that prompted it.
