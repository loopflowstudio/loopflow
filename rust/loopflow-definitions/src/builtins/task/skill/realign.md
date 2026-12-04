---
requires: intended outcome and work to reconcile
produces: current plan with any remaining implementation work
action_style: procedural
---
Update the plan with what the work has taught and what still needs to change.

**What did the work teach?** Compare the intended behavior with what you
observed. Include upstream changes, related work and new decisions. Distinguish
what happened from why you think it happened. Reuse existing results. Run a
check only to settle an open question.

Open `.lf/scratch/concept-review.html` first. When it reviews the current code,
work from its findings. Before implementation, the review itself is what was
learned. Without a current review, look once for a simpler shape or a concept,
type or path the design can drop.

**Is the plan still right?** Recover the outcome and constraints from the
conversation, review feedback, plan and code. Ask for the specific decision
when intent is missing. Correct mistaken assumptions in `.lf/scratch/plan.md`
and delete steps that no longer apply. Keep promised behavior that is still
missing. Keep considered direction and deliberate trade-offs in the plan, and
name any choice still open. Find the brief's "Done when", or the plan's
outcome when the brief has none: it is the bar for everything below.

**Turn the review into a target.** The outer loop exists to make the next
review pass. Under `## Review targets` in `.lf/scratch/plan.md`, write what the
next pass must make true for that review to pass, each a behavior someone can
check. `concept-review` checks those first. Replace targets that are met;
never add one for a finding that doesn't meet the bar below.

Give each finding a place:

- **The next pass** takes a finding only when it blocks the brief's "Done
  when", contradicts direction a person recorded, or shows the model wrong in
  the area this work touches. That includes small code or test fixes and
  missing promised behavior that meet the bar.
- **`## Deferred findings`** takes everything else, with what each would
  take: hardening for cases the work's real use is unlikely to meet, nicer
  shapes, separate outcomes. `ship-review` reads them there, and that is where
  a person decides findings. Put new ideas in `.lf/scratch/questions.md`.
- Correct the plan and any clear user-docs mismatch under `docs/` or in a
  `README.md`. Record the docs fix in the plan. Never downgrade a newer
  architecture doc to match a legacy name that the review flagged as a
  collision.
- For a reversible design choice in a headless run, use the recommended
  direction. Mark it for review in the plan with the alternative and why you
  passed it over, so later steps build one design and `ship-review` surfaces
  the choice. Never silently override a deliberate constraint a person stated;
  when a review challenges one, either block for a person or keep the fence
  and surface the challenge prominently for `ship-review`.

Record each review finding by substance so later runs can skip findings the
plan already answers. When a fresh review arrives, replace settled review
notes and keep `## Deferred findings`.

**What is next?** Group remaining work into end-to-end passes, aiming for five
or fewer across the Task. Name what the next pass delivers and what it will
teach. Keep blockers, contrary findings and deferred checks beside the work
they affect. Write the smallest plan continued work needs if none exists.

## Deciding a loop

Only a step whose message says it decides a loop returns a verdict. The outer
loop stops when the brief's "Done when" holds and the review targets are met.

- `advance` when both hold. A review that raises new findings below the bar
  still advances; they wait in `## Deferred findings`.
- `iterate` only for a finding that blocks "Done when", contradicts recorded
  direction, or shows the model wrong in the area. Name the next pass and its
  review targets.
- `blocked`, saying clearly what the choice or stall is, when:
  - `concept-review` surfaces a premise collision or asks to revisit a prior
    constraint whose resolution changes what ships;
  - progress needs a design choice that can't be undone once shipped (public
    names, setup, schemas, wire formats); or
  - after three review passes the targets still aren't met, or each review
    settles one target and raises another.

Any other run (`plan`, `refresh`, standalone, or a step outside the loop)
reports what remains and names no verdict, in the reply or the plan. Record
any open irreversible choice or premise collision in both
`.lf/scratch/questions.md` and the plan.

## Keeping notes readable

Keep the plan current so later steps can tell what exists and what remains.
Check that the code backs each claim of finished behavior. Keep considered
direction, run results, outside facts and the few findings that still explain
the approach, with source paths; skip casual nods and navigation chatter.
Merge duplicates, drop notes inherited from a stacked parent and cut what a
fresh read could recover.

When this step maintains Work memory, read the owning Task or Wave's
`lf memory list` and update entries by ID. See `lf help wave-session` for curation.

Edit the plan directly. Finish briefly with what changed, what remains and
any decision needed. If everything already agrees, say so.
