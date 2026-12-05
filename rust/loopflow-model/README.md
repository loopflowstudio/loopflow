# Shared records

```bash
cargo test -p loopflow-model --lib
cargo test -p loopflow-model --lib contract::
```

`contract::` tests verify lossless JSON round-trips, unknown-field rejection (`#[serde(deny_unknown_fields)]`), recursive omitted-key rejection for required and required-nullable fields, and invalid absence payloads (such as `MachineReading::Unknown` carrying a `value`).

## Shared domain records

Conversation events, usage receipts, Program Status, typed identities, saved
Work ownership records, `Revisions`, `SessionAvailability`, `MachineRef`, and
Task discussion syntax have one owner here. Person display-name normalization is
pure; configuration and tracker fetches stay in the application. UUID
normalization, JSON and SQLite conversions stay with their identity type; native
provider IDs keep opaque bytes. `PullRequestId` (`pr_`) is defined once in
`id.rs` and re-exported as `TaskPrId` in `loopflow-storage`.

Resolved Machine placement, Task execution state and compiled Graph views remain
in the application. The application composes these records with provider, store
and terminal effects. These records embed no source-checkout path or Git
provenance, and `loopflow-model` never depends on `loopflow-storage`,
`loopflow-execution`, or `loopflow`.

Existing application module paths re-export the same types for integration
fixtures. Public enums retain their `#[non_exhaustive]` contract across crates.

## Wire contracts (`contract::`)

`contract::` holds the target wire DTOs mirrored under `swift/Loopflow/Models/Contract/` and pinned in `tests/fixtures/dto/contract_*.json`:

- Core resource surfaces: `work.*`, `workspace.*`, `run.*`, `session.*`
- Supporting surfaces: `config.explain`, `sync.*`
- Per-Machine read payloads: `ExecutionOverlay`, derived `AttentionList` ("Needs you"), and the freshness envelope `MachineReading<T>` (`connected` | `as_of` | `unknown`)
- Domain ID newtypes: `WorkspaceId` (`ws_`), `PullRequestId` (`pr_`), `LandingId` (`landing_`), `RunId` (`run_`), `RunStepId` (`step_`), `StopId` (`stop_`), `SteerOriginId` (`origin_`)

Wire rules enforced by `scripts/check_repo_rules.py` and fixture tests:

- Zero defaults (`Default`, `#[serde(default)]`, Swift defaults, or `??` fallbacks).
- Required-nullable keys use `#[serde(deserialize_with = "Option::deserialize")]` so omitted keys fail decoding.
- Absent and error states are explicit: unreachable Machines decode as `MachineReading::Unknown` with no body (never `stopped` or an empty Work list); missing spend encodes as `null` (never `0`); cleared inherited settings carry `value: null` tombstones; state sentences travel on the wire from Rust.
- A contract type with no production producer yet may be amended by the step that first produces it; once produced, changes are wire changes. Unproduced contract types are tracked by the bidirectional ratchet in `scripts/check_architecture.py`.
