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

Waves use UUIDs. Repositories, Projects, and Tasks use `repo_`, `proj_`, and
`task_` IDs. A Linear issue's UUID determines its Task ID. Plan records and
live operations use that same Task ID on every Machine. The Machine resolves
old repository locators to the selected repository ID. Task memory follows
parent Tasks, the Project, its Wave, parent Waves, and the repository. Memory
on a retired Wave follows its nearest surviving ancestor.

## Plan records

Each Machine is its own hub by default. A spoke selects another Machine and
its server exchanges plan records with that hub. The protocol types are declared in
[`loopflow-model::plan`](../../rust/loopflow-model/src/plan.rs). Both cursor
operations carry a `protocol_version` in both directions. Different versions require an
upgrade on the older Machine. The request names the repository in its payload
and uses a null `sender` in the server envelope.

| Operation | Request | Response |
| --- | --- | --- |
| `plan.apply` | Repository ID, `sender_machine`, `sender_seq`, and a page of records | Records the hub could not take, each with a kind, ID, and reason |
| `plan.changes` | Repository ID and the last applied hub sequence, or null | A page of whole records, the last sequence covered, and whether another page follows |

An awake spoke holds an SSH connection to its hub. The hub holds one to each
live rental with a bound checkout. On those connections, `plan.watch` takes
`since`, the last watch answer or null for the current reading. It answers
when the receiving Machine's plan sequence changes. The caller then runs the
ordinary cursor exchange and watches again. Each connection and reconnect
also exchanges from its saved repository cursors. A slow poll covers missed
notifications.

The spoke's Machine server requests `plan.tracker` on the same connection
with the repository ID. The hub answers with its tracker kind (or null),
open actions, recent retirements, and whether it needs a sign-in. After an upload, the
spoke saves this reading before clearing the acknowledged fields from its
unsent list. An exchange without an upload refreshes the reading after the
pull. Local status commands and Desktop read the saved copy.

The hub opens the SSH connection to a rental. On that connection,
`plan.replica` reads the rental's cursor, delivers a `plan.changes` page,
reads a staged `plan.apply` page, or acknowledges its receipt. The hub uses
the same transaction and sender sequence for uploads from rentals and other
spokes. The rental keeps its pending fields and staged page through reconnects.

If the hub has no checkout registered for the repository, it answers
`not_found` with the repository ID in `data.repository`. The spoke can then
ask the Machine server to prepare a checkout over SSH using `repo.checkout`
with the repository ID and Git origin.

`plan.tracker`, `plan.replica` and `repo.checkout` are Machine operations
alongside the versioned exchange: they carry no plan protocol version, and
`plan.tracker` answers with storage status types. A hosted hub speaks
`plan.apply`, `plan.changes` and `plan.watch`.

Protocol 2 exchanges Work, WorkLink, WorkMemory and Comment records. Each
record carries its `kind`, `id` and typed `fields`. Work placement uses a
parent Work ID. A memory owner is a Work ID, including for repository-wide
notes. WorkLink carries tracker identity separately from the Work's title and
description. Moving a link keeps its ID. Relinking records when the old link
was removed and creates a new link.

Work carries the planned branch and last published pull request. The
`pull_request` field includes its number, URL and phase (`open`, `merged`
or `abandoned`). Work with no publication omits the field. On the first
exchange, a spoke sends its last publication if the hub has none. Checkout
paths, checked-out branches, pins and pending completion requests stay on the
Machine that holds them.

The spoke saves each page and its increasing sender sequence before sending,
and waits for the answer before sending another page for that repository. The
hub assigns plan order to new writes and saves the last sender sequence and
its refusals in the same transaction. A replay at that sequence gets the saved
refusals. Any page at or below that sequence leaves the plan untouched. The
spoke reads hub changes from a separate hub-assigned cursor. If the same Work
address was registered on both Machines, the spoke adopts the hub's Work ID
and moves local children, notes, settings and links. The hub exchanges the
whole plan and contacts Linear or Asana using its checkout's tracker
configuration.
Tracker changes enter the same hub cursor and uploads queue tracker actions
in the transaction that records the receipt. A newly learned PR queues a link
when it arrives open. Later changes to that PR update its link.
Claims keep their first-wins ordering by the writing Machine's clock and the
claim the writer had seen. A synchronized claim comment carries that ordering.

## Run receipts

A run receipt is an append-only record addressed to Work. LOO-1198 owns
emission and retrieval of these receipts.

| Field | Value |
| --- | --- |
| `id` | Stable receipt identifier |
| `work` | Tagged Work reference |
| `run_id` | Run that produced the receipt |
| `step_id` | Step within that Run |
| `model` | Recorded model identifier, or null when unavailable |
| `tokens` | Usage object with `input_tokens`, `output_tokens`, `cache_read_tokens`, `cache_write_tokens`, and `reasoning_tokens`. Each count is an integer or null. |
| `cost_usd` | Recorded cost in US dollars, or null when unavailable |

## Live execution

Live operations go directly to the Machine that owns the execution. Process
control, terminal input and output, and file operations use that Machine's
server. Its Sessions and transcripts remain there. A plan record carries
Work identity without access to its checkout, provider conversation, or
credentials. For a hub-held rental, `rental.route` supplies the SSH endpoint
and host key over the same-user Machine connection. OpenSSH jumps through the
hub and checks that key before connecting live execution to the rental.
See [Machine routing](machines.md) and the [server API](../server.md).
