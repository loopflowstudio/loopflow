Hotfix the `lf` installed on this Machine, then carry the fix to `main`.

## Limits

- Code paths only — **no schema changes**. Verify zero diff under `rust/loopflow-storage/src/migrations`.
- Never write directly to live `~/.lf/loopflow.db`; reproduce and measure on an APFS clone (`cp -c`).
- Public release runs cut from `main`. Carry the local hotfix there before releasing it.

## Procedure

1. Read `source_revision` from `~/.lf-machine/install/active.json` and create a worktree on that commit (`git worktree add -b hotfix/<version>-<slug> ../loopflow.hotfix-<slug> <source_revision>`).
2. Reproduce and measure on a `cp -c` APFS clone of `~/.lf/loopflow.db` + `-wal` using real rows (`EXPLAIN QUERY PLAN`, `.timer on`).
3. Implement, run focused tests with `LF_*` unset, and verify `git diff --stat <source_revision> -- rust/loopflow-storage/src/migrations` is empty.
4. Build and promote atomically (CLI + Desktop bundle together if Desktop changed), verify `lf self install promote --preview`, then roll over stale processes.
5. Cherry-pick the fix onto `main`, open a PR, and check whether any `preview` candidate or in-progress `release.yml` run (`gh run list --workflow release.yml --branch main`) lacks the fix.
