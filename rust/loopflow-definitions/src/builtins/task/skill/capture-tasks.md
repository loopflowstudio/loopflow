---
description: Explore an idea and file useful Tasks in the Waves they belong to, across repositories.
requires: none
action_style: exploratory
---
Turn an idea into Tasks the right Waves can pick up later.

## Explore & place

Start from the idea and conversation — don't redo settled discovery. Favor cohesive Tasks promising a clear user-visible outcome (split only where outcomes ship independently or parallelism helps; a Task doesn't need a full technical design).

Each Task belongs to one Wave (the current repo/Wave is a clue, not a limit). In each target repo, run `lf wave list --json` and `lf wave status <wave> --json` from that repo to read objectives and avoid duplicates (refine an existing Task instead of duplicating it). Before filing against specific files, check `gh pr list --json number,title,headRefName,files` and note any overlap in the brief.

## File

File as soon as intent is clear — show the brief and file it without an extra confirmation round. Each Task must stand alone: the problem, who benefits, desired outcome, acceptance check, real constraints, and open decisions (keep exact quotes apart from proposed mechanisms; a path in another checkout doesn't travel; give dependent Tasks their own excerpt, not a shared plan with a "current slice" marker).

```bash
lf task create --wave <wave> --title "<outcome>"    # brief on stdin or --notes; no --run
lf task update <issue>                              # refine an existing Task
lf --task <issue> open --link --format markdown     # link to hand back
```

Every `lf task create` makes a new Task. After an uncertain write, check `lf wave status <wave> --json` first and update if it exists; never blindly recreate. Keep partial successes and print any unfiled brief with why it failed.

Return each Task's markdown link with its repo and Wave (run `lf open '<url>'` only when asked). Filing starts nothing; stay in this conversation's repo and Wave for the next idea.
