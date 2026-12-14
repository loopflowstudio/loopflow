When a repository's plan was stamped with two `RepositoryId`s across a hub and
spoke (both checkouts hold overlapping Work IDs under different repository IDs),
repair an offline copy of the diverged store with `lf repo reconcile` before
rebinding:

1. Read each checkout's repository ID with `lf repo`. Stop writers on both
   Machines before making snapshots for replacement. Keep them stopped
   through verification. Use SQLite `.backup` in private directories.
   `lf repo reconcile` refuses the current Machine's `$LF_HOME/loopflow.db`.
2. Preview with `lf repo reconcile --db <copy> --peer-db <peer-copy> --from <source> --to <target> --dry-run`,
   then apply without `--dry-run`. The backup defaults to the resolved database
   filename plus `.pre-reconcile`. Use `--backup <unused-path>` to choose
   another location. Existing backups are never overwritten. The command
   requires at least one shared non-root Work ID under `<target>` in `--peer-db`
   with zero `<source>` Work IDs under another repository or Personal; two
   independently grown plans share no Work IDs and are rejected rather than
   merged.
3. Keep the original database and its SQLite sidecars together for rollback.
   Use SQLite `.backup` to put the repaired copy at the original path,
   verify it, then restart. Run `lf repo --bind <target>` in the repaired
   checkout and `lf machine hub sync` on each spoke. See the recovery
   procedure in `docs/work.md` before replacing any store.
