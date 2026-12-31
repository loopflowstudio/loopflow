# Update clients and servers together for protocol 65

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 65 requires an exact match
(`x-revision: 65`, `x-min-revision: 65`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `WorkspaceFileSnapshot` removes `recoveries`. Reads (`workspace.file.read`)
  never return recovery data.
- `WorkspaceFileSave` adds a required-nullable `recovery` field
  (`WorkspaceFileRecovery | null`): `null` on pre-exchange refusals, or
  `{ directory, changed }` after an exchange. `WorkspaceFileRecovery` drops
  `message`; `WorkspaceFileSave.message` carries the single outcome sentence.
- Workspace file schema definitions in `lf server describe --json` rename from
  `Task*` to `Workspace*` (operation names and remaining wire keys are
  unchanged):
  - `TaskDirectory` → `WorkspaceDirectory`
  - `TaskFileEntry` → `WorkspaceFileEntry`
  - `TaskFileInventory` → `WorkspaceFileInventory`
  - `TaskFileKind` → `WorkspaceFileKind`
  - `TaskFileRecovery` → `WorkspaceFileRecovery`
  - `TaskFileSave` → `WorkspaceFileSave`
  - `TaskFileSnapshot` → `WorkspaceFileSnapshot`
  - `TaskFileState` → `WorkspaceFileState`
  - `TaskFilesRevision` → `WorkspaceFilesRevision`
  - `TaskGrepHit` → `WorkspaceGrepHit`
  - `TaskGrepResults` → `WorkspaceGrepResults`
  - `TaskScratchFile` → `WorkspaceScratchFile`
  - `TaskSymbol` → `WorkspaceSymbol`
  - `TaskSymbols` → `WorkspaceSymbols`
