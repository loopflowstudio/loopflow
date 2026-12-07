Upgrade `lf`, Loopflow Desktop, and the iPhone app together, and restart the
server on each registered Machine. Protocol revision 23 consolidates Work,
execution status, and multi-Machine readings:

- `work.tree` (`{ root, depth, include_ended }`, live-subscribable) replaces
  `work.list`. `lf work tree` defaults to open Work from `My Work` down; pass
  `--root`, `--depth`, `--include-ended`, or `--subscribe` to scope or stream
  it.
- `Work` carries typed modalities (`repository`, `tracker`, `doc`, `chat`) plus
  `ended`, `rank`, and `owner`. Target wire types use `WorkId` everywhere
  (`Workspace.repository`, `SyncScope::Repository { work_id }`,
  `ConfigLayerSource::RepoFile { work_id }`) instead of `RepositoryId`.
- `WorkExecution` replaces `WorkState` (renaming `open` to `watching` and
  adding canonical `status`: `running`, `ready`, `waiting`, `held`, `idle`),
  and `work.open` (`{ directory, work, watching }`) returns the updated
  `WorkExecution`. Desktop now reads its watched Work list from
  `WorkExecution.watching` on the server rather than `openWork` in
  `desktop-preferences.json`.
- `machines.state` accepts `{ status }` and replaces `machines.ready` and
  `ready.list`. `lf machine ready --json` queries `machines.state` with
  `status: ["ready"]` and returns `MachineReading<MachineState>` entries
  (`{ machine, label, reading: { kind, ... } }`, replacing `Remote<T>` and
  removing the duplicate inner `machine` field on `MachineState`). Active
  provider rate-limit waits ride `MachineState.provider_limits`.
- `WorkSpend.machines` is now a flat array of `MachineSpend` entries with
  `synced_at` and `completeness` instead of `Remote<MachineSpend>`.
