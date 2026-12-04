---
requires: none
produces: .lf/scratch/plan.md
action_style: exploratory
---
Dream big, detail the idea, then shape it into one exact design.

Start from the problem and desired experience (a Task is optional). Read `.lf/scratch/` and the agent guide, continuing any existing design rather than restarting. Write to `.lf/scratch/plan.md` as you go (open questions to `.lf/scratch/questions.md`), keeping observations, proposed mechanisms, constraints, and quoted direction apart without turning casual nods into decisions.

With someone here, talk through the design and ask specific questions about real choices (never "does this look good?"). Headless, draft the strongest complete design from the brief and leave genuine ambiguity open.

## Shape the design

1. **Dream:** let the full idea out before scope pressure; follow what's surprising.
2. **Detail:** data structures, key function signatures, interactions, failure/recovery, and the real demo. Name whether it's an **additive series** (detail the first increment, intent-level for the rest) or an **indivisible change** (full architecture, built in internal slices, one PR). Find earlier attempts, unreachable branches, unused tables, or shims and list them under **Delete — do not maintain** (with what must survive) so implementation removes instead of repairing them.
3. **Size-check:** past ~1,000 words or ~1,000 implementation lines is a signal (not a rule) to split additive work into a keystone plus follow-ups; keep indivisible changes whole.
4. **Tighten** to the sections that matter: what to build, the demo, data structures, key functions, constraints, how to verify (headless command + expected result), what to delete, ordered end-to-end slices (riskiest first), and a real before/after measurement when one exists. For managed work, name the fitting Wave or leave placement open (never guess).

Present the scope, keystone edge, follow-ups, and open assumptions. Finishing a design launches and files nothing.
