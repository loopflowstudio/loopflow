---
description: Explore an idea and file useful Work under the outcomes it supports, across repositories.
requires: none
action_style: exploratory
---
Turn an idea into independently deliverable Work in the right repositories.

## Explore & place

Start from the idea and conversation — don't redo settled discovery. Favor cohesive Tasks promising a clear user-visible outcome (split only where outcomes ship independently or parallelism helps; a Task doesn't need a full technical design).

In each target repository, read `lf work list --named --json` and use the address from `.task.identifier` to read the area's brief with `lf work status <area> --json` and its descendants with `lf work list --work <area> --json`. Refine existing Work when it covers the same outcome. Before filing against specific files, check `gh pr list --json number,title,headRefName,files` and note overlap in the brief.

## File

File as soon as intent is clear — show the brief and file it without an extra confirmation round. Each Task must stand alone: the problem, who benefits, desired outcome, acceptance check, real constraints, and open decisions (keep exact quotes apart from proposed mechanisms; a path in another checkout doesn't travel; give dependent Tasks their own excerpt, not a shared plan with a "current slice" marker).

```bash
lf work create "<outcome>" --parent <area> --description -  # brief on stdin
lf work update <issue>                              # refine an existing Task
lf --work <issue> open --link --format markdown     # link to hand back
```

Every `lf work create` makes a new Task. After an uncertain write, check `lf work list --work <area> --json` first and update if it exists; never blindly recreate. Keep partial successes and print any unfiled brief with why it failed.

Return each Task's markdown link with its repository and parent (run `lf open '<url>'` only when asked). Filing starts nothing; stay in this conversation's repository and parent for the next idea.
