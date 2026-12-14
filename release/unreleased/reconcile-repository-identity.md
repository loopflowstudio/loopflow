When a repository's plan was stamped with two `RepositoryId`s across a hub and
spoke (both checkouts hold overlapping Work IDs under different repository IDs),
repair an offline copy of the diverged store with `lf repo reconcile` before
rebinding:

1. Read each checkout's repository ID with `lf repo` on both Machines and take
   consistent SQLite snapshots with `sqlite3 ~/.lf/loopflow.db ".backup <path>"`
   (`lf repo reconcile` refuses the active `$LF_HOME/loopflow.db`).
2. Preview with `lf repo reconcile --db <copy> --peer-db <peer-copy> --from <source> --to <target> --dry-run`,
   then apply with `--backup <backup-path>` (no `--dry-run`). The command
   requires at least one shared non-root Work ID under `<target>` in `--peer-db`
   with zero `<source>` Work IDs under another repository or Personal; two
   independently grown plans share no Work IDs and are rejected rather than
   merged.
3. Stop the local server on the repaired Machine, swap the reconciled copy into
   `~/.lf/loopflow.db` (removing stale `-wal`/`-shm` sidecars from the old
   file), restart the server, run `lf repo --bind <target>` in the checkout to
   refresh its Git locator without resetting Work, and run `lf machine hub sync`
   on each spoke so incremental sync converges.
