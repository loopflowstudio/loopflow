---
layout: default
title: Work on the wire
---

# Work on the wire

A Work reference is an object with `kind` and `id`. It names a repository,
Wave, Project, or Task across Machines.

```json
{"kind":"repository","id":"repo_33333333333333333333333333333333"}
```

Waves use UUIDs. Projects and Tasks use `proj_` and `task_` IDs. The Machine
resolves old repository locators to the selected repository ID. Task memory
follows parent Tasks, the Project, its Wave, parent Waves, and the repository.
Memory on a retired Wave follows its nearest surviving ancestor.

## Plan records

The hub protocol types are declared in
[`loopflow-model::plan`](../../rust/loopflow-model/src/plan.rs). Each operation
carries a `protocol_version` in both directions. Different versions require an
upgrade on the older Machine.

| Operation | Request | Response |
| --- | --- | --- |
| `plan.apply` | Repository ID and a page of records | Records the hub could not take, each with a kind, ID, and reason |
| `plan.changes` | Repository ID and the last applied hub sequence, or null | A page of records, the next sequence, and whether another page follows |

Each record has a `kind`, an `id`, and typed `fields`. Field names and values
are shared with local writes and tracker ingestion. Comments and memory each
have their own record kind. A memory note's owner field carries a Work reference.

The hub assigns plan order as it takes writes. A Machine server exchanges
its local changes and reads from its saved sequence. When Linear or Asana
owns the repository's Tasks and Projects, the hub carries Waves and memory.
Claims keep their own first-wins ordering by claim time and the claim the
writer had seen. A synchronized claim comment carries that ordering.

## Run receipts

A run receipt is an append-only record addressed to Work. Its planned fields
are a receipt ID, Work reference, run and step identifiers, and the step's
recorded model, token usage, and cost. Model, token, and cost measurements can
be unavailable. LOO-1198 owns emission and retrieval of these receipts.

## Live execution

Live operations go directly to the Machine that owns the execution. Process
control, terminal input and output, and file operations use that Machine's
server. Its Sessions and transcripts remain there. A plan record carries
Work identity without access to its checkout, provider conversation, or
credentials. See [Machine routing](machines.md) and the [server API](../server.md).
