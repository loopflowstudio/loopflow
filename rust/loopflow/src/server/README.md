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

- Pre-hello `Readiness` (`ClientMessage::Readiness` / `ServerMessage::Readiness`)
  and served `server.status` share one single-flight, 2-second Work readiness
  probe (`WorkProbe`) outside `server.slots` and outside Tokio's blocking pool,
  exercising `observe::Cache` and (when `loopflow.db` exists) a read-only
  validated store check. `Admission::Page` rejects `Readiness` with `invalid`.
  Legacy `ClientMessage::Status` / `ServerMessage::Status` stays unchanged
  outside `server.slots` for older clients; clients fall back to it once on
  `invalid`/EOF/reset (reporting `work.state: "unknown"`), never on timeout.
- Mobile config saves (`mobile::save`, `mobile::save_disabled`) run on a
  dedicated short-lived OS thread rather than Tokio's blocking pool so
  `lf server mobile --off` and `--status` return promptly during a Work stall.

## Operation catalog & authority

`catalog.rs` has one row per operation kind. `lf server describe --json`
publishes revision 80 and each row's `x-effect`, `x-subscribable`, `x-callers`,
`x-audience`, `x-replay`, and `x-runs`. Schema tests check the routing fields
against each wire type.

| `runs` (`x-runs`) | Address fields | Machine |
|---|---|---|
| `here` | — | the Machine that received the request |
| `all_machines` | — | every connected Machine; local clients only |
| `on_machine` | `machine` | the named `machine`, else here (Workspace IDs and pinned checkpoints live on one Machine) |
| `on_machine_or_work` | `work_id`, `machine` | explicit `machine`, else where `work_id` runs, else here |
| `on_session` | `session_id`, `work_id`, `machine` | explicit `machine`, else where `work_id` runs, else the local Session record's Machine, else here (`session.{open,attach,restart,image.save}`) |
| `on_work` | `work_id`, `machine` | where `work_id` runs (pinned by `machine` when set), else explicit `machine` |
| `on_pinned_work` | `work_id`, `machine` | Follow the owner. If a named Machine no longer owns the Work, return `conflict` with `reason: "moved"`. Without Work, only continuity can target a remote Machine. |
| `on_steer_target` | `target`, `machine` | explicit `machine`, else `target`'s resolved owner (`steer.preview`, `steer.send`) |
| `on_hub` | `work_id` | the Machine that writes the Work's ownership |

`service.rs` uses `place_server_operation` to resolve local requests and
validate incoming repository scopes and ownership pins. A peer never forwards
an incoming operation to another Machine.

Two catalog fields stay internal.

- `peer_context` sets the minimum context for an SSH request. `Resident`
  allows plain frames. `Repository` requires a scoped read or subscription.
  `Sender` requires a forwarded write. See the
  [frame reference](../../../../docs/server.md#client-envelope-idempotency-and-replay).
- `pipe` controls SSH reuse in `peers.rs`. `Pooled` connections expire after
  60 seconds idle. A `Fresh` write opens a new connection and never retries
  after losing the reply. A pooled connection can retry a read or a write
  with a durable replay guarantee. A cached answer alone cannot make a
  disconnected write safe to repeat.

## Work read, attendance, and Run admission

Operations use typed IDs (`work_id`, `workspace_id`, `run_id`, `session_id`,
`steer_id`), with `WorkId` as the sole Work identity across `server_schema.json`
(including `tracker.sync` claim targets and `rental.place`, which reject
non-ID strings with `invalid` at decode). `RepositoryId` fields (`repository` on
`memory.*`, `repositories.set` `relocate`, `repo.checkout`, `plan.tracker`,
`rental.place`, and peer frames; `id` on `repo.path`) strictly require
`repo_<uuid>` and likewise reject malformed strings with `invalid` at decode.

[`workspace.changes` and `workspace.diff`](../../../../docs/server.md#reading-workspace-diffs)
run on the Machine hosting `workspace_id`. Both accept unbound Workspaces.
[`session.turn_changes`, `session.turn_patch`, and `session.turn_file`](../../../../docs/server.md#reading-turn-changes-patches-and-files)
are one-shot reads (`on_machine_or_work`) of retained Git snapshots. They need
no live Workspace. `session.turn_patch` returns `SessionTurnPatch` (`patch`,
`binary`, `truncated`), leaving `WorkspaceDiffSnapshot` to `workspace.diff`.

`work.create` returns `CreationAnswer<CreationTask>`. If `run: true` filed
the Task but conversation launch failed, `launch_error` explains why so the
client can reopen the saved Work without filing twice.
`work.link.resolve` returns `WorkLink` with `WorkId` values in `target.repo_id`
and `target.task_id`. Every field on `CreationAnswer`, `CreationTask`, and
`WorkLinkTarget` must be present, including nulls.

`workspace.files.find` returns `WorkspaceFileInventory` with two required fields,
`paths` and `truncated`. Search includes ignored files under `.lf/scratch/`.
`workspace.file.read`, `workspace.file.save`, and `workspace.files.watch` serve
any live Workspace. Only [save replies](../../../../docs/server.md#saving-workspace-files)
include `recovery`, either a `WorkspaceFileRecovery` after exchange or `null`
on refusal. Clients must accept explicit nulls and reject missing keys on
`WorkspaceFileSnapshot` (`content`, `data`, `revision`, `read_only_reason`),
`WorkspaceFileSave` (`recovery`), and `WorkspaceFilesRevision` (`checkout`,
`revision`).

For [`workspace.files.watch`](../../../../docs/server.md#watching-workspace-files),
release the blocking thread, cache lock and `Materializing` permit before
waiting for installation. Marks, joins and unrelated planning writes may
replay a refusal but must preserve its retry deadline.

Work operations use typed IDs. `run.show`, `steer.get`, `steer.retract`, and
Session-addressed operations carry their ID alongside required-nullable
`work_id` and `machine`. `run.pause`, `run.continue`, and `run.answer` use
`work_id`.

```json
{"type":"request","id":"wl-1","idempotency_key":null,"operation":{"kind":"work.ls","root":"00000000-0000-4000-8000-000000000002","depth":1,"include_ended":false}}
```

```json
{"works":[…],"routes":{"00000000-0000-4000-8000-000000000004":"home_00000000000000000000000000000002"},"revisions":{"planning":27,"history":4}}
```

`work.ls` accepts `{ root, depth, include_ended }`, returns `WorkList`
(`{ works, routes, revisions }`), and supports live subscriptions
(`Watch::Planning`). `root: null` starts at `My Work`. Depth counts levels
below the root, defaults to 64, and is capped at 64. `include_ended: false`
prunes ended subtrees and keeps the root itself. Each `Work` carries a required
`kind` (`personal_root`, `repository`, `area`, or `task`, with
`kind == "repository"` agreeing with `repository != null`), optional typed
modalities (`repository`, `tracker`, `doc`, `chat`), and `ended`, `rank`, and
`owner`.

`routes` is a required `WorkId -> MachineId` map holding the answering
Machine's default route for each listed Work (the same rule as unpinned
`work.attend`: your claimed Machine if you hold the claim, otherwise
`machine.tasks`, otherwise this Machine; non-routable Work maps to this
Machine). It reflects the answering Machine's local config and store rather
than planning truth. A Work whose route cannot be resolved (for example, an
invalid `machine.tasks` preference or unreadable config) is omitted with a
warning instead of failing `work.ls`. Live subscriptions observe the config
inputs behind `routes` and re-emit whenever `routes` changes, even at the same
`revisions.planning`.

```json
{"type":"request","id":"ws-1","idempotency_key":null,"operation":{"kind":"work.show","work_id":"00000000-0000-4000-8000-000000000004"}}
```

`work.show` returns `WorkDetail` (`work` from the same projection as `work.ls`,
root→leaf `lineage`, `brief`, `memory`, `settings` with typed `ConfigValue`,
`comments`, `spend`). Its planning facts carry no local path, Workspace, or Run.
`lf work show --json` and `work.show` return the same projection on the same
Machine. `spend.machines` is a flat list of `MachineSpend` entries (`machine_id`,
`completeness`, `synced_at`, and `usage: TokenUsage` carrying `input_tokens`,
`cached_input_tokens`, `output_tokens`, and `cost_usd`). `input_tokens` counts
all input tokens (uncached, cache reads, and cache writes); `cached_input_tokens`
is the cache-read share. It sums attributed turns for this Work and its
descendants using live local history (`synced_at: null`, combined with any
preserved prior-generation local rollups after a `history.db` recreate) on the
answering Machine and cached hourly rollups from the Personal channel for other
Machines (with a Unix timestamp in `synced_at`). If local history is unreadable,
its last rollup is used when available. `cost_usd` is `null` when no turn
reported it, and `completeness: "partial"` when only some did.

`work.attend` records attendance and its `idempotency_key` receipt in one
transaction on the [target Machine](../../../../docs/server.md#attend-example).
Pinned attendance runs on the named Machine as a resident write. The gateway
forwards the request key without looking up a repository or sending settings.

`work.auto` (`{ work_id, auto: bool, reason, machine }`)
toggles Auto on the owning Machine. Turning it on admits a Run. An unreachable
owner returns `unavailable`. [Write answers](../../../../docs/server.md#client-envelope-idempotency-and-replay)
use only the target Machine's `planning` revision, the domain shared by
`MachineState.read_at` and `WorkList.revisions`.

```json
{"type":"request","id":"ra-1","idempotency_key":null,"operation":{"kind":"run.admit","creation_id":"req-1","work_id":"00000000-0000-4000-8000-000000000004","machine":null,"flow":null,"from":null,"agent":null,"approve":false}}
```

`flow` is a `FlowSelector`: `null` (default Flow), `{"kind":"named","name":"code"}`,
or `{"kind":"inline","yaml":"..."}`.

```json
{
  "creation_id": "req-1",
  "work_id": "00000000-0000-4000-8000-000000000004",
  "workspace": {"id": "ws_…", "work_id": "00000000-0000-4000-8000-000000000004", "repository": "00000000-0000-4000-8000-000000000001", "path": "/repo.record-run", "branch": "record-run", "base_commit": "bbbb…", "stack_parent_work_id": null, "stack_parent_branch": null, "pull_request": null, "landing": null, "ci_incident": null, "primary_run_id": "run_…", "ended_at": null},
  "run_id": "run_…",
  "state": "running",
  "sentence": "Running implement on code."
}
```

- **Single `creation_id` and lost-reply recovery.** `run.admit` carries its sole
  durable admission identity in the operation's `creation_id` (stored in
  `creation_receipts` under `kind = "run.admit"` and never written to
  `command_answers`). The socket envelope `idempotency_key` must be `null`; sending a
  non-null envelope `idempotency_key` returns `invalid` and admits nothing. Retrying
  the exact request after a dropped connection or mid-placement crash returns
  the same `workspace` and `run_id` with live `state` and `sentence`, without
  creating a second checkout or Run.
- **Conflicts and primary Runs.** Retrying the same `creation_id` with any
  changed payload field returns `conflict` and mutates nothing. If a primary
  Run is already active on the Workspace, `run.admit` returns `conflict` naming
  that Run without advancing it.
- **Receipt inspection and live replay.** `creation.get` takes `creation_id`,
  `work_id` (`WorkId | null`), and `machine`. It returns `null` or a
  `CreationReceipt` of kind `work.create`, `run.admit`, or `session.new`.
  The receipt's `task_id` holds a `WorkId` or `null`. Replaying a completed
  `creation_id` for `run.admit` after its Run was replaced or its Workspace
  retired looks up `(workspace_id, run_id)` directly and returns the live
  `RunAdmitResult` (`state: "ended"`, `workspace.ended_at` set when retired, and
  a sentence naming the replacement or end) rather than `outcome_unknown`.

## All-Machines reads

`machines.state` accepts `{ status: Option<Vec<WorkExecutionStatus>> }` for
one-shot reads and subscriptions from local clients, returning `FleetState`
(`{ machines: Vec<MachineReading<MachineState>>, set_aside: SetAside }`).
`machines` lists this Machine first, then registered peers sorted by
`MachineId`, excluding ended rentals and blank routes. Each entry carries
`machine`, `label` (required, `null` when unnamed), and `reading`
(`live | cached | unreachable`). `MachineState` carries no inner `machine`
field. The server computes `set_aside` from all readings and planning
ancestry before filtering by `status`.

- `status: null` returns full `MachineState` (`observed_at`, `read_at`, `works`,
  `unbound_workspaces`, `unbound_sessions`, `provider_limits`, `disk`,
  `repositories`). A repository’s primary Session appears in
  `works[].sessions` under the checkout’s selected Repository Work, keeping
  the repository out of `set_aside` even while parked. See
  [Session ownership](../../../../docs/server.md#session-ownership).
- `status: [...]` retains matching `works`, clears `unbound_workspaces` and
  `unbound_sessions`, and passes `provider_limits`, `disk`, `repositories`, and
  the unfiltered `set_aside` through. `lf ready` passes `status: ["waiting"]`.
- Each peer is asked only single-Machine unfiltered
  `machine.state(status: null)`, and `machines.state` from a peer connection is
  refused with `invalid`. Peer connections verify `Welcome.machine.id` against
  the registered `MachineId` at the handshake, reporting a missing or
  mismatched identity as `unreachable`.

One-shot reads (including offline CLI reads) allow three seconds per peer.
Both reads and subscriptions use `machine_records` to save unfiltered peer
answers before publishing them as `live`. Connection failures fall back to
the [saved reading](../../../../docs/server.md#machine-routing). Only an active
subscription can supply a cached reading for this Machine.

Subscriptions seed peer watches from disk and allow 500 ms for live answers
on startup. They share one unfiltered `machine.state` stream per peer, retry
every five seconds on disconnect, and recompute `set_aside` on execution,
roster, or planning changes (coalesced via `ReadingClock::Fleet`) before
filtering each subscriber's `machines` by `status`.

## Steer send and read

`steer.send` carries a required-nullable `sender_session_id` (`LfSessionId` or
`null`). On a Task steer, a non-null `sender_session_id` omits that Session
from delivery, wakes, `steer.get`, and `session.steers` across local, peer SSH,
and keyed retry paths; empty or whitespace-only values return `invalid`.
Browser review-page grants require `sender_session_id: null`. Non-Task targets
(Session, Wave, Repository) ignore `sender_session_id`, and `steer.preview`
always previews outside-Session delivery (`sender_session_id = NULL`).

If a peer saves a keyed Task steer and the SSH reply drops, [retry the same
`steer.send`](../../../../docs/server.md#retry-a-steer-after-a-lost-reply)
through the original gateway. The Task gets one comment, one event and one
steer. Each eligible Session can still read it.

An explicit Machine pin on `steer.send` or `steer.preview` selects that
Machine, even when it is the gateway. Only a new, unpinned Task send
can fall back to a local save if the initial connection fails to open.
For keyed requests, look up the saved route before resolving the current owner.

- Bind the envelope `idempotency_key` to the exact `steer.send` and origin
  (local or peer with repository). Check caller and scope before replay.
  A mismatch under the same key returns `invalid`. Adding or removing
  `performance.write` changes only how the server returns a saved receipt.
- Reserve the destination in the gateway's `creation_receipts` before
  forwarding. Both the pooled and fresh connections carry the original
  key and pin the receiving Machine. The reservation and a local save
  compete for the same row. Neither holds a transaction open during SSH.
  An explicit retry with a pending reservation returns to that Machine
  even after a move. A dispatch alone cannot confirm a save.
- On a lost peer reply, return `outcome_unknown` even with a key. The
  handshake verifies Machine identity without establishing support for
  durable receipts. Neither connection automatically retries the steer.
  An unkeyed send has no recovery record.
- Save the steer ID and planning revision in a private `creation_receipts`
  row in the same transaction as the steer. Record the first delivery
  receipt before replying. Replay it with the original revision even after
  the `command_answers` entry expires.
  If only the save survived, report the saved ID with delivery unconfirmed.
  Neither recovery path repeats delivery or sync. `creation.get` excludes
  steer receipts.

`steer.get` returns the current receipt sentence and per-Session deliveries.
A database commit that changes delivery sends an updated reading. After retraction the sentence reads `Retracted <id>.`

```json
{"type":"subscribe","id":"sg-1","operation":{"kind":"steer.get","steer_id":"11111111-1111-4111-8111-111111111111","work_id":"00000000-0000-4000-8000-000000000004","machine":null},"resume":null}
```

Send the original write’s `work_id` with `steer_id` (or an explicit `machine`). A
null `work_id` and `machine` reads locally. A `work_id` selector follows the Work to
its Machine. If that Machine goes offline, the subscription names it in an
`unavailable` frame.
The result's `target` is null when a repository steer has no corresponding Work.

## Session continuity

The owning Machine holds one draft and one reading handoff per Session in RAM.
Pass `session_id` and `work_id` (or an explicit `machine`) to route requests to its Machine.
Subscriptions follow Work moves and report `unavailable` when the Machine goes
offline. Drafts and handoffs stay on the Machine that received them. All four
operations return `not_found` for an unknown Session.

| Operation | Behavior |
|---|---|
| `session.continuity` | Read or subscribe to the reporting `machine_id`, draft metadata, `claimed_draft_id`, and the reading handoff. The last three are null for an untouched Session. |
| `session.draft.set` | Save text under the install’s seat ID, or clear it with `""`. A draft held by another seat returns `conflict`. Each nonempty save gets a new revision. |
| `session.draft.claim` | Transfer ownership and return the text to the caller. Claiming as the holder returns the same draft and revision. An empty draft returns `not_found`. |
| `session.reading.handoff` | Record the source seat, its last visible item key, and the time in Unix milliseconds. To save a draft in the same update, send `draft` with `expected_draft_revision` (null means no draft). Send the reporting `machine` to refuse a moved Work (`session.draft.set` and `session.draft.claim` take the same pin). A conflict saves neither change. |

Send `draft_id` on both saves and handoffs. It is a stable 1–128 byte ID
for nonempty text and null when clearing or omitting the draft. A transfer
preserves the ID, records it in `claimed_draft_id`, and assigns a fresh
revision. Clearing the text with `session.draft.set` leaves the marker intact.

Use the draft ID as the `steer.send` idempotency key. A successful send
clears the live draft and the marker independently when each matches that ID.
A restart clears the draft, handoff, and marker. The send receipt survives,
so later saves under that ID return `conflict` with reason `draft_sent`.

Draft text stays out of broadcasts, logs, SQLite, and the journal.
[Example claim response](../../../loopflow-execution/tests/fixtures/dto/server/session_draft_claim_answer.json).

Drafts accept up to 64 KiB of UTF-8. Seat IDs accept 1–128 bytes, device names
1–64 bytes, and each transcript key string up to 512 bytes. Violations return
`invalid`. Writes prune state idle for 24 hours. At 1,024 Sessions, admission
evicts the oldest unwatched entry or returns `busy` when every entry is watched.

## Session live tail

`session.live_tail` reads or subscribes to new screen rows on a held interactive
terminal. Send `session_id`, `work_id`, and `machine`. An explicit `machine` pins the
read or subscription to that Machine. With `machine: null`, `work_id` routes to
the Work's owner and subscriptions follow moves. Null `work_id` and `machine`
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

- The current protocol revision, Machine pinning rules, and request examples
  live in the [server protocol reference](../../../../docs/server.md).
- [Error frames](../../../../docs/server.md#error-frames) separate guidance
  (`sentence`) from diagnostics (`machine`). Put recovery predicates in `data`
  so clients never need to parse either text field.
- A subscription mark asks for a reading whose `frame.answers` echoes the mark.
  To resume, send the last reading's `resume` token in `subscribe.resume`.
- `Workspace.pull_request`, `landing`, and `ci_incident` are scoped strictly to
  one `workspace_id` on both owned and unbound Workspaces. A new Workspace never
  embeds an unsettled PR from a retired predecessor; attempting to publish while
  another Workspace holds an unsettled PR for the same Work refuses with
  `invalid_authority` naming the blocking PR.
- `session.open` sends startup updates as `progress` frames with the
  request ID, followed by a terminal ID or typed error. Repeating the same
  launch request recovers its terminal ID. The optional `settings` YAML mapping
  applies to the start this open causes. Only `take_over: true` permits
  stopping an unshared client. Otherwise the server returns `conflict`
  with `take_over_required`. Every start uses the owning Machine
  server's environment.
- Never auto-retry `outcome_unknown` writes; distinguish `creation_id` receipts from envelope `idempotency_key` and frame `id`. The server rejects a non-null `idempotency_key` on every read and every `Replay::Body` / `Replay::Never` write.
- Event sequence numbers are connection-local with no replay cursor: on a gap or reconnect, fetch a fresh baseline (`resume: null`).
- `service.rs` checks `Operation::spec().callers` on every request. Peer frames
  require `listed.machine && local_authority.is_some()`. Ticketed uploads accept
  `Request`, `PeerRequest`, and `PeerRead` up to `MAX_BULK` (32 MiB) and use the
  issuing connection's authority.
- [`run.answer`](../../../../docs/server.md#answering-a-checkpoint) fences the displayed generation or resolves the current stop for `generation: null`. Only the winning answer commits its reply and cursor advance. `addressee` controls routing and `answered_by` records provenance.
- Loopback HTTP enforces `Host`/`Origin`/CSP/`no-store` and constant-time token comparison.
- iOS Simulator same-device pairing requires opt-in (`touch ~/.lf/mobile-same-device`).
