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

`contract::` defines Work, Workspace, Run, Session, config and sync payloads.
A Machine reports its execution overlay and attention items. A reader wraps
these in `MachineReading<T>` to distinguish a connected Machine, a cached
reading with a timestamp, and an unknown Machine with no payload.

Remove a type from `UNPRODUCED_CONTRACTS` when production Rust first
references it. Once a producer serves it, later edits are wire changes.
The Swift mirrors in `swift/Loopflow/Models/Contract/` and the Rust types
use the same [wire fixtures](../../tests/fixtures/dto/README.md).
