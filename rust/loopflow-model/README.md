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
`Setting`, `Comment`, `WorkSpend`, `MachineSpend`, `HarnessModel`, `WorkAgent`, `WorkExecution`,
`WorkAttendance`, `ProviderLimit`, `DiskNotice`, `RepositoryRegistration`,
`RegistrationStanding`, `FleetState`, `SetAside`), `*Status` (`RunStatus`, `SessionStatus`, `SyncStatus`,
`WorkExecutionStatus`), `*List`/`*Detail` (`WorkList`, `WorkDetail`,
`WorkspaceList`), and `*Request`/`*Result` (`RunAdmitRequest`,
`RunAdmitResult`, `CheckpointReplyRequest`, `CheckpointReplyResult`).

Target wire types identify repositories by their `WorkId`. `Work` has one
nullable field per modality (`repository`, `tracker`, `doc`, `chat`) and carries
`ended`, `rank`, and `owner`. A `WorkOwner` can include a `machine_id`. Machine
labels come from required-nullable `MachineReading.label` (`Option<String>`,
`null` when unnamed — never a raw `MachineId`); Rust surfaces normalize with
`MachineReading::trimmed_label()` and fall back with
`MachineReading::display_name()` (`"another Machine"`). `WorkSpend` holds a flat
`machines: Vec<MachineSpend>` with `completeness` and `synced_at`.

A Machine reports its `MachineState` (`observed_at`, `read_at: Revisions`
holding the `planning` revision that snapshot saw, `works: Vec<WorkExecution>`,
`unbound_workspaces`, `unbound_sessions`, `provider_limits: Vec<ProviderLimit>`
for active rate-limit waits in force on that Machine, required-nullable
`disk: Option<DiskNotice>` carrying `{ condition: DiskCondition, sentence }`
with `warning` or `unknown` when disk space is low or the opt-in cleaner needs
attention, or `null` when healthy, and `repositories: Vec<RepositoryRegistration>`
reporting each registered checkout's `repository_id`, `path`, `standing`, and
verbatim `sentence`). Each `WorkExecution`
carries `attended`, one canonical Rust-derived `status: WorkExecutionStatus`
(`waiting`, `working`, `stopped`, `idle`), a separate `failed` bit, and a
required `status_word` for display. `WorkExecutionStatus::word` returns
`"Failed"` for a failed stop and `None` (JSON `null`) while idle. `waiting`
covers unanswered checkpoints addressed to a person and blocked PR landings
on the Work's live Workspaces. `agent` identifies the live agent running the
primary Run's current step on this Machine while the Work is `working`, or is
`null` otherwise. `HarnessModel` (`harness`, required-nullable `model`,
`harness_label`, `label`) is the shared wire value for a Session's formatted
agent on `TranscriptSession.agent` and `SessionSwitchResult.agent`; `WorkAgent`
keeps its flat shape (`session_id`, `harness`, `model`, `label`) using the same
canonical `label` format.
`WorkAttendance` wraps `{ machine_id, execution }`
for `work.attend` responses so clients can fence optimistic updates against the
owning Machine's `Response.revisions` and next `MachineState.read_at`. All-Machines reads wrap per-Machine `MachineReading<MachineState>` entries
(`machine`, required-nullable `label`, `reading`) inside `FleetState` alongside
the fleet's `SetAside` conclusion (`state: "known"` with sorted `repositories`,
or `state: "unknown"` with `sentence` naming each named unread Machine and
collapsing unnamed unread peers to `another Machine (unreachable: …)` for one
or `{n} other Machines` for two or more):

```json
{
  "machines": [
    {"machine": "home_…", "label": "Laptop", "reading": {"kind": "live", "value": {"observed_at": 1796507000, "read_at": {"planning": 12}, "works": [], "unbound_workspaces": [], "unbound_sessions": [], "provider_limits": [], "disk": null, "repositories": []}}},
    {"machine": "home_…", "label": null, "reading": {"kind": "unreachable", "last_seen_at": null, "reason": "Machine did not answer"}}
  ],
  "set_aside": {"state": "unknown", "sentence": "No reading from another Machine (unreachable: Machine did not answer)"}
}
```

`work.ls`, `work.show`, `work.attend`, `machine.state`, `machines.state`,
`run.admit`, `session.transcript`, and `session.restart` produce these target
shapes (`Work`, `WorkList`, `WorkDetail`,
`HarnessModel`, `WorkAgent`, `WorkExecution`, `WorkAttendance`, `MachineState`, `MachineReading<T>`,
`FleetState`, `SetAside`, `RepositoryRegistration`, `RegistrationStanding`,
`ProviderLimit`, `DiskNotice`, `DiskCondition`, `WorkSpend`, `MachineSpend`,
`Workspace`, `RunAdmitRequest`, `RunAdmitResult`).
Types that are not yet produced stay in `UNPRODUCED_CONTRACTS` until their
producers land.

Remove a type from `UNPRODUCED_CONTRACTS` when production Rust first
references it. Once a producer serves it, later edits are wire changes.
The Swift mirrors in `swift/Loopflow/Models/Contract/` and the Rust types
use the same [wire fixtures](../../tests/fixtures/dto/README.md).
