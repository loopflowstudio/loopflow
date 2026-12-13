Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together
to Protocol revision 34 (`x-revision: 34`, `x-min-revision: 34`; clients on
revision 33 or earlier receive `incompatible`). Rebuild any review page made with
`lf page build` before this release so its embedded protocol revision matches.

This release removes three legacy wire response shapes:

- **`work.changes` (`lf work diff <ID> --files --json`) and `work.diff` (`lf work diff <ID> --json`):**
  `task_id` is renamed to `work_id` (UUID `WorkId`), `issue_identifier` is
  renamed to `identifier`, and Machine-local `recovery_directory` is removed from
  `work.changes`. `TaskChangedFile.old_path`, `TaskDiffSnapshot.head_commit`, and
  `TaskDiffSnapshot.path` are strictly required-nullable (`null` when absent;
  omitting the key fails decoding).
- **`creation.get` (`lf server receipt <request-id> --json`):**
  Work creation receipts return `kind: "work.create"` instead of `"task.create"`.
  One additive SQLite migration updates existing `'task.create'` rows in
  `creation_receipts` to `'work.create'` automatically; no manual cleanup is
  required, and retrying a pre-upgrade `request_id` remains idempotent.
- **`work.create`:**
  The wire response omits the legacy `row` (`RoadmapTask`) snapshot and returns
  `task`, `graph`, `session_id`, `milestone`, `session`, `parent`, `worktree`,
  and `branch` directly. Read `work.show` or `machine.state` for planning and
  execution state.

Unacknowledged Desktop and iPhone creation journal entries recorded on protocol
revisions 31–33 continue to reconcile after upgrading to revision 34; pre-31
entries are no longer replayed.
