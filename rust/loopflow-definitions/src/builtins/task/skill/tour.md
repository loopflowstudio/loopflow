---
requires: a change someone is about to read
produces: .lf/scratch/tour.yaml, the order to read the change in and what to skip
action_style: procedural
---
Write the reading order for this change so whoever opens the diff starts where it makes sense.

Read the entire change first: in a Task, `lf work diff <ID> --files` and `lf work diff <ID>` (continuing truncated files via `lf work diff <ID> <path>`); outside a Task, `git diff` against base.

Order for understanding — docs and outcome first, then data model and public APIs, then logic, then tests, generated files last — leading with whichever file makes the rest click. Hide only mechanical noise (rename fallout, regenerated snapshots, lock files), never anything a reviewer should judge.

Replace `.lf/scratch/tour.yaml` whole:

```yaml
at: <full `git rev-parse HEAD` when read>
first:
  - path: <file, or folder ending in />
    why: <what it holds, under ten words>
hide:
  - path: <file or folder>
    why: <why it is safe to skip>
```

List only files that need a custom place (omitting `why:` continues under the entry above). A tour is stale once `HEAD` differs from `at:`. Change nothing else.
