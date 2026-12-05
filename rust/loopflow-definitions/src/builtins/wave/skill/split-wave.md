---
requires: the parent Work selector
produces: named children with clear scopes
---
Split a named area into independent workstreams. The parent keeps its history and finishes active work.

The numeric argument sets how many children to create (default 2). Keep the parent's intent.

1. Read the parent with `lf work status <parent> --json`, `lf work list --work <parent> --tree`, and `lf memory list --work <parent>`.
2. Find independent outcomes and write a brief for each, with clear scope, success criteria, and boundaries. Record ambiguous placement in `.lf/scratch/questions.md`.
3. Create each child with `lf work create --parent <parent> --name <child> --description -`, passing its brief on stdin. Each child inherits settings and memory. Create a tracker Project only when requested.
4. Place unstarted Work with `lf work update <item> --parent <parent>/<child>`. Leave active work in the parent until it finishes.
5. Check the tree and each child's brief with `lf work list --work <parent> --tree` and `lf work status <parent>/<child>`.
