# Planning

## Words

| Word | Meaning |
| --- | --- |
| **plan** | A repository's Work tree, links, comments, and memory |
| **Work** | A node in the plan, identified by a stable Work ID and placed under a parent Work. The repository is the root. |
| **Project** | A tracker container linked to Work. During the schema transition, the legacy Project row still supplies a destination for tracker actions. |
| **tracker** | External issue system (Linear or Asana) — never "bridge" or "planning provider" |
| **carrier** | Hub-sync transport carrying plan records between Machines |
| **hub** | Machine that exchanges the repository's plan with spokes and contacts the tracker |
| **unsent** | Local plan fields awaiting hub acknowledgement |
| **action** | Outbound tracker write queued in `tracker_actions` |
| **event** | Inbound tracker update |

## Invariants

- Planning mutations (delete, complete, refile, tracker sync) never terminate local execution, delete checkouts, or move a Task's Graph position; started Tasks keep their identity, worktree, and PR across replanning.
- An explicit Project request creates the tracker Project synchronously. Wave bootstrap, refresh, and issue delivery use existing links.
- On lost tracker replies, record uncertainty rather than matching by title; rate-limit cooldowns pause the Home's Linear queue cleanly.
- Store code never imports tracker types; all planning field writes go through `sqlite/planning_write.rs`.

Work owns its identity. Tracker links carry external IDs and optional ticket
identifiers. New filings use a bare UUID stamped at filing time. Linear uses
that UUID for the issue ID and Asana stores it as the task's external GID. A
Machine discovering the item through the tracker recovers the same Work ID.
The stamp distinguishes new filings from earlier tracker items, which keep
their existing `task_` identities. Repeated imports and ticket changes preserve
the Work ID.

The planning writer saves the linked Project's summary, description, status, and
rank on its Work. Its tracker name, slug, and URL belong to the WorkLink.
A completed tracker Project leaves its Work addressable by name until the Work
records its ending. For Linear, the summary maps to `description` and the full
description maps to `content`. `parse_project_document` preserves earlier
`## KRs`, `## Metric targets`, and `workflow:` sections when the description changes.

## Shared plan through a hub

Each Machine is its own hub by default. Spokes send pages through `plan.apply`
with increasing sender sequences and read `plan.changes` with a separate
hub-assigned cursor. The hub assigns plan order and deduplicates replays in the
transaction that saves the receipt. Every Plan Sync read and write, including
the `plan.watch` notification, checks that the store's planning epoch
(`plan_epoch.protocol_version`) matches the build's `PLAN_PROTOCOL_VERSION`.
Pages and repository cursors carry the same version on the wire. A mismatch
refuses the operation before any row, cursor, staged page, or receipt changes.
Ordinary store opens and diagnostic carrier reads stay permissive. Rebinding a
checkout to another repository ID resets that path's hub carrier cursor. An
import in flight for the previous ID cannot commit its cursor after that reset.

[Hub protocol 2](../../rust/loopflow-model/src/plan.rs) exchanges `Work`,
`WorkLink`, `WorkMemory`, and `Comment` records with a `kind`, `id`, and typed
`fields`. Ingress decodes the whole page before touching storage: a record
whose ID or fields do not match its kind (or with empty or repeated fields)
refuses the entire page naming kind and ID, while stateful conflicts (unknown
parent, cycle, name collision, another repository's Work) remain per-record
`not_taken` skips. Comment IDs retain both UUIDs and numeric Asana story IDs.
Parent and memory owner fields carry Work IDs, including the root ID for
repository memory. WorkLink carries the external binding. Moving a link
keeps its ID, while relinking records the old link's removal and creates a new
one. Work carries the planned branch and last published pull request. Checkout
paths, checked-out branches, pins, and pending completion requests stay on the
Machine that holds them.

A named Work at the same address adopts the hub's ID. The spoke ends its former
Work with a successor and moves open children, memory, settings, pins, and
links in the import transaction. Running Graphs keep their Task IDs. The Wave
row carries the address and retirement for released readers and foreign keys
during the schema transition.

## Tracker sync

A drain pass starts up to 20 sends or readbacks across four owners at a time.
The drain confirms an acknowledged field edit before ingesting the returned Task
or Project, so tracker formatting is accepted as the current value. Follow-up
edits to a newly created item use the accepted tracker values as their baselines.
Issue creation takes its Project from the closest ancestor with a link to that
tracker. A delta that confirms this Project preserves local nesting. A known
remote parent issue takes precedence over Project placement.

Desktop planning rows carry the direct Work parent, nearest named Work, and
effective links. The link's owning Work and tracker identify the reorder
group. When there is no Project link, the nearest named Work or repository
root supplies that group.

Each Desktop `wave.sync` tick reads the Linear Team delta and drains pending
saves. A linked Wave scans its full Project inventory on first refresh and when
the saved inventory is an hour old. The Desktop Wave refresh can force the scan. Inventory
pages hold up to 250 issues and pick up manual reorders. The delta carries edits,
comments, completions, and moves. A tracker event or an exact read confirms removal.

Each tracker shares a pooled HTTP client with a 5-second connect timeout and a
15-second timeout per request. The request timeout applies separately to each
page of a scan. Single-Task display reads fall back to saved planning after
5 seconds. Credential resolution has its own 5-second deadline.
