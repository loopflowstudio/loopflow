---
layout: default
title: Prompt Authoring
---

# Prompt Guide

How to write Skills, Wave goals, and Task briefs. Every line runs repeatedly: keep only what changes agent behavior.

## Where an instruction goes

Put each instruction in the narrowest place that uses it:

| Place | What belongs there |
| --- | --- |
| A Skill | One repeatable job and how to do it |
| A Graph | The order of Skills, and where a person takes part |
| Wave `GOAL.md` | Why the Wave exists, what it owns and refuses, how it picks work |
| Wave memory (`lf memory list`) | Decisions and lessons that change future work |
| `AGENTS.md` | Rules every task in this repository follows |
| `LOOPFLOW.md` | The few things every Loopflow run needs |
| A Task brief | One problem and what done looks like |

Repo overrides in `.lf/skills/<name>.md` replace the builtin unless they declare `extends: builtin`.

## Skill shape

- Frontmatter declares `requires:` and `produces:`; first line says what the Skill does in one imperative sentence (no identity framing like "You are a…").
- Write concrete commands, paths, and user-visible outcomes. Name what to leave alone when an agent would wander.
- One Skill = one repeatable operation, usable alone, mid-stream, and twice. Publishing, landing, and routing belong to Graphs or people.
- Prefer `interactive:` in Graphs over branching interactive/headless modes inside a Skill.

## Task briefs, PRs, and Wave goals

- **Task brief:** what is wrong/missing, who it affects, exact numbers/failure conditions, and what done looks like. Update the brief when comments change scope.
- **PR body:** lead with what is better for users, then brief summary of changes. Omit passing test/lint/QA counts (CI shows them); keep only untried post-merge checks.
- **Wave `GOAL.md`:** identity by contrast, readable signals, concrete moves, an ungameable honest question, and a stop rule. Judgment, not checklists.
- **Quotes:** ask specific numbered questions (`2b` answers completely) and quote considered direction plainly; never upgrade casual nods (`lgtm`) into formal approval.
