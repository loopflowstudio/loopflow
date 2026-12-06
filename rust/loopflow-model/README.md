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
`Setting`, `Comment`, `WorkSpend`), `*Status` (`RunStatus`, `SessionStatus`,
`SyncStatus`), `*List`/`*Detail` (`WorkList`, `WorkDetail`, `WorkspaceList`,
`ReadyList`), and `*Request`/`*Result` (`RunAdmitRequest`, `RunAdmitResult`,
`CheckpointReplyRequest`, `CheckpointReplyResult`).

A Machine reports its `MachineState` (`WorkState` per Work) and flow-driven
`ReadyList` (`Checkpoint`, `LandingBlocked`, `QuotaLimit`). Readers wrap
per-Machine data in `Remote<T>` to distinguish a live answer, a cached value
with a timestamp, and an unreachable Machine with no payload:

```json
{"kind": "live", "value": {"machine_id": "home_…", "completeness": "complete", "input_tokens": 120, "output_tokens": 45, "cost_usd": 0.025}}
{"kind": "unreachable", "machine": {"id": "home_…", "label": "Field kit"}, "last_seen_at": null, "reason": "Machine did not answer"}
```

`work.get` and `run.admit` are the first producers, serving `Work`,
`WorkDetail` (including root→leaf `lineage`), `MemoryNote`, `Setting`,
`Comment`, `WorkSpend`, `MachineSpend`, `SpendCompleteness`, `Remote`,
`Workspace`, `PullRequest`, `Landing`, `CiIncident`, `RunState`,
`RunAdmitRequest`, and `RunAdmitResult`. Types that depend on step or stop
identity (`Run`, `RunStatus`, `Checkpoint`, `WorkState`, `MachineState`,
`ReadyList`) stay in `UNPRODUCED_CONTRACTS` until their producers land.

Remove a type from `UNPRODUCED_CONTRACTS` when production Rust first
references it. Once a producer serves it, later edits are wire changes.
The Swift mirrors in `swift/Loopflow/Models/Contract/` and the Rust types
use the same [wire fixtures](../../tests/fixtures/dto/README.md).
