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

`work.get` and `run.admit` are the first operations speaking the target
`loopflow-model::contract` wire shapes:

```json
{"type":"request","id":"wg-1","operation":{"kind":"work.get","directory":"/repo","work":"LOO-12"},"select":null,"sender":null,"request_id":null}
```

`work.get` returns `WorkDetail` (`work`, root→leaf `lineage`, `brief`,
`memory`, `settings`, `comments`, `spend`). Its planning facts carry no local
path, Workspace, or Run. `lf work show --json` and `work.get` return the same
projection on the same Machine. Spend sums attributed turns for this Work and
its descendants. It uses live history on the answering Machine and cached
daily rollups from the Personal channel for other Machines. If local history is
unreadable, its last rollup is used when available. Cost is `null` when no
turn reported it, and `completeness: "partial"` when only some did.

```json
{"type":"request","id":"ra-1","operation":{"kind":"run.admit","directory":"/repo","request_id":"req-1","work":"LOO-12","graph":null,"from":null,"agent":null,"approve":false},"select":null,"sender":null,"request_id":null}
```

```json
{
  "request_id": "req-1",
  "work_id": "00000000-0000-4000-8000-000000000004",
  "workspace": {"id": "ws_…", "work_id": "00000000-0000-4000-8000-000000000004", "repository_id": "repo_…", "path": "/repo.record-run", "branch": "record-run", "base_commit": "bbbb…", "stack_parent_work_id": null, "stack_parent_branch": null, "pull_request": null, "landing": null, "ci_incident": null, "primary_run_id": "run_…", "ended_at": null},
  "run_id": "run_…",
  "state": "running",
  "sentence": "Running implement on code."
}
```

- **Lost-reply recovery.** `run.admit` records `{workspace_id, run_id}` in
  `creation_receipts` (`kind = "run.admit"`) under the body `request_id` and is
  never cached in `command_answers`. Retrying the exact request after a dropped
  connection or mid-placement crash returns the same `workspace` and `run_id`
  with live `state` and `sentence`, without creating a second checkout or Run.
  The envelope `request_id` only correlates the frame.
- **Conflicts and standing Runs.** Retrying the same `request_id` with any
  changed payload field returns `conflict` and mutates nothing. If a primary
  Run already stands on the Workspace, `run.admit` returns `conflict` naming
  that Run without advancing it. Continuing and `--from` stay on `task.run`
  until checkpoint replies land.
- **Receipt inspection.** `creation.get` recognizes `kind = "run.admit"`. If a
  Run admitted by an earlier receipt was later replaced, recovery reports
  `outcome_unknown` instead of replaying stale state.

## All-Machines reads

`machines.state` and `machines.ready` accept one-shot reads and subscriptions
from local clients, returning `Vec<Remote<MachineState>>` and
`Vec<Remote<ReadyList>>` (this Machine first, then live registered peers sorted
by `MachineId`, excluding ended rentals and blank routes). Each peer is asked
only single-Machine `machine.state` / `ready.list`, and `machines.*` from a
peer connection is refused with `invalid`.

One-shot reads fan out concurrently with a 3-second per-peer deadline (returning
`cached` when a live subscription already holds that peer's last reading, else
`unreachable`). Subscriptions keep one shared peer stream per live peer,
switching a disconnected peer that has answered to `cached` in memory and
retrying every 5 seconds.

## Steer read

`steer.get` returns the current receipt sentence and per-Session deliveries.
A database commit that changes delivery sends an updated reading. After retraction the sentence reads `Retracted <id>.`

```json
{"type":"subscribe","id":"sg-1","operation":{"kind":"steer.get","steer":"11111111-1111-4111-8111-111111111111","task":"LOO-12"},"select":null,"resume":null,"sender":null}
```

Send the original write’s `task` with the steer ID. A null Task reads locally.
A Task ID follows the Task to its Machine. If that Machine goes offline, the
subscription names it in an `unavailable` frame.
The result's `target` is null when a repository steer has no corresponding Work.

## Session continuity

The owning Machine holds one draft and one reading handoff per Session in RAM.
Pass the Task to route requests to its Machine. Subscriptions follow Task moves
and report `unavailable` when the Machine goes offline. Drafts and handoffs
stay on the Machine that received them. All four operations return `not_found`
for an unknown Session.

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

`session.live_tail` reads or subscribes to ephemeral screen lines from a held
interactive terminal that are new since the active turn started or since the
canonical transcript last advanced.

```json
{"type":"subscribe","id":"lt-1","operation":{"kind":"session.live_tail","session":"session_…","task":"LOO-12"},"select":null,"resume":null,"sender":null}
```

```json
{"session_id":"session_…","lines":["test transport::registry::tests::passive_live_tail ... ok","test result: ok. 14 passed; 0 failed"],"transcript_anchor":"d9dd7b5a…"}
```

- **Routing & errors.** Pass `task` to route to the Task’s owning Machine; a
  `null` Task reads locally. Subscriptions follow Task moves and emit
  `unavailable` while that Machine is offline. Unknown Session IDs return
  `not_found`.
- **Payload semantics.** `lines` is `null` when the Session is idle, ended,
  headless, or has no held terminal on the answering Machine. A running turn
  on a held terminal returns `[]` when the preview is empty or up to 8 trailing
  lines (512 bytes per line, 2,048 UTF-8 bytes total, oldest dropped first).
  The first observer mid-turn establishes a
  baseline. Other observers of the same Session share its current reading.
  A transcript advance resets that baseline. New screen rows that repeat
  text from the bounded canonical turn are skipped if the display repaints late.
  A grid change or terminal replacement clears the preview until the transcript
  advances. A first observer joining mid-turn after a viewer resize also waits
  for that advance. OpenCode's side-by-side layout leaves the preview empty.
- **Handoff.** `transcript_anchor` is the SHA-256 digest of the bounded running
  turn encoded as sorted, compact JSON. It is `null` when `lines` is `null`.
  Chat uses the anchor to match preview lines to the canonical page when the
  two subscriptions arrive in either order.
- **Passive observation & lifecycle.** The owning Machine keeps one shared
  observer per watched Session (leading-edge immediate snapshot, 60 ms trailing
  coalesce, zero work when unwatched) and tears it down as soon as the last
  subscriber drops. Observation reads the held `libghostty-vt` screen read-only
  and never attaches a viewer, joins PTY sizing, or emits input, focus reports,
  or terminal query replies. Lines stay strictly in RAM—never logged, persisted
  to SQLite, or cached on disk.
- **Compatibility.** Protocol revision 23 adds `session.live_tail` while
  keeping `MIN_REVISION = 22`. Clients speaking to a revision 22 server ignore
  the unrecognized-operation error quietly while continuing to read
  `session.transcript`.

## Client contract invariants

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
