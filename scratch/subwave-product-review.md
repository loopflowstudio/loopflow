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

## Resumed review, 2026-09-30

The preceding September 28 sections describe the earlier review, not the
current design. No new Product choices have yet been confirmed by Jack.

Read the later Infrastructure review at
`ded3dd02a:scratch/subwave-identity-review.md` and its restored
[LOO-354 design](../../loopflow.subwaves-nested-waves-with-their/scratch/define-durable-subwave-identity-and.md).
The old linked checkout is absent. Infrastructure's notes record Jack reopening
that work after LOO-329 was abandoned; live provider state was not queried.

Reconciled [the Product design](design-subwaves-and-expressive-memory.md):

- Restored durable IDs and parent IDs; full paths are derived addresses.
- Replaced retirement-on-rename with preserved identity and unchanged history.
- Recorded own-checkout composition, `GOAL.md`, release as the prototype, and
  explicit child reads during parent `realign`.
- Removed retired curation skill targets and the invented human-only creation
  rule. Provenance hints do not impose a new write-permission boundary.
- Corrected memory links to include the actual Markdown filename.
- Distinguished prospective status Reads from historical Run evidence.
- Kept desktop changes and shorthand as unconfirmed Product proposals.

The Intelligence draft still contains held scopes, child indexes and union
reads. Three-design alignment is therefore not established. The original
Product gate cannot be treated as a code-delivery receipt.

Next useful action: Jack reviews CLI versus desktop scope, then address input
and inclusion labels. Preserve that feedback here and update the design as
choices land. This review records no Flow navigation decision and is not yet
marked ready.

### Product navigation scope confirmed

Jack Heart: "yes, include sideba and breadcrumb".

Updated the [design](design-subwaves-and-expressive-memory.md) to include nested
Wave sidebar rows and ancestry breadcrumbs in the build scope and required
configured-app proof. Wave-page Subwaves/Reads and input shorthand remain
proposals. Next useful action: settle address input, then remaining presentation
choices. No implementation or Flow navigation decision follows from this reply.

### Address input confirmed

Jack Heart: "yeah i tink all 3 forms is good".

Confirmed full addresses (`infrastructure/release`), relative addresses
(`./release`, `..`), and unique-leaf shorthand (`release`) in the
[design](design-subwaves-and-expressive-memory.md). Ambiguous shorthand lists
candidates without selecting one. Shorthand coverage is now required build
proof. Next useful action: settle Wave-page presentation and inclusion labels.

### Wave-page Reads removed

After an explanation of the proposed Subwaves and Reads sections on the Wave
page, Jack Heart said: "I dont think we need reads exactly".

Removed the Wave-page Reads section and its app acceptance requirement from
the [design](design-subwaves-and-expressive-memory.md). Sidebar nesting,
breadcrumbs and all three address forms remain confirmed. Context composition
is unchanged. CLI Reads and a separate Wave-page Subwaves list remain
unconfirmed; this reply does not approve either. Next useful action: simplify
the remaining proposal around the confirmed navigation and addressing scope.

### Final scope and handoff

Jack asked: "ok. anythign else?" No further Product scope question remains.
The final design contains the confirmed nested sidebar, ancestry breadcrumbs,
and full/relative/unique-leaf address input. Wave-page Reads is removed at
Jack's direction. The unapproved CLI Reads and separate Wave-page Subwaves
list are also omitted as editorial simplifications, not as additional decisions
attributed to Jack. Context inclusion and ordinary Markdown editing remain.

Review findings corrected before handoff: the earlier draft conflated names
with identity, described an invalid memory link without a filename, imposed
an unrequested write restriction, and added a second context-explanation UI.
The current design resolves those issues. `git diff --check` checks formatting;
no implementation tests apply to this documentation-only review.

Remaining work: reconcile Intelligence's stale draft and verify Infrastructure's
shared identity/address interfaces before dependent implementation. No claim of
three-design alignment or implementation completion follows. Next useful action:
Jack completes the existing Session; the following Flow step owns navigation.
This review records no Advance or Iterate decision.

## Settlement check, 2026-10-05

Headless pass requested by the Product Wave. No conversation with Jack
occurred; nothing here is new approval.

Evidence read:

- `lf task status LOO-330`: Linear state `unstarted`, local status `ready`,
  execution idle, "Flow task-design finished; no further steps are scheduled".
  Latest event `flow_finished`, October 1 01:03 UTC, carrying the handoff
  summary above. PR 1 is unpublished. The only Linear comment is Jack's
  September 28 kickoff steer.
- `task-design` is kickoff → review-design (human). Its finish means the
  review Session was completed. It records no Advance/Iterate.
- LOO-354 completed (#1375), LOO-331 completed (#1378), LOO-329 canceled.
  Differences from the reviewed design are listed in the design's
  [Companion outcomes](design-subwaves-and-expressive-memory.md#companion-outcomes-verified-2026-10-05).

Jack's quoted confirmations in this file were not re-verified against a
transcript; they are this file's own contemporaneous record, committed here
for the first time.

Durable conclusions moved to `wave/product/MEMORY.md`. Next useful action:
Jack decides whether to file the Product build Task and land or abandon this
branch; see the run report.
