# Subwaves: naming, finding, and reading them (Product · LOO-330)

Status: **Ready for review completion, 2026-09-30.** Jack Heart's completed
Infrastructure review supersedes this draft's September 28 identity assumptions.
Its accepted model is restored under LOO-354; implementation and configured proof
remain ongoing. Jack Heart confirmed sidebar nesting, breadcrumbs, and full,
relative and unique-leaf address input on September 30. Jack declined a Reads
section on the Wave page. The final scope omits unapproved CLI Reads and
Wave-page additions. Cross-design alignment remains a build prerequisite;
this review does not record a Flow navigation decision.

**Settlement check, 2026-10-05.** The review Session completed and the
`task-design` Flow finished on October 1. Both companions have since landed;
see [Companion outcomes](#companion-outcomes-verified-2026-10-05), which
supersedes this document's statements that LOO-354 is ongoing, that
Intelligence is unreconciled, and that realign depth and rename are open.
Durable conclusions are in [Product memory](../wave/product/MEMORY.md#subwave-naming-and-navigation-loo-330-reconciled-2026-10-05).

Review notes: [subwave-product-review.md](subwave-product-review.md).
Open choices: [questions.md](questions.md).

## Companion outcomes (verified 2026-10-05)

Read from `lf task status`, `lf task comment`, and `origin/main` at `8ea0bec9c`.

| Task | State | Delivery |
|---|---|---|
| Infrastructure LOO-329 | canceled | superseded; preserved at tag `backup/define-durable-subwave-identity-and-20260930` |
| Infrastructure LOO-354 | completed 2026-10-05 | #1375, `963bf8e0a`, merged 2026-10-01 |
| Intelligence LOO-331 | completed 2026-10-01 | #1378, `237d76c49` |

Where shipped behavior differs from the text below:

- **Root of the chain.** Repository-root `MEMORY.md` comes before every Wave
  and is also read with no Wave selected (Jack Heart, September 30, on LOO-354:
  "its sort of like getting the parent memory of a subwave"). This design said
  the chain starts at the top Wave.
- **Budget.** Repository, ancestor and selected Wave memory share one budget
  (16,000 tokens, 128 KiB by default); oversized files become linked excerpts
  and `lf context` reports each file's share. That answers the "child prompts
  grow" concern mechanically; no measurement was taken here.
- **Realign depth.** Immediate children, including directories with a
  `MEMORY.md` and no `GOAL.md` or registry entry; deeper when relevant; unread
  coverage stated. A memory-only directory is curated by its parent's realign
  but is still not a Wave, which matches this design.
- **Rename.** Moving a directory with its `id:` frontmatter preserves identity,
  Project and Task links. No rename command exists; "deferred commands" below
  means that, not deferred identity preservation.
- **Intelligence.** The September 28 draft's held scopes, child index and union
  reads did not ship. The supervising session's LOO-331 steer says the design
  "was approved in review" and "Jack waived review" of the build; that is the
  recorded basis, not a transcript read here. The conflict noted below is
  resolved by the shipped outcome, in this design's favor.

Still unbuilt and unowned by any Task: list nesting with full addresses,
relative and leaf selectors, sidebar nesting, breadcrumbs. On the installed
`lf` (October 5): `./release` → `invalid Wave slug`; `release` and
`infrastructure/release` → not registered on this Home; `lf wave list` is a
flat table. `lf wave list --json` exposes `parent_wave_id`, no derived address,
so the shared wire shape is still to agree. Release's Linear Initiative, Task
transfers and installed schedule remain Infrastructure follow-ups per #1375.

The linked `loopflow.subwaves-nested-waves-with-their` checkout no longer
exists; its design links below are dead. `docs/waves.md` on main is the
current statement of the Infrastructure model.

## Why this exists

Jack requested coordinated exploration of subwaves and expressive memory
addresses. The motivating file, `wave/infrastructure/release/MEMORY.md`, was
outside ordinary prompt inclusion. Infrastructure now owns making release a
Wave and composing its ancestors' files. Product owns making that understandable:
name the Wave, find it, and choose where a finding belongs. Context provenance
stays with the assembled prompt and recorded Run, without a new Reads surface.
This supports the desktop's usefulness; a design walkthrough alone does not
prove the chapter's sustained desktop-use or reliability KRs.

## Foundation from Jack's Infrastructure review

The historical review is `ded3dd02a:scratch/subwave-identity-review.md`.
The restored [Infrastructure design](../../loopflow.subwaves-nested-waves-with-their/scratch/define-durable-subwave-identity-and.md)
and [implementation assumptions](../../loopflow.subwaves-nested-waves-with-their/scratch/subwave-questions.md)
were read on September 30. These are local records, not verification of live
Task or release state.

- A Wave retains an ID, a one-segment name, and its parent's ID. Release's
  name is `release`; its derived address is `infrastructure/release`.
- A subwave is a Wave with its own objective, plan, Tasks and schedule. A
  directory containing only memory does not automatically become one.
- The directory follows the parent: `wave/infrastructure/release/`. Discovery
  reconciles directory parentage. Infrastructure owns identity preservation.
- A Task reaches its Wave through its Project by ID. Product does not add a
  second binding or expose a Project navigation tier.
- Ordinary Runs read every top-level `.md` in each ancestor and their own
  directory, root first, from the executing checkout. No children or siblings.
  `GOAL.md` remains the Wave file; memory is an ordinary Markdown file.
- Parent `realign` explicitly reads child files for curation. That does not
  make descendants ambient context for every Run. Reading depth remains open.
- Renaming a parent preserves its and its children's identities. Release's
  address changes to `infra/release`; its local name stays `release`. Recorded
  Run history is not rewritten.
- Release becomes the prototype Wave. Installed planning and schedule changes
  belong to Infrastructure after landing, not to this Product review.

Jack deferred desktop work in the Infrastructure review, then explicitly included
sidebar nesting and breadcrumbs in this Product design on September 30.

## Walkthrough

```
$ lf wave list
infrastructure
  infrastructure/release
product
intelligence
```

Jack selects the indented `release` row under Infrastructure. A release Task's
breadcrumb reads `loopflow › infrastructure › release › LOO-400`; each Wave
segment opens that Wave. `lf wave status infrastructure/release`, relative
`./release` from Infrastructure, and unambiguous `release` select the same Wave.

Jack reads `wave/infrastructure/release/MEMORY.md`, edits a release-specific
finding there, and commits the ordinary file change. A finding useful across
Infrastructure belongs in `wave/infrastructure/MEMORY.md`. A finding owned by
another Wave is linked to its real Markdown file and heading.

## Addressing

**All three input forms confirmed by Jack Heart, 2026-09-30.**
Use the complete derived address wherever a Wave selector is
accepted, including `--wave`, `--as wave:`, and `lf wave status`. Commands echo
and display this address; durable records keep their existing ID references.

| Input | Example | Resolution |
|---|---|---|
| Full address | `infrastructure/release` | Exact address in the selected repository |
| Relative address | `./release`, `..` | Relative to the explicitly selected or ambient Wave |
| Leaf name | `release` | Exact root Wave first; otherwise unique leaf match |

Relative input without a Wave reports that context is missing and offers full
addresses. Multiple leaf matches list the candidates and make no selection.
Successful shorthand echoes `release → infrastructure/release`. Persist the
resolved identity, never the shorthand. Shared resolution belongs in `lf`,
not in app-specific matching.

An ordinary Markdown memory link names the file:
`wave/infrastructure/release/MEMORY.md#observed-chain` (relative to repo root).
A link inside another document is relative to that document. The earlier
`infrastructure/release#observed-chain` example omitted the file; it is not a
working Markdown destination without a resolver. No such resolver is proposed.
Outside the repository, use a repository-qualified file URL for a clickable
reference. Cross-repository CLI selector syntax is not settled by this design.

## Explaining inclusion and ownership

Keep the source Wave address and file path recognizable in assembled context,
with a short hint about which memory belongs to the selected Wave. Follow
Infrastructure's existing curation hint; exact label wording is not a new
Product feature. Provenance does not impose filesystem permissions. Intelligence
owns historical inclusion evidence; today's files cannot establish what a past
Run read. No CLI or app Reads section is in scope.

Curation guidance for implementation: write a finding in the narrowest Wave where it
is useful. Move shared lessons to a common ancestor when its wider audience
benefits; do not mechanically promote every finding two siblings happen to use.
Parent `realign` reads child files deliberately and reconciles findings without
copying whole memories upward. Ordinary edits remain ordinary repository work.

## Discovery and app presentation

Indent subwaves in `lf wave list`, printing full addresses. JSON uses the
existing parent identity and a derived address. Agree the exact shared wire
shape with Infrastructure before implementation; update mirrors and fixtures
together. This is the CLI counterpart of the confirmed navigation scope.

**Desktop scope confirmed by Jack Heart, 2026-09-30:**

- Reuse the Wave row, with children indented and the last segment as its label.
- Breadcrumb: `loopflow › infrastructure › release › LOO-400`; Wave segments
  open their own pages.
- Keep Task and Session behavior; their breadcrumbs carry the Wave ancestry.

The Wave page has no Reads section. Jack Heart declined that addition during
Product review: "I dont think we need reads exactly". Closing the design also
omits the unapproved CLI Reads and separate Wave-page Subwaves list. These are
editorial scope reductions, not additional decisions attributed to Jack.
The existing Wave page remains; the sidebar and breadcrumb provide navigation.

No separate memory browser, memory command, memory index, or Project tier.
Wave creation and rename operations remain Infrastructure's responsibility.
This design adds no blanket rule that agents may never create Waves.

## Rename and recovery

After Infrastructure renames the parent, current navigation presents
`infra/release` for the same child. Old recorded Run addresses remain historical.
Do not promise aliases or automatic link rewriting: rename/reparent commands
are deferred in the Infrastructure design. Markdown links must be checked after
a directory move; links wholly within the moved subtree usually retain their
relationship, while links across its boundary may need editing.

Ambiguous shorthand never chooses the first or nearest match. A missing address
reports the miss and available candidates without creating a Wave or changing
its parent. Context gathering does not fall back to main's files when the selected checkout
is missing content.

## Boundaries and remaining coordination

| Owner | Responsibility |
|---|---|
| Infrastructure LOO-354, successor to LOO-329 | IDs, parents, discovery, derived addresses, shared gathering, release prototype and moves |
| Intelligence LOO-331 | Context allocation and recorded evidence explaining actual Run inclusion |
| Product LOO-330 | Address input experience, discovery, curation guidance and app navigation |

Intelligence's local September 28 draft still uses held scopes, child indexes,
and union reads. Those conflict with Jack's later review. Reading that draft
does not establish alignment; its owner must reconcile it. No companion worker
has been launched or messaged in this session.

No further Product scope question remains. Resolver recovery details, row reuse
and shared wire fields are implementation choices within this design. The
Intelligence reconciliation and Infrastructure's shared identity contract must
be resolved before dependent implementation; no second gatherer or identity
model should be built to bypass that coordination.

The cost of a full Wave for release was resolved by Jack's prototype decision.
Ancestor inclusion still makes child prompts larger until broad parent memories
are curated. No new token measurement was performed in this review.

## Proof and forbidden near-misses

This Task finishes with Jack's Product review and a coherent vocabulary across
all three designs. The review alone does not claim implementation acceptance.

For the build:

- In one fixture checkout, list shows release under Infrastructure; all three
  selector forms reach the same Wave and release Tasks retain the correct binding.
- Consume the shared composition proof: a second checkout with different memory
  proves launch uses that checkout. Child, sibling and unrelated files stay
  absent from ordinary Runs. This is companion evidence, not a new Product reader.
- Exercise unique, ambiguous, root-name collision,
  relative-with-context and missing-context cases through the shared resolver.
- Rename evidence preserves the child's ID and history while current addresses
  change; Product consumes Infrastructure's proof rather than owning migration.
- Jack finds release nested under Infrastructure in the configured app and
  navigates both Wave breadcrumb segments, with retained Sessions. No Wave-page
  Reads section is part of the build or its acceptance.

A silent ambiguity resolution, main-only context,
rewritten history, or duplicate client-side identity model does not count.

## Next useful action

Jack completes this review through the existing Session. The following Flow
step consumes these notes and owns navigation. Reconcile the Intelligence
contract and verify Infrastructure's shared interfaces before a build; do not
re-open the superseded name-as-identity or memory-only-scope proposals as if
still accepted. No implementation or publication occurred in this review.
