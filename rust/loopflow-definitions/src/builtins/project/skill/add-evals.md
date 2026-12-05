---
description: Mine session history, git history, and open Tasks to add validated evals under .lf/evals/.
requires: a git repository
produces: validated evals under .lf/evals/<id>/
action_style: procedural
---
Mine this repository's session history, git/PR history, and open Tasks to add validated evals under `.lf/evals/<id>/` that test what actually matters here.

Skip routine CRUD and toy tasks. Focus on the real mistakes and systems-design failures that cost this repo time:
- **O(history) scans & idle polling:** full table scans on growing tables, periodic polling while idle, uncached query formatting, hot-path lock contention.
- **Unbounded waits, retry loops & missing idempotency:** hangs when state is unavailable, infinite retries on deterministic failures, duplicate side effects on repeat calls.
- **Split truth & wrong owner:** caller-side flags, dual-write shims, rejected PR designs that patched symptoms instead of owning truth once.
- **Crash-unsafe recovery & async races:** non-idempotent re-entry, destructive retry cleanup, late async replies hijacking newer state.
- **Trust boundaries & clean deletion:** missing authorization/isolation on untrusted inputs, or deleting a wrong abstraction cleanly end to end.

## 1. Mine what matters and what broke

Read across all three sources (whatever exists in this repo):
- **Session history:** `lf session list --json` and recent transcripts/steers — look for Sessions where a person had to redirect repeatedly, undo a bad abstraction, or rescue a stuck run.
- **Git & PR history:** `git log` for multi-commit fix chains, reverts, performance/contention fixes, post-`concept-review` consolidations, big net-negative `compress` commits, and closed-unmerged PRs (`gh pr list --state closed`).
- **Open Work:** `lf work list --named --json`, `lf work status <area> --json`, and `lf memory list --work <area>` — anchor on the problems and architectures this repo actually cares about right now.

Cover the skills that drive real quality, not only single-shot `implement`:
- **`implement` / `graph:build` evals:** real bugs and systems-design fixes with deterministic scale, query-plan, fault-injection, or crash-recovery holdouts.
- **`concept-review` evals:** pre-review diffs or rejected PRs where a conceptual or trust-boundary flaw existed (plus clean negative controls that should return `advance`).
- **`compress` evals:** real pre-simplification states where unifying duplicated abstractions cut significant net LOC while keeping behavior green.

## 2. Author `.lf/evals/<id>/`

For each candidate commit `C` with parent `P = C~1`:
- **`eval.yaml`:** `id`, `base_commit: <P>`, `reference_commit: <C>`, `probe_cmd`, optional `scale` (`unit` default or `unbounded`), optional `judge` (`eval-judge` default for `unit`, `none` for deterministic/unbounded), and optional `base_config` (only for skill-specific evals like `skill: concept-review` or fixed controls). Put shared `cache_paths` / `symlink_paths` once in `.lf/evals/defaults.yaml`.
- **`prompt.md`:** the unhinted symptom or problem brief someone would write *before* knowing the fix. Never name the solution mechanism, files to edit, or commit details.
- **`holdout/`:** hidden probe script (plus any holdout test file) that runs outside the agent's sandbox after execution and prints a JSON summary (`score`, `max`, `checks` including `compiled` and `baseline_ok`).

## 3. Validate before keeping

Run `lf eval validate <id>` on every new eval before committing:
- At `base_commit` (`P`): compiles/collects cleanly, existing tests pass, and the holdout **fails**.
- At `reference_commit` (`C`): the holdout **passes**.

Drop or fix any eval that fails either check. Never commit an unvalidated eval.
