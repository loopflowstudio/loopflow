Upgrade `lf`, Loopflow Desktop, and the iPhone app together, and restart the
server on each registered Machine. Clients and peers must speak protocol
revision 23. The additive store migration runs during the upgrade.

- Switch `work.list` calls to `work.tree` (`{ root, depth, include_ended }`).
  `lf work ls --all` starts at `My Work` and prunes ended subtrees by default.
  Pass `--root <work-id>` and `--depth` to scope it, `--include-ended` to
  include ended subtrees, or `--subscribe` for live updates.
- `Work` carries typed modalities (`repository`, `tracker`, `doc`, `chat`) plus
  `ended`, `rank`, and `owner`. The target wire types identify repositories by
  `WorkId` (`Workspace.repository`, `SyncScope::Repository { work_id }`,
  `ConfigLayerSource::RepoFile { work_id }`).
- Send `watching` to `work.open` with `{ directory, work, watching }`. The
  command returns the updated `WorkExecution`, with `watching` and `status`
  (`held`, `ready`, `running`, `waiting`, or `idle`). The Atlas preview derives
  its watched Work list from Machine reports.
- Switch `machines.ready` and `ready.list` calls to `machines.state` with
  `status: ["ready"]`. `lf machine state --json` and `lf machine ready --json`
  return `MachineReading<MachineState>` entries, local Machine first. Read the
  identity from `machine`, the display name from `label`, and the freshness from
  `reading.kind` (`live`, `cached`, or `unreachable`). Active provider waits
  appear in `reading.value.provider_limits` when there is a value.
- Read `WorkSpend.machines` as a flat array of `MachineSpend` entries with
  `synced_at` and `completeness`.
