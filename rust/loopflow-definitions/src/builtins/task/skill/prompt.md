---
description: Write or audit a Loopflow skill, Wave goal, or inline prompt.
requires: a prompt idea or existing prompt
produces: .lf/skills/*.md | .lf/wave/<name>/GOAL.md | reviewed prompt text
action_style: exploratory
---
Turn intent into a tight prompt that changes agent behavior and knows when it is done.

Every line is paid on every run, and repeated words lose force. Keep only what changes what the agent does.

## Pick the layer (narrowest and most executable first)

| Layer | Holds | Not |
| --- | --- | --- |
| Code, types, lints, tests | Anything mechanically checkable | Judgment calls |
| `SOUL.md` | Cross-repo principles and voice (human-curated) | Repo build commands or task rules |
| Skill (`.lf/skills/*.md`) | One repeatable job (replaces builtin unless `extends: builtin`) | Repo conventions, Wave policy |
| Graph | Step order and `interactive:` gates | How to do a step |
| Wave `GOAL.md` | Identity by contrast, readable signals, moves, honest check, stop rule | Task lists, procedures |
| Wave memory (`lf memory`) | Small fixed-budget durable decisions & traps | Plans, shipped history, logs |
| `AGENTS.md` | Repo-wide invariants checks can't catch | One feature's design |
| Inline prompt | One concrete request | Reusable workflows |

## Write & audit

1. **Define done:** exact job, visible outcome, near-misses that fail, and who acts on the output.
2. **Make it standalone:** works alone, mid-stream, and when run twice without manufacturing edits. Shared skills carry no repo paths, issue IDs, or local policy.
3. **Say it straight:** frontmatter (`requires:`, `produces:`), one-sentence opener, imperative concrete commands/paths, no identity framing (`"You are a…"`) or naming who asked.
4. **Audit as a lazy agent:** close easy loopholes with a tool or test first; delete as much stale prose as you add.
5. **Edit at the source:** update the named file directly with no second copy in docs.
