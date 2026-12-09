# Client API Server

Authoritative operation schemas and wire examples live in `lf server describe --json`
(`tests/fixtures/dto/server_schema.json`, verified by `ServerProtocolTests`).

## Quick commands

```bash
lf server status
lf server describe --json
nc -U ~/.lf/machine.sock
```

## Process & supervision model

- One resident server per Machine (`~/.lf/machine.sock`); `machine.sock` stays stable across upgrades.
- macOS: SMAppService (`com.loopflow.server.plist`); Linux: systemd; private `LF_HOME` servers exit after 10 min idle.
- Terminal holders (`lf holder run`) run providers directly and outlive server
  restarts and upgrades. The server resolves the Session under its launch lock
  and keeps the data needed to settle its exit.

## Work read and Run admission

`work.tree`, `work.get`, `work.open`, and `run.admit` speak the target
`loopflow-model::contract` wire shapes (using `WorkId` everywhere, with no
`RepositoryId`):

```json
{"type":"request","id":"wt-1","operation":{"kind":"work.tree","root":"00000000-0000-4000-8000-000000000002","depth":1,"include_ended":false},"select":null,"sender":null,"request_id":null}
```

`work.tree` accepts `{ root, depth, include_ended }`, returns `WorkList`, and
supports live subscriptions (`Watch::Planning`). `root: null` starts at
`My Work`. Depth counts levels below the root, defaults to 64, and is capped
at 64. `include_ended: false` prunes ended subtrees and keeps the root itself.
Each `Work` carries optional typed modalities (`repository`, `tracker`, `doc`,
`chat`) plus `ended`, `rank`, and `owner`.

```json
{"type":"request","id":"wg-1","operation":{"kind":"work.get","directory":"/repo","work":"LOO-12"},"select":null,"sender":null,"request_id":null}
```

`work.get` returns `WorkDetail` (`work` from the same projection as `work.tree`,
root→leaf `lineage`, `brief`, `memory`, `settings` with typed `ConfigValue`,
`comments`, `spend`). Its planning facts carry no local path, Workspace, or Run.
`lf work show --json` and `work.get` return the same projection on the same
Machine. `spend.machines` is a flat list of `MachineSpend` entries (`machine_id`,
`completeness`, `synced_at`, and `usage: TokenUsage` carrying `input_tokens`,
`cached_input_tokens`, `output_tokens`, and `cost_usd`). `input_tokens` counts
all input tokens (uncached, cache reads, and cache writes); `cached_input_tokens`
is the cache-read share. It sums attributed turns for this Work and its
descendants using live local history (`synced_at: null`, combined with any
preserved prior-generation local rollups after a `history.db` recreate) on the
answering Machine and cached daily rollups from the Personal channel for other
Machines (with a Unix timestamp in `synced_at`). If local history is unreadable,
its last rollup is used when available. `cost_usd` is `null` when no turn
reported it, and `completeness: "partial"` when only some did.

`work.open` (`{ directory, work, watching: bool }`) updates `watching` on the
owning Machine and returns the updated `WorkExecution`.

```json
{"type":"request","id":"ra-1","operation":{"kind":"run.admit","directory":"/repo","request_id":"req-1","work":"LOO-12","flow":null,"from":null,"agent":null,"approve":false},"select":null,"sender":null,"request_id":null}
```

`flow` is a `FlowSelector`: `null` (default Flow), `{"kind":"named","name":"code"}`,
or `{"kind":"inline","yaml":"..."}`.

```json
{
  "request_id": "req-1",
  "work_id": "00000000-0000-4000-8000-000000000004",
  "workspace": {"id": "ws_…", "work_id": "00000000-0000-4000-8000-000000000004", "repository": "00000000-0000-4000-8000-000000000001", "path": "/repo.record-run", "branch": "record-run", "base_commit": "bbbb…", "stack_parent_work_id": null, "stack_parent_branch": null, "pull_request": null, "landing": null, "ci_incident": null, "primary_run_id": "run_…", "ended_at": null},
  "run_id": "run_…",
  "state": "running",
  "sentence": "Running implement on code."
}
```

- **Single `request_id` and lost-reply recovery.** `run.admit` carries its sole
  durable admission identity in the operation's `request_id` (stored in
  `creation_receipts` under `kind = "run.admit"` and never written to
  `command_answers`). The socket envelope `request_id` must be `null`; sending a
  non-null envelope `request_id` returns `invalid` and admits nothing. Retrying
  the exact request after a dropped connection or mid-placement crash returns
  the same `workspace` and `run_id` with live `state` and `sentence`, without
  creating a second checkout or Run.
- **Conflicts and primary Runs.** Retrying the same `request_id` with any
  changed payload field returns `conflict` and mutates nothing. If a primary
  Run is already active on the Workspace, `run.admit` returns `conflict` naming
  that Run without advancing it.
- **Receipt inspection and live replay.** `creation.get` (taking `work` instead
  of `task`) recognizes `kind = "run.admit"`. Replaying a completed `request_id`
  after its Run was replaced or its Workspace retired looks up `(workspace_id,
  run_id)` directly and returns the live `RunAdmitResult` (`state: "ended"`,
  `workspace.ended_at` set when retired, and a sentence naming the replacement
  or end) rather than `outcome_unknown`.

## All-Machines reads

`machines.state` accepts `{ status: Option<Vec<WorkExecutionStatus>> }` for
one-shot reads and subscriptions from local clients, returning
`Vec<MachineReading<MachineState>>` (this Machine first, then registered
peers sorted by `MachineId`, excluding ended rentals and blank routes). Each
entry puts `machine` and `label` at the top level beside `reading`
(`live | cached | unreachable`); `MachineState` carries no inner `machine`
field.

- `status: null` returns full `MachineState` (`observed_at`, `works`,
  `unbound_workspaces`, `unbound_sessions`, `provider_limits`, `disk`).
- `status: [...]` retains matching `works`, clears `unbound_workspaces` and
  `unbound_sessions`, and passes `provider_limits` and `disk` through.
  `lf machine ready` passes `status: ["ready"]`.
- Each peer is asked only single-Machine unfiltered
  `machine.state(status: null)`, and `machines.state` from a peer connection is
  refused with `invalid`. Peer connections verify `Welcome.machine.id` against
  the registered `MachineId` at the handshake, reporting a missing or
  mismatched identity as `unreachable`.

One-shot reads fan out concurrently with a 3-second per-peer deadline (returning
`cached` when a live subscription already holds that peer's last reading, else
`unreachable`). Subscriptions keep one shared unfiltered `machine.state` stream
per live peer across all local subscribers, filtering each subscriber's
`status` before delivery, switching a disconnected peer that has answered to
`cached` in memory, and retrying every 5 seconds.

## Steer read

`steer.get` returns the current receipt sentence and per-Session deliveries.
A database commit that changes delivery sends an updated reading. After retraction the sentence reads `Retracted <id>.`

```json
{"type":"subscribe","id":"sg-1","operation":{"kind":"steer.get","steer":"11111111-1111-4111-8111-111111111111","work":"LOO-12","machine":null},"select":null,"resume":null,"sender":null}
```

Send the original write’s `work` with the steer ID (or an explicit `machine`). A
null `work` and `machine` reads locally. A `work` selector follows the Work to
its Machine. If that Machine goes offline, the subscription names it in an
`unavailable` frame.
The result's `target` is null when a repository steer has no corresponding Work.

## Session continuity

The owning Machine holds one draft and one reading handoff per Session in RAM.
Pass `work` (or an explicit `machine`) to route requests to its Machine.
Subscriptions follow Work moves and report `unavailable` when the Machine goes
offline. Drafts and handoffs stay on the Machine that received them. All four
operations return `not_found` for an unknown Session.

| Operation | Behavior |
|---|---|
| `session.continuity` | Read or subscribe to draft metadata, the last claimed revision, and the reading handoff. All three are null for an untouched Session. |
| `session.draft.set` | Save text under the install’s seat ID, or clear it with `""`. A draft held by another seat returns `conflict`. Each nonempty save gets a new revision. |
| `session.draft.claim` | Transfer ownership and return the text to the caller. Claiming as the holder returns the same draft and revision. An empty draft returns `not_found`. |
| `session.reading.handoff` | Record the source seat, its last visible item key, and the time in Unix milliseconds. Await the draft save before sending a handoff. |

On transfer, the Machine publishes the outgoing revision as
`claimed_draft_revision` and assigns the new holder a fresh revision. The marker
survives clearing the draft. A returning client clears its local copy only when
the marker matches its confirmed edit. A server restart clears the draft, handoff, and claim marker.
Draft text stays out of broadcasts, logs, SQLite, and the journal.
[Example claim response](../../../loopflow-execution/tests/fixtures/dto/server/session_draft_claim_answer.json).

Drafts accept up to 64 KiB of UTF-8. Seat IDs accept 1–128 bytes, device names
1–64 bytes, and each transcript key string up to 512 bytes. Violations return
`invalid`. Writes prune state idle for 24 hours. At 1,024 Sessions, admission
evicts the oldest unwatched entry or returns `busy` when every entry is watched.

## Session live tail

`session.live_tail` reads or subscribes to new screen rows on a held interactive
terminal. Send `session`, `work`, and `machine`. An explicit `machine` pins the
read or subscription to that Machine. With `machine: null`, `work` routes to
the Work's owner and subscriptions follow moves. Null `work` and `machine`
read locally. An offline Machine reports `unavailable`.
An unknown Session returns `not_found`. [Example request](../../../loopflow-execution/tests/fixtures/dto/server/session_live_tail.json)
and [response](../../../loopflow-execution/tests/fixtures/dto/server/session_live_tail_answer.json).

| `lines` | Meaning |
|---|---|
| `null` | No running turn on a held interactive terminal. |
| `[]` | A turn is running and the preview is empty. |
| Array of text | Up to eight new rows, at most 512 UTF-8 bytes each and 2,048 bytes total, newest rows retained. |

`transcript_anchor` is null with null lines. Otherwise it is the SHA-256 digest
of the bounded running turn encoded as compact JSON with sorted keys. Chat
matches this digest to the canonical page even when the two streams arrive out
of order.

The first subscriber sets the screen baseline. A canonical advance resets it,
and a late repaint skips text already in the committed turn. After a resize,
output gap, or terminal replacement, the preview waits for a canonical advance.
Joining a previously resized terminal mid-turn also waits. OpenCode's wide
sidebar shares rows with the transcript and yields an empty preview.

All subscribers share one passive screen observer seeded from the holder's
retained PTY output. The first change after a quiet period publishes immediately
and bursts coalesce over 60 ms. Dropping the last subscriber releases the grid.
Reading the screen leaves PTY input, focus, query handling, and viewer sizing
to the terminal. Preview text stays in memory.

## Client contract invariants

- Protocol revision 29 (`MIN_REVISION = 29`) adds required-nullable `disk` to
  `MachineState`: one sentence when a Machine's free space is low or its disk
  cleaner has stopped, `null` when healthy.
- Revision 28 carries turn provenance and
  command exit evidence and serves `session.turn_diffs`, `work.proof`, and
  `work.link`. A Work link's target carries nullable `path` and `line` fields.
- Revision 27 introduced `session.image.save`. The owning Machine publishes a
  PNG or JPEG under the Session checkout's `.lf/scratch/attachments/`. Large
  requests use the existing upload tickets.
- Revision 26 introduced `ClientMessage::Mark { id, mark }`, which
  replaces `checkpoint`, and `ServerMessage::Reading.resume` replaces
  `checkpoint`. Marks request a fresh reading whose `frame.answers` echoes
  `mark`. To resume, send the last reading's `resume` token in `subscribe.resume`.
  Target operations standardize on `work`, `session`, `run`, `flow`, and
  `machine`. An explicit `machine` pins the operation even if its Work moves.
  Peer forwarding clears `machine`; a peer connection (`kind == "machine"`)
  executes the operation on the receiving Machine.
- `Workspace.pull_request`, `landing`, and `ci_incident` are scoped strictly to
  one `workspace_id` on both owned and unbound Workspaces. A new Workspace never
  embeds an unsettled PR from a retired predecessor; attempting to publish while
  another Workspace holds an unsettled PR for the same Work refuses with
  `invalid_authority` naming the blocking PR.
- `session.open` sends startup updates as `progress` frames with the
  request ID, followed by a terminal ID or typed error. Repeating the same
  launch request recovers its terminal ID. The optional `settings` YAML mapping
  applies to the start this open causes. Every start uses the owning Machine
  server's environment.
- Never auto-retry `outcome_unknown` writes; distinguish creation receipts from transport IDs.
- Event sequence numbers are connection-local with no replay cursor: on a gap or reconnect, fetch a fresh baseline (`resume: null`).
- `select` is rejected on writes; local-only operations (`page.url`, `mobile.*`) are refused on remote/loopback carriers; routed operations never fall back locally.
- Loopback HTTP enforces `Host`/`Origin`/CSP/`no-store` and constant-time token comparison.
- iOS Simulator same-device pairing requires opt-in (`touch ~/.lf/mobile-same-device`).
