# Planning

## Words

| Word | Meaning |
| --- | --- |
| **plan** | Durable Tasks, Waves, Projects, comments, and memory for a repository |
| **Project** | One-to-one tracker container owned by a Wave (Linear Project when connected) |
| **tracker** | External issue system (Linear or Asana) — never "bridge" or "planning provider" |
| **carrier** | Hub-sync transport carrying plan records between Machines |
| **hub** | Machine that exchanges the repository's plan with spokes and contacts the tracker |
| **unsent** | Local plan fields awaiting hub acknowledgement |
| **action** | Outbound tracker write queued in `tracker_actions` |
| **event** | Inbound tracker update |
| **Work** | Repository, Wave, Project, or Task |

## Invariants

- Planning mutations (delete, complete, refile, tracker sync) never terminate local execution, delete checkouts, or move a Task's Graph position; started Tasks keep their identity, worktree, and PR across replanning.
- A Wave's Project is created synchronously on Wave bootstrap (never queued); `lf wave sync` never implicitly creates Projects.
- On lost tracker replies, record uncertainty rather than matching by title; rate-limit cooldowns pause the Home's Linear queue cleanly.
- Store code never imports tracker types; all planning field writes go through `sqlite/planning_write.rs`.

Task and Project rows own identity across trackers. A local Task gets its UUID
before placement and keeps it when created in the tracker. A Linear Task uses
the issue UUID on every Machine. An Asana Task keeps its Task ID when Asana
assigns a GID. Ticket aliases are optional. Task IDs survive repeated imports
and ticket changes.

## Shared plan through a hub

Each Machine is its own hub by default (`loopflow-model::plan`). Spokes exchange pages via `plan.apply`/`plan.changes`/`plan.watch` with increasing sender sequences; hubs assign canonical plan order and deduplicate replays transactionally.

## Tracker sync

A drain pass starts up to 20 sends or readbacks across four owners at a time.
The drain confirms an acknowledged field edit before ingesting the returned Task
or Project, so tracker formatting is accepted as the current value. Follow-up
edits to a newly created item use the accepted tracker values as their baselines.

Each Desktop `wave.sync` tick reads the Linear Team delta and drains pending
saves. A linked Wave scans its full Project inventory on first refresh and when
the saved inventory is an hour old. `lf wave sync` forces the scan. Inventory
pages hold up to 250 issues and pick up manual reorders. The delta carries edits,
comments, completions, and moves. A tracker event or an exact read confirms removal.

Each tracker shares a pooled HTTP client with a 5-second connect timeout and a
15-second timeout per request. The request timeout applies separately to each
page of a scan. Single-Task display reads fall back to saved planning after
5 seconds. Credential resolution has its own 5-second deadline.
