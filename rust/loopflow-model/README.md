# Shared records

```bash
cargo test -p loopflow-model --lib
cargo test -p loopflow-model --lib contract::
```

Conversation events, usage receipts, Program Status, typed identities, Work
ownership, Task discussion, and revision counters live here. The application
composes them with provider, store, and terminal effects. Storage and execution
re-export shared types at their released paths, including `TaskPrId` for
`PullRequestId`. Identity types own UUID normalization and wire conversion.
Native provider IDs keep their original bytes. The application owns resolved
Machine placement, Task execution state, and compiled Graph views.

## Wire contracts

`contract::` defines target client DTOs under a 4-suffix grammar: bare nouns
(`Work`, `Workspace`, `Run`, `RunStep`, `Session`, `Steer`, `PullRequest`,
`Landing`, `CiIncident`, `Viewers`, `Usage`, `Checkpoint`, `MemoryNote`,
`Setting`, `Comment`, `WorkSpend`, `MachineSpend`, `WorkExecution`,
`WorkAttendance`, `ProviderLimit`, `DiskNotice`), `*Status` (`RunStatus`, `SessionStatus`, `SyncStatus`,
`WorkExecutionStatus`), `*List`/`*Detail` (`WorkList`, `WorkDetail`,
`WorkspaceList`), and `*Request`/`*Result` (`RunAdmitRequest`,
`RunAdmitResult`, `CheckpointReplyRequest`, `CheckpointReplyResult`).

Target wire types identify repositories by their `WorkId`. `Work` has one
nullable field per modality (`repository`, `tracker`, `doc`, `chat`) and carries
`ended`, `rank`, and `owner`. A `WorkOwner` can include a `machine_id`. Machine
labels come from `MachineReading.label`. `WorkSpend` holds a flat
`machines: Vec<MachineSpend>` with `completeness` and `synced_at`.

A Machine reports its `MachineState` (`observed_at`, `read_at: Revisions`
recording the store revisions seen by that snapshot, `works: Vec<WorkExecution>`,
`unbound_workspaces`, `unbound_sessions`, `provider_limits: Vec<ProviderLimit>`
for active rate-limit waits in force on that Machine, and required-nullable
`disk: Option<DiskNotice>` carrying `{ condition: DiskCondition, sentence }`
with `warning` or `unknown` when disk space is low or the opt-in cleaner needs
attention, or `null` when healthy). Each `WorkExecution`
carries `attended` and one canonical Rust-derived `status: WorkExecutionStatus`
(`held`, `ready`, `running`, `waiting`, `idle` in order of precedence). `ready`
covers unanswered checkpoints addressed to a person and blocked PR landings
on the Work's live Workspaces. `WorkAttendance` wraps `{ machine_id, execution }`
for `work.attend` responses so clients can fence optimistic updates against the
owning Machine's `Response.revisions` and next `MachineState.read_at`. All-Machines reads wrap per-Machine payloads in
`MachineReading<T>` (`machine`, `label`,
`reading`) to distinguish a live answer, a cached value with a timestamp, and
an unreachable Machine with no payload:

```json
{"machine": "home_…", "label": "Laptop", "reading": {"kind": "live", "value": {"observed_at": 1796507000, "read_at": {"graphs": 4, "planning": 12, "processes": 3, "sessions": 9}, "works": [], "unbound_workspaces": [], "unbound_sessions": [], "provider_limits": [], "disk": null}}}
{"machine": "home_…", "label": "Field kit", "reading": {"kind": "unreachable", "last_seen_at": null, "reason": "Machine did not answer"}}
```

`work.ls`, `work.show`, `work.attend`, `machine.state`, `machines.state`, and
`run.admit` produce these target shapes (`Work`, `WorkList`, `WorkDetail`,
`WorkExecution`, `WorkAttendance`, `MachineState`, `MachineReading<T>`, `ProviderLimit`,
`DiskNotice`, `DiskCondition`, `WorkSpend`, `MachineSpend`, `Workspace`, `RunAdmitRequest`, `RunAdmitResult`).
Types that are not yet produced stay in `UNPRODUCED_CONTRACTS` until their
producers land.

Remove a type from `UNPRODUCED_CONTRACTS` when production Rust first
references it. Once a producer serves it, later edits are wire changes.
The Swift mirrors in `swift/Loopflow/Models/Contract/` and the Rust types
use the same [wire fixtures](../../tests/fixtures/dto/README.md).
