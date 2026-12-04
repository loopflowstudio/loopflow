Add a nullable `last_reviewed_at INTEGER` column to the `tasks` SQLite table via a new migration in `rust/loopflow-storage`, and add a storage read helper `list_tasks_by_last_reviewed(conn, repository_id)` in `rust/loopflow-storage` returning `(task_id, last_reviewed_at)` ordered by `last_reviewed_at DESC NULLS LAST, id ASC`, backed by an appropriate index.

Add focused unit tests in `rust/loopflow-storage`, run focused checks, and do not commit.
