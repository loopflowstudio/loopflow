# Update clients and servers together for protocol 61

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Older clients receive `incompatible` at handshake.
No SQLite migration or manual cleanup is required.

- Send a full Work ID or `null` in `work_id` on `harness.catalog` and
  `creation.get`. Tracker identifiers such as `LOO-1` return `invalid`.
  The same ID rule applies to `lf server receipt --task`.
- The schema uses `WorkId` for `CreationReceipt.task_id`,
  `WorkLinkTarget.repo_id`, `WorkLinkTarget.task_id`, and `TurnFork.work`.
- Include every field on link targets and on `work.create` answers and their
  Tasks. Decoders accept explicit `null` for nullable fields and reject
  missing keys.
