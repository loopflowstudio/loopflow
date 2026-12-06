---
requires: intended outcome and work to reconcile
produces: current plan with any remaining implementation work
action_style: procedural
---
Update `.lf/scratch/plan.md` with what the work has taught and what still needs to change.

## Reconcile

1. **Read what happened.** Open `.lf/scratch/concept-review.html` first when current; otherwise inspect recent commits, upstream changes, and code once for a simpler shape. Distinguish observed facts from hypotheses; reuse existing check output.
2. **Anchor on the intended outcome.** Recover the outcome and deliberate constraints from the brief, conversation, and code. Correct wrong assumptions, delete obsolete steps, and keep promised behavior that is still missing.
3. **Triage every finding:**
   - **Next pass (`## Review targets`):** only findings that block the outcome, contradict recorded direction, or prove the model wrong in the area touched. Write each target as a concrete, checkable behavior; replace targets once met.
   - **`## Deferred findings`:** everything else (hardening for unlikely cases, nicer shapes, separate outcomes) with what each would take — `ship-review` presents these. Park unrelated ideas in `.lf/scratch/questions.md`.
   - **Docs mismatches:** note clear user-docs fixes in the plan; never downgrade a newer architecture doc to match a legacy name.
   - **Reversible choices (headless):** pick the recommended option and record the alternative passed over for `ship-review`. Never silently override a deliberate constraint.
4. **Plan remaining passes.** Group remaining work into end-to-end passes (aim for ≤ 5 total across the Task), naming what the next pass delivers.

## Loop decision (only when asked to decide)

- **`advance`:** the intended outcome and all `## Review targets` hold (new below-bar findings wait in `## Deferred findings`).
- **`iterate`:** a finding meets the next-pass bar; name the pass and its review targets.
- **`blocked`:** `concept-review` hits a clash with legacy design or a challenged constraint, progress needs an irreversible public/schema/wire decision, or 3 review passes fail to converge. Record irreversible choices in `.lf/scratch/questions.md` and `plan.md`.

## Keep notes lean

Replace settled review notes in place, drop inherited parent notes, merge duplicates, and cut anything recoverable from code. When curating Work memory, inspect `lf memory list`, retire shipped/stale entries, and update by ID (`lf help wave-session`).
