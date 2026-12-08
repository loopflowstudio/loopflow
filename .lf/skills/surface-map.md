---
extends: lf:surface-map
---
## Public surfaces

- **CLI (`cli`).** Start with the command definitions in `rust/loopflow/src/lf/mod.rs`, routing in `rust/loopflow/src/lf/navigation.rs`, and spellings in `rust/loopflow/src/lf/aliases.rs`. Corroborate with `lf help --all --json` at the same revision. Distinguish canonical commands, aliases, and hidden entries. Check scripts, `swift/`, and `docs/` including `docs/lf-reference.md` for callers and documented workflows.
- **Server API (`api`).** Count operations from `tests/fixtures/dto/server_schema.json` against `rust/loopflow/src/server/wire.rs`, the read and write registries in `rust/loopflow/src/lf/commands/{read,write}.rs`, and DTOs in `rust/loopflow-model/src/contract/`. Check Swift clients in `swift/` and examples in `docs/`. A CLI verb and its Server operation are separate entry points, even when they implement the same choice.
- **Desktop GUI (`desktop`).** Start with `swift/LoopflowMac/DesktopActions.swift`, `swift/LoopflowMac/Atlas/AtlasActions.swift`, and the screens and controls under `swift/LoopflowMac/Atlas/`. Where Desktop is attached, corroborate the action registry with `lf desktop actions --json` at the same revision. Read the views to confirm visibility and the caller's path. Check `docs/surfaces.md` for documented workflows.
