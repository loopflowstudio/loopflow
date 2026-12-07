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
path, Workspace, or Run. `lf work get --json` and `work.get` return the same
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

## Steer delivery read

`steer.delivery` accepts one-shot reads and subscriptions. Its `SteerDelivery`
answer uses the same finished sentence as the original `session.steer` receipt.
A database commit that changes delivery sends an updated reading.

```json
{"type":"subscribe","id":"sd-1","operation":{"kind":"steer.delivery","steer":"11111111-1111-4111-8111-111111111111","task":"LOO-12"},"select":null,"resume":null,"sender":null}
```

Send the original write’s `task` with the steer ID. A null Task reads locally.
A Task ID follows the Task to its Machine. If that Machine goes offline, the
subscription names it in an `unavailable` frame.

## Session continuity

`session.continuity` (one-shot read and live `subscribe`) plus
`session.draft.set`, `session.draft.claim`, and `session.reading.handoff`
(additive `ServerOperation` requests on protocol revision 19) hold one
ephemeral draft and one reading-position handoff per Session strictly in server
memory. The server checks the existing Session record but writes neither
continuity data nor request receipts to SQLite.

```json
// Subscribe to continuity metadata (never includes raw draft text)
{"type":"subscribe","id":"sc-1","operation":{"kind":"session.continuity","session":"session_21fe…","task":"LOO-12"},"select":null,"resume":null,"sender":null}

// Claim the draft on iPhone — returns text only to the claiming client
{"type":"request","id":"dc-1","operation":{"kind":"session.draft.claim","session":"session_21fe…","task":"LOO-12","seat":{"id":"seat_iphone_1","device":"iPhone"}},"select":null,"sender":null,"request_id":null}
```

```json
{
  "text": "Check the retry budget before landing.",
  "continuity": {
    "session_id": "session_21fe…",
    "draft": {"holder": {"id": "seat_iphone_1", "device": "iPhone"}, "char_count": 38, "updated_at": 1796507012000, "revision": "8cb6221f-b8f1-4592-8641-06d956cad713"},
    "handoff": {"from": {"id": "seat_mac_1", "device": "Mac"}, "last_read_key": {"source_gen": "gen_1", "record_locator": "line:18", "part_ordinal": 0}, "handed_off_at": 1796507004000},
    "claimed_draft_revision": "7f47e8ef-13de-4e13-9abe-82bee15b7d19"
  }
}
```

- **Seats and ownership.** Each app install identifies itself with
  `seat: { id, device }` (`ContinuitySeat`, preserved across reconnects).
  `session.draft.set` upserts (or clears with `""`) when the draft is empty or
  held by `seat`, returning `SessionContinuity` or `conflict` when another seat
  holds it. Every nonempty save and ownership transfer assigns a new opaque
  draft `revision`. `session.draft.claim` transfers ownership to `seat` and
  publishes the outgoing revision as `claimed_draft_revision`. That marker
  survives a draft clear so a returning client can remove its unchanged,
  confirmed copy without treating an empty server as evidence of a transfer.
  Claiming as the current holder is idempotent (enabling lost-reply recovery).
  Claim returns `not_found` when no draft exists.
  `session.reading.handoff` records `{ from, last_read_key,
  handed_off_at }` without carrying draft text. Await any pending
  `session.draft.set` before sending the handoff. Both timestamps are Unix
  milliseconds.
- **Privacy and lifecycle.** Draft text stays only in server RAM (never written
  to SQLite, `.lf/journal`, or logs; debug formatting redacts it) and never
  appears on `session.continuity` broadcasts. All four operations return
  `not_found` for a Session this Machine has no record of; a known untouched
  Session reads `{ draft: null, handoff: null, claimed_draft_revision: null }`.
  Restarting the server drops continuity while clients retain their local drafts.
- **Peer routing and bounds.** Passing `task` forwards all four operations to
  the Task's owning Machine (`session.continuity` subscriptions follow Task
  moves and emit `unavailable` when that Machine is offline). The old Machine's
  in-memory draft and handoff do not migrate. Drafts are capped
  at `64 KiB` UTF-8 (`seat.id` 1–128 bytes, `seat.device` 1–64 bytes,
  `TranscriptItemKey` string fields ≤ 512 bytes; invalid inputs return
  `invalid`). The store tracks up to `1,024` Sessions and prunes entries idle
  over 24 hours on writes. At capacity, it evicts the oldest entry without an
  active watch or answers `busy` if all entries are watched.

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
