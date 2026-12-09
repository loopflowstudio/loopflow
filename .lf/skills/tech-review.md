---
extends: lf:tech-review
---
## Contract and schema paths

- `tests/fixtures/dto/server_schema.json`
- `rust/loopflow-storage/SCHEMA.md`
- `rust/loopflow-model/src/contract/`

## Public surfaces

- **CLI (`cli`).** Count commands in `rust/loopflow/src/lf/mod.rs`, routing in `rust/loopflow/src/lf/navigation.rs`, and aliases in `rust/loopflow/src/lf/aliases.rs`. Probe with `lf help --all --json`. Check scripts, Swift callers, and `docs/lf-reference.md`.
- **Server API (`api`).** Check `tests/fixtures/dto/server_schema.json` against `rust/loopflow/src/server/wire.rs`, the registries in `rust/loopflow/src/lf/commands/{read,write}.rs`, and DTOs in `rust/loopflow-model/src/contract/`. Trace Swift clients and examples in `docs/`. Count CLI verbs and Server operations separately.
- **Desktop GUI (`desktop`).** Trace `swift/LoopflowMac/DesktopActions.swift` and `swift/LoopflowMac/Atlas/AtlasActions.swift` into the Atlas views to confirm visibility and caller paths. With Desktop attached, probe with `lf desktop actions --json`. Check `docs/surfaces.md` for documented workflows.
