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

With a fresh `scratch/concept-review.html`, work from its findings. Before
implementation, the review itself is what was learned. Without a fresh review,
look once for a simpler shape or a concept, type or path the design can drop.

**Is the plan still right?** Recover the outcome and constraints from the
conversation, review feedback, plan and code. Ask for the specific decision
when intent is missing. Correct mistaken assumptions in `scratch/plan.md`
and delete steps that no longer apply. Keep promised behavior that is still
missing. Keep considered direction and deliberate trade-offs in the plan, and
name any choice still open.

Give each finding a place:

- Correct the plan and any clear user-docs mismatch under `docs/` or in a
  `README.md`. Record the docs fix in the plan. Never downgrade a newer
  architecture doc to match a legacy name that the review flagged as a
  collision.
- Queue every other in-scope change for `implement`, including small code or
  test fixes, conceptual rework and missing promised behavior.
- List separate outcomes under `## Deferred findings` with what each would
  take. `ship-review` reads them there. Put new ideas in `scratch/questions.md`.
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

Only a step whose message says it decides a loop returns a verdict:

- Return `blocked` and raise for human feedback when:
  - `concept-review` surfaces a premise collision or asks to revisit a prior
    constraint whose resolution changes what ships;
  - progress needs a design choice that can't be undone once shipped (public
    names, setup, schemas, wire formats); or
  - repeated outer passes fail to converge (past ~3 review passes without
    settling, stop and escalate instead of spinning).
  Say clearly what the choice or stall is.
- Return `iterate` for any remaining in-scope implementation fix. Name the
  next pass so `implement` makes the fix and `concept-review` reviews it.
- Return `advance` when no implementation work remains.

Any other run (`plan`, `refresh`, standalone, or a step outside the loop)
reports what remains and names no verdict, in the reply or the plan. Record
any open irreversible choice or premise collision in both
`scratch/questions.md` and the plan.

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
