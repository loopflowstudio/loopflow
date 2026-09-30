# Review-design notes: subwaves, Product (LOO-330)

2026-09-28, interactive review with Jack Heart. Ended with the Task gated on LOO-329.
Design: [design-subwaves-and-expressive-memory.md](design-subwaves-and-expressive-memory.md).
Kickoff draft under review: commit `e15e3a03f`.

## Feedback from Jack Heart

- Asked to read the LOO-329 discussion and "figure out how to focus this on
  the product part, not the infra part", and to "incorporate my direction from
  there".
- Direction taken from the
  [LOO-329 review notes](../../loopflow.define-durable-subwave-identity-and/scratch/subwave-identity-review.md):
  Wave name is identity with no surviving renames; subwaves are Waves;
  `task.wave = task.project.wave`; a Run reads its own and its ancestors'
  top-level Wave files, no children, no siblings.

- "i think we should probably gate this on the infra task for now". The
  Product design waits for LOO-329.

## Design changes made

| Kickoff | Now |
|---|---|
| Scope, held, operated | Removed. A subwave is a Wave. |
| Task placement at a scope | Removed. The Task's Wave is its Project's. |
| Child index and `--union` | Removed. A parent's prompt has no child content. |
| Moved notices, link rewriting, `lf memory check` | Removed. Rename is a new Wave. |
| `lf memory ls / show` | Removed. Tree in `lf wave list`, Reads in `lf wave status`. |
| Three roles | Two labels: own, inherited. |
| Task page scope chip | Removed. The breadcrumb carries the Wave. |
| Identity, storage, and boundary tables | Moved out. LOO-329 and LOO-331 own them. |

Kept: the name grammar, relative and leaf input, ambiguity resolving to
nothing, the placement rule, sidebar nesting, breadcrumb segments.

Corrected: relocation carries registry children only, not path-nested ones.

## Unresolved

Every Product proposal in the design is unconfirmed. See
[questions.md](questions.md).

## Next useful action

Finish the LOO-329 review. Then re-read this design against the accepted
Infrastructure model and take Jack's answers to the seven questions, starting
with whether a full Wave is the right cost for a place to put findings. No
Linear dependency between LOO-330 and LOO-329 was recorded in this session.
