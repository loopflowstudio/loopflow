Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together
to protocol revision 35. Older clients receive `incompatible`. Rebuild existing
review pages with `lf page build` to update their embedded revision.

- **Checkout diffs.** For `lf work diff <ID> --json` and its `--files` variant,
  read `work_id` and `identifier` in place of `task_id` and `issue_identifier`.
  `work.changes` drops `recovery_directory`. Keep explicit nulls for
  `files[].old_path` in `work.changes` and `head_commit` and `path` in `work.diff`.
- **Receipt lookup.** `lf server receipt <id> --json` and `creation.get` now
  report `work.create` for Work creation. SQLite updates existing `task.create`
  receipts automatically. Keep the original request ID when retrying.
- **Work creation.** `work.create` no longer returns `row`. Open the conversation
  from `session` and read planning or execution details from `work.show` or
  `machine.state`.

Loopflow Mobile can recover unconfirmed Work creations saved on revisions 32
through 34. Earlier phone drafts used checkout paths and cannot be replayed.
