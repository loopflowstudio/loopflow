Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together
to Protocol revision 33 (`x-revision: 33`, `x-min-revision: 33`; clients on
revision 32 or earlier receive `incompatible`).

`WorkExecution.status` is redefined to four execution states (`waiting`,
`working`, `stopped`, `idle`) paired with required `failed: bool`, and
`lf ready` / `machines.state` filter on `status: ["waiting"]`. Update any
`--json` scripts reading `lf machine state --json`, `lf ready --json`, or
`lf work attend --json`:

- `ready` → `waiting` (`failed: false`)
- `running` → `working` (`failed: false`)
- `waiting` (Run waiting on an agent or external step) → `working` (`failed: false`)
- `held` → `stopped` (`failed: false`)
- Failed or interrupted Run, or active Workspace CI incident (previously `idle`) → `stopped` (`failed: true` for failed Run or CI incident; `failed: false` for interrupted)
- Everything else remains `idle` (`failed: false`)

Personal theme files declaring the retired `loopflow-titlebar` key still import
without error, report `Line N: loopflow-titlebar was retired; not applied.`, and
omit the key on export.

Saved Desktop preferences referencing the retired `Ready` view or legacy sidebar
`run` filters (`any`, `running`) decode automatically to `All Work` and
`all` / `working`.
