---
description: Write or audit a Loopflow skill, Wave goal, or inline prompt.
requires: a prompt idea or existing prompt
produces: .lf/skills/*.md | .lf/wave/<name>/GOAL.md | reviewed prompt text
action_style: exploratory
---
Turn intent into a tight prompt that changes agent behavior and knows when it is done.

Every line is paid on every run, and future runs will be at least as capable as this one. Anything recoverable from code, history, or a fresh run doesn't earn its tokens.

## Pick the narrowest executable layer

| Layer | Holds | Not |
| --- | --- | --- |
| Code, types, lints, tests | Anything mechanically checkable | Judgment calls |
| `SOUL.md` | Cross-repo principles and voice (human-curated) | Repo commands or task rules |
| Skill (`.lf/skills/*.md`) | One repeatable job (replaces builtin unless `extends: builtin`) | Repo conventions, Wave policy |
| Graph | Step order and `interactive:` gates | How to do a step |
| Wave `GOAL.md` | Identity by contrast, readable signals, moves, honest check, stop rule | Task lists, checklists |
| Wave memory (`lf memory`) | Fixed-budget decisions and traps that change future work | Plans, shipped history, logs |
| `AGENTS.md` | Repo-wide invariants checks can't catch | One feature's design |
| Inline prompt | One concrete request | Reusable workflows |

## Style

- **Don't anthropomorphize the agent.** No personas or identity framing ("You are a code reviewer…") — state the job in one imperative sentence with concrete commands, paths, and what a person sees.
- **Avoid formulae.** Let each run respond to what is actually there instead of scripting fixed openers, sign-offs, tables, or multiple-choice quizzes. People go blind to canned output.
- **Real use over ceremony.** Ask to run the real thing and show what happened, not to produce "proof." Cut governance filler (*evidence, preserve, explicit, boundary, durable, consequential, ensure, appropriate*).
- **Keep Skills composable.** Frontmatter (`requires:`, `produces:`), works alone, mid-stream, and twice without manufacturing edits. Prefer `interactive:` in Graphs over branching interactive/headless modes inside a Skill; leave publishing and routing to Graphs or people.
- **Describe the work, not who asked.** Keep names and exact quotes in `.lf/scratch/`; quote direction plainly without ruling on casual nods.

## Write & audit

1. **Define done:** exact job, visible outcome, near-misses that fail, and who acts on the output.
2. **Audit as a lazy agent:** close easy loopholes with a tool, type, or test first; delete as much stale prose as you add.
3. **Edit at the source:** update the named file directly — never leave a second copy in docs.
