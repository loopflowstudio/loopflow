# Open choices and evidence (LOO-330)

2026-09-30. [Current design](design-subwaves-and-expressive-memory.md).
[Review notes](subwave-product-review.md).

## Product review disposition

No further Product scope question remains. Closing the design omits the
unapproved CLI Reads and Wave-page Subwaves list instead of making them new
requirements. These are editorial reductions, not separate approvals by Jack.

## Confirmed in this Product review

Jack Heart included sidebar nesting and breadcrumbs on September 30:
"yes, include sideba and breadcrumb". This resolves desktop navigation scope.

Jack also confirmed full, relative and unique-leaf address input:
"yeah i tink all 3 forms is good". Ambiguous leaf input lists candidates
without choosing; successful shorthand resolves to the full address.

Jack declined the proposed Wave-page Reads section:
"I dont think we need reads exactly". Removed it from the design and app
acceptance. The underlying context composition rule is unchanged.

## Resolved by the later Infrastructure review

Keep Wave IDs and parent IDs, derive addresses, retain `GOAL.md`, use the Run's
checkout, and make release a real Wave as the prototype. Parent `realign`
explicitly reads child files; ordinary Runs do not. `realign` replaces the
retired curation skills named in the earlier Product draft. These decisions
come from `ded3dd02a:scratch/subwave-identity-review.md`, not new approval in
this conversation.

## Settlement check, 2026-10-05

The "Remaining coordination" list below is the September 30 state. Current:

- LOO-354 landed as #1375 and LOO-331 as #1378; both Tasks are completed.
  Intelligence's held scopes, child index and union reads did not ship.
- Realign depth is settled in the shipped skill: immediate children, deeper
  when relevant.
- Still open: the shared JSON field for a derived address. Main exposes only
  `parent_wave_id`.
- The restored Infrastructure checkout is gone too; read `docs/waves.md` on main.
- Assumption recorded for this pass: completing the review Session, with each
  scope item confirmed in Jack Heart's words, satisfies the directive's
  "review-design with Jack Heart before implementation". No sentence from Jack
  approves the design as a whole, and `task-design` has no deciding step.
- Assumption: the Product build needs a new Task. None exists; none was filed.
- `lf sync --plan` classifies this branch as `generated_only → reset_to_base`
  while it holds only scratch. Main no longer tracks `scratch/`. The memory
  section added today is the branch's one durable change.

## Remaining coordination

- Infrastructure's accepted design is restored under LOO-354; source evidence
  does not prove its implementation complete or the release split applied.
- Intelligence's local draft predates the final Infrastructure decisions and
  still includes held scopes, a child index and union reads. Alignment is open.
- Shared derived-address fields and descendant depth for parent `realign`
  require coordination. Neither needs a second context gatherer.
- The original linked Infrastructure checkout no longer exists. The restored
  design is at `../../loopflow.subwaves-nested-waves-with-their/scratch/define-durable-subwave-identity-and.md`.
- No fresh token measurement, live PM read, or companion-worker message was
  performed. The supplied Task/chapter snapshots remain the planning context.
