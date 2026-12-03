---
requires: a reviewable change
produces: merged PR, or exact-head auto-merge requested with --no-wait
---
Land the current change with `lf land`.

Check the outcome wanted, the diff and what was run against it, and fix
readiness gaps first. Landing clears the files this branch added under
`scratch/`, so first move into the PR copy what the code and git history can't
tell a later reader: considered direction that shaped it, what a run showed, and
checks that can only run after merge. Leave unrelated work out.

```bash
lf land            # watch until merged, repairing failing CI
lf land --no-wait  # arm exact-head auto-merge and return
```

`lf land` commits, clears added scratch files, syncs, publishes and requests
auto-merge for the exact head. It writes the PR copy itself; pass a title or
body only to override on purpose, then read the PR for claims the work doesn't
back. Don't repeat its Git or GitHub steps or start a second watcher.

`lf land` watches its PR and repairs failing CI until it merges, closes,
hits a blocker or is interrupted. On interruption GitHub keeps auto-merge
armed. Rerun `lf land` to retry a held blocker or resume watching. An
already-merged PR succeeds at once.

If sync or CI fails, follow the recovery it names in this checkout and retry.
Report a merge only from GitHub and Task completion only from
`lf task status`; merging doesn't complete a Task. For a reviewer's merge
click, use `lf submit` instead.
