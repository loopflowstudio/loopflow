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

## Shared plan through a hub

Each Machine is its own hub by default (`loopflow-model::plan`). Spokes exchange pages via `plan.apply`/`plan.changes`/`plan.watch` with increasing sender sequences; hubs assign canonical plan order and deduplicate replays transactionally.
