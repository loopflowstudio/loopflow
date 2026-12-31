# Update clients and servers together for protocol 65

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 65 requires an exact match
(`x-revision: 65`, `x-min-revision: 65`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

Remove `recoveries` from `WorkspaceFileSnapshot`. Read the outcome from
`WorkspaceFileSave.message`. The new required `WorkspaceFileSave.recovery`
is `null` on refusal or `{ directory, changed }` after exchange.
`WorkspaceFileRecovery` drops `message`.

In `lf server describe --json`, these definitions change names. Operation
names and other wire keys stay the same.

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
